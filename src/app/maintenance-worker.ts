import { FSWatcher } from 'fs'
import { mergeDeepLeft, path, pipe } from 'ramda'
import { ICacheAdapter } from '../@types/adapters'
import { IRunnable } from '../@types/base'
import { InvoicePurpose, InvoiceStatus } from '../@types/invoice'
import { Nip05Verification } from '../@types/nip05'
import { OperatorNotificationEventType } from '../@types/operator-notifications'
import {
  INip05VerificationRepository,
  IPeeringInvoiceRepository,
  INotificationDeliveryLogRepository,
  INotificationOutboxRepository,
} from '../@types/repositories'
import {
  IMaintenanceService,
  INotificationOutboxService,
  IPaymentsService,
  IPeeringBillingService,
  ISubscriptionService,
} from '../@types/services'
import { Settings } from '../@types/settings'
import { createLogger } from '../factories/logger-factory'
import { PENDING_INVOICE_PAGE_SIZE } from '../services/payments-service'
import { shutdownMetricsTelemetry } from '../telemetry/metrics'
import { sanitizeAdminOpsError } from '../utils/admin-ops-sanitize'
import { publishAdminOpsWorkerHeartbeatSafely } from '../utils/admin-ops-store'
import { isExpiredInvoice } from '../utils/invoice'
import { delayMs } from '../utils/misc'
import {
  DEFAULT_NIP05_MAX_CONSECUTIVE_FAILURES,
  DEFAULT_NIP05_VERIFY_UPDATE_FREQUENCY_MS,
  Nip05VerificationOutcome,
  verifyNip05Identifier,
} from '../utils/nip05'
import { SettingsStatic } from '../utils/settings'

const UPDATE_INVOICE_INTERVAL = 60000
const NIP05_REVERIFICATION_BATCH_SIZE = 50
const CLEAR_OLD_EVENTS_TIMEOUT_MS = 5000

const logger = createLogger('maintenance-worker')

/** Keep a few periods of budget history; the admin path only reads current windows. */
export const PEERING_BUDGET_RETENTION_MS = 90 * 86_400_000
export const PEERING_BUDGET_PRUNE_INTERVAL_MS = 24 * 60 * 60_000

const isNotFoundError = (error: unknown): boolean => (error as any)?.response?.status === 404

/**
 * Merge a re-verification outcome onto an existing verification row.
 *
 * Definitive outcomes (`verified`, `mismatch`, `invalid`) update `isVerified`
 * and `lastVerifiedAt`. Transient `error` outcomes only bump `failureCount` /
 * `lastCheckedAt` so a previously-verified author keeps their grace period
 * until `verifyExpiration` elapses. This prevents a single network blip from
 * immediately blocking publishing.
 */
export function applyReverificationOutcome(
  existing: Nip05Verification,
  outcome: Nip05VerificationOutcome,
  now: Date = new Date(),
): Nip05Verification {
  const base: Nip05Verification = {
    ...existing,
    lastCheckedAt: now,
    updatedAt: now,
  }

  switch (outcome.status) {
    case 'verified':
      return {
        ...base,
        isVerified: true,
        lastVerifiedAt: now,
        failureCount: 0,
      }
    case 'mismatch':
    case 'invalid':
      return {
        ...base,
        isVerified: false,
        lastVerifiedAt: null,
        failureCount: existing.failureCount + 1,
      }
    case 'error':
    default:
      return {
        ...base,
        failureCount: existing.failureCount + 1,
      }
  }
}

export class MaintenanceWorker implements IRunnable {
  private interval: NodeJS.Timeout | undefined
  private isRunning = false
  private watchers: FSWatcher[] | undefined
  /**
   * Where the next pass starts. Without it every pass re-reads the oldest ten, so
   * ten invoices that never resolve starve everything behind them.
   */
  private pendingInvoiceOffset = 0
  /**
   * Where the next retry scan starts. A page of invoices that keep failing must
   * not starve the ones behind them.
   */
  private retryPeeringInvoiceOffset = 0
  /** Retention deletes are cheap but not free; once a day is enough. */
  private lastPeeringBudgetPruneAt = 0

  public constructor(
    private readonly process: NodeJS.Process,
    private readonly paymentsService: IPaymentsService,
    private readonly maintenanceService: IMaintenanceService,
    private readonly settings: () => Settings,
    private readonly nip05VerificationRepository: INip05VerificationRepository,
    private readonly notificationOutboxService: INotificationOutboxService,
    private readonly notificationDeliveryLogRepository: INotificationDeliveryLogRepository,
    private readonly notificationOutboxRepository: INotificationOutboxRepository,
    private readonly opsCache?: ICacheAdapter,
    private readonly subscriptionService?: ISubscriptionService,
    private readonly peeringBillingService?: IPeeringBillingService,
    private readonly peeringInvoiceRepository?: IPeeringInvoiceRepository,
  ) {
    this.process
      .on('SIGINT', this.onExit.bind(this))
      .on('SIGHUP', this.onExit.bind(this))
      .on('SIGTERM', this.onExit.bind(this))
      .on('uncaughtException', this.onError.bind(this))
      .on('unhandledRejection', this.onError.bind(this))
  }

  private async clearOldEventsSafely(): Promise<void> {
    try {
      await Promise.race([
        this.maintenanceService.clearOldEvents(),
        delayMs(CLEAR_OLD_EVENTS_TIMEOUT_MS).then(() => {
          throw new Error(`clearOldEvents timed out after ${CLEAR_OLD_EVENTS_TIMEOUT_MS}ms`)
        }),
      ])
    } catch (error) {
      logger('unable to clear old events: %o', error)
    }
  }

  public run(): void {
    this.watchers = SettingsStatic.watchSettings()

    this.interval = setInterval(async () => {
      if (this.isRunning) {
        logger('skipping scheduled maintenance run because previous run is still in progress')
        return
      }

      this.isRunning = true
      try {
        await this.onSchedule()
      } catch (error) {
        await this.publishOpsHeartbeat({
          lastRunFinishedAt: new Date().toISOString(),
          lastError: sanitizeAdminOpsError(error),
        })
        this.onError(error as Error)
      } finally {
        this.isRunning = false
      }
    }, UPDATE_INVOICE_INTERVAL)
  }

  private async publishOpsHeartbeat(partial: {
    lastRunStartedAt?: string
    lastRunFinishedAt?: string
    lastError?: string
  }): Promise<void> {
    if (!this.opsCache) {
      return
    }

    await publishAdminOpsWorkerHeartbeatSafely(this.opsCache, {
      type: 'maintenance',
      updatedAt: new Date().toISOString(),
      ...partial,
    })
  }

  private async onSchedule(): Promise<void> {
    const lastRunStartedAt = new Date().toISOString()
    await this.publishOpsHeartbeat({ lastRunStartedAt })

    const currentSettings = this.settings()
    const clearOldEventsPromise = this.clearOldEventsSafely()

    await this.processNip05Reverifications(currentSettings)
    await this.processNotificationOutbox()
    // Retention is independent of whether billing is currently enabled.
    await this.prunePeeringBudgets()

    if (!path(['payments', 'enabled'], currentSettings)) {
      await clearOldEventsPromise
      await this.publishOpsHeartbeat({
        lastRunStartedAt,
        lastRunFinishedAt: new Date().toISOString(),
      })
      return
    }

    // A paid peering invoice is marked completed before settlement runs. If that
    // settlement rolled back, confirmed_at is still null and the invoice is no
    // longer in the pending page. Pick those up first so a paid peer is never
    // stranded between "completed" and "settled".
    const retryOffset = this.retryPeeringInvoiceOffset
    const retryablePeering = await this.paymentsService.getUnconfirmedPeeringInvoices(
      PENDING_INVOICE_PAGE_SIZE,
      retryOffset,
    )
    const pending = await this.paymentsService.getPendingInvoices(this.pendingInvoiceOffset)
    logger(
      'found %d pending invoice(s) from offset %d and %d unconfirmed peering invoice(s) from offset %d',
      pending.length,
      this.pendingInvoiceOffset,
      retryablePeering.length,
      retryOffset,
    )

    // A short page means we reached the end, so start over next pass. A full
    // page advances the retry cursor so the same failing invoices cannot starve
    // the ones behind them. This offset is a starvation guard, not an exact
    // resume point: a successful retry shrinks the result set, so an invoice can
    // shift into a page already passed. It is revisited when a short page resets
    // the offset to 0. That can delay a retry, but never lose it.
    this.pendingInvoiceOffset =
      pending.length < PENDING_INVOICE_PAGE_SIZE ? 0 : this.pendingInvoiceOffset + PENDING_INVOICE_PAGE_SIZE
    this.retryPeeringInvoiceOffset =
      retryablePeering.length < PENDING_INVOICE_PAGE_SIZE ? 0 : retryOffset + PENDING_INVOICE_PAGE_SIZE

    // A retryable peering invoice is completed, not pending, so the two lists do
    // not normally overlap. Deduplicate anyway so a future query change cannot
    // settle the same invoice twice in one pass.
    const seen = new Set<string>()
    const invoices = [...retryablePeering, ...pending].filter((invoice) => {
      if (seen.has(invoice.id)) {
        return false
      }

      seen.add(invoice.id)
      return true
    })

    const delay = () => delayMs(100 + Math.floor(Math.random() * 10))

    let successful = 0

    for (const invoice of invoices) {
      try {
        logger('getting invoice %s from payment processor: %o', invoice.id, invoice)
        const updatedInvoice = await this.paymentsService.getInvoiceFromPaymentsProcessor(invoice)
        await delay()
        logger('updating invoice status %s: %o', updatedInvoice.id, updatedInvoice)

        if (typeof updatedInvoice.id !== 'string' || typeof updatedInvoice.status !== 'string') {
          continue
        }
        const { id, status } = updatedInvoice

        // A completed peering invoice with no confirmation is in the retry set
        // because its settlement rolled back. The processor may later report a
        // non-completed status (for example, an expired invoice), but downgrading
        // it would drop the row out of the retry set while confirmed_at stays
        // null. Keep the completed marker until the settlement commits.
        const retryingPeeringSettlement =
          invoice.purpose === InvoicePurpose.PEERING &&
          invoice.status === InvoiceStatus.COMPLETED &&
          invoice.confirmedAt == null

        if (!retryingPeeringSettlement || status === InvoiceStatus.COMPLETED) {
          await this.paymentsService.updateInvoiceStatus({ id, status })
        }

        const needsConfirmation =
          updatedInvoice.status === InvoiceStatus.COMPLETED &&
          updatedInvoice.confirmedAt &&
          (invoice.status !== updatedInvoice.status || invoice.confirmedAt == null)

        if (needsConfirmation) {
          logger('confirming invoice %s & notifying %s', invoice.id, invoice.pubkey)

          // The processor may report a real paid amount for a peering invoice
          // (underpayment or overpayment). Preserve it; fall back to the
          // requested amount only when the processor does not report one.
          const amountPaid =
            typeof updatedInvoice.amountPaid === 'bigint'
              ? updatedInvoice.amountPaid
              : invoice.amountRequested

          const update = pipe(
            mergeDeepLeft(updatedInvoice),
            mergeDeepLeft({ amountPaid }),
          )(invoice)

          await this.paymentsService.confirmInvoice(update)

          // Peering settlement is complete once confirmInvoice applies the period;
          // a generic “invoice paid” notice would not match the peer's peering filter.
          if (invoice.purpose !== InvoicePurpose.PEERING) {
            await this.paymentsService.sendInvoiceUpdateNotification(update)
          }

          await delay()
        }
        successful++
      } catch (error) {
        // Only a pending invoice has no settled period to protect. A completed
        // invoice may be a peering settlement that rolled back; never expire it.
        if (invoice.status === InvoiceStatus.PENDING && isNotFoundError(error) && isExpiredInvoice(invoice)) {
          logger('marking expired invoice %s after payment processor returned 404', invoice.id)
          await this.paymentsService.updateInvoiceStatus({
            id: invoice.id,
            status: InvoiceStatus.EXPIRED,
          })
          if (invoice.purpose === InvoicePurpose.PEERING) {
            await this.peeringBillingService?.handleInvoiceExpired(invoice)
          } else {
            try {
              await this.notificationOutboxRepository.enqueue(OperatorNotificationEventType.ADMISSION_INVOICE_FAILED, {
                invoiceId: invoice.id,
                pubkey: invoice.pubkey,
                reason: 'expired',
              })
            } catch (error) {
              logger.error('Unable to enqueue admission.invoice.failed notification', error)
            }
          }
          successful++
          continue
        }

        logger.error('Unable to update invoice from payment processor. Reason:', error)
      }

      logger('updated %d of %d invoices successfully', successful, invoices.length)
    }

    await this.processSubscriptions()
    await this.processPeering()

    await clearOldEventsPromise
    await this.publishOpsHeartbeat({
      lastRunStartedAt,
      lastRunFinishedAt: new Date().toISOString(),
    })
  }

  private async processSubscriptions(): Promise<void> {
    try {
      const changed = await this.subscriptionService?.processLifecycle()
      if (changed) {
        logger('moved %d subscription(s) through their lifecycle', changed)
      }
    } catch (error) {
      logger.error('Unable to process subscriptions', error)
    }
  }

  private async processPeering(): Promise<void> {
    try {
      const changed = await this.peeringBillingService?.processLifecycle()
      if (changed) {
        logger('moved %d peering relationship(s) through their lifecycle', changed)
      }
    } catch (error) {
      logger.error('Unable to process peering billing', error)
    }
  }

  private async prunePeeringBudgets(): Promise<void> {
    if (!this.peeringInvoiceRepository) {
      return
    }

    const now = Date.now()
    if (now - this.lastPeeringBudgetPruneAt < PEERING_BUDGET_PRUNE_INTERVAL_MS) {
      return
    }

    try {
      const before = new Date(now - PEERING_BUDGET_RETENTION_MS)
      const deleted = await this.peeringInvoiceRepository.pruneBudgets(before)
      this.lastPeeringBudgetPruneAt = now
      if (deleted > 0) {
        logger('pruned %d old peering budget window(s)', deleted)
      }
    } catch (error) {
      logger.error('Unable to prune old peering budget windows', error)
    }
  }

  private async processNotificationOutbox(): Promise<void> {
    try {
      const delivered = await this.notificationOutboxService.processBatch()
      if (delivered > 0) {
        logger('delivered %d notification outbox message(s)', delivered)
      }

      const retentionDays = this.settings().admin?.notifications?.deliveryLogRetentionDays ?? 30
      const cutoff = new Date(Date.now() - retentionDays * 86_400_000)
      await this.notificationDeliveryLogRepository.deleteOlderThan(cutoff)
      await this.notificationOutboxRepository.deleteTerminalOlderThan(cutoff)
    } catch (error) {
      logger.error('Unable to process notification outbox', error)
    }
  }

  private async processNip05Reverifications(currentSettings: Settings): Promise<void> {
    const nip05Settings = currentSettings.nip05
    if (!nip05Settings || nip05Settings.mode === 'disabled') {
      return
    }

    try {
      const updateFrequency = nip05Settings.verifyUpdateFrequency ?? DEFAULT_NIP05_VERIFY_UPDATE_FREQUENCY_MS
      const maxFailures = nip05Settings.maxConsecutiveFailures ?? DEFAULT_NIP05_MAX_CONSECUTIVE_FAILURES

      const pendingVerifications = await this.nip05VerificationRepository.findPendingVerifications(
        updateFrequency,
        maxFailures,
        NIP05_REVERIFICATION_BATCH_SIZE,
      )

      if (!pendingVerifications.length) {
        return
      }

      logger('found %d NIP-05 verifications to re-check', pendingVerifications.length)

      for (const verification of pendingVerifications) {
        try {
          const checkedAt = new Date()
          const outcome = await verifyNip05Identifier(verification.nip05, verification.pubkey)
          const updated = applyReverificationOutcome(verification, outcome, checkedAt)
          if (this.nip05VerificationRepository.updateIfIdentityUnchanged) {
            await this.nip05VerificationRepository.updateIfIdentityUnchanged(updated, verification)
          } else {
            await this.nip05VerificationRepository.upsert(updated)
          }
          await delayMs(200 + Math.floor(Math.random() * 100))
        } catch (error) {
          logger('failed to re-verify NIP-05 for %s: %o', verification.pubkey, error)
        }
      }
    } catch (error) {
      logger('NIP-05 re-verification batch failed: %o', error)
    }
  }

  private onError(error: Error) {
    logger('error: %o', error)
    throw error
  }

  private onExit() {
    logger('exiting')
    void shutdownMetricsTelemetry().finally(() => {
      this.close(() => {
        this.process.exit(0)
      })
    })
  }

  public close(callback?: () => void) {
    logger('closing')
    clearInterval(this.interval)
    if (Array.isArray(this.watchers)) {
      for (const watcher of this.watchers) {
        watcher.close()
      }
    }
    if (typeof callback === 'function') {
      callback()
    }
  }
}
