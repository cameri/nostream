import { createHash, randomUUID } from 'crypto'

import { DatabaseClient, Pubkey } from '../@types/base'
import {
  PaymentsProcessorCannotPayError,
  PaymentsProcessorOutcomeUnknownError,
} from '../@types/clients'
import { Event } from '../@types/event'
import { Invoice, InvoiceStatus } from '../@types/invoice'
import { OperatorNotificationEventType } from '../@types/operator-notifications'
import {
  PeeringAdvertisement,
  PeeringBudgetSummary,
  PeeringBudgetWindow,
  PeeringInvoice,
  PeeringInvoiceReason,
  PeeringInvoiceStatus,
} from '../@types/peering'
import {
  INotificationOutboxRepository,
  IPeeringInvoiceRepository,
  PeeringInvoiceCursor,
} from '../@types/repositories'
import { IPaymentsService, IPeeringBuyerService } from '../@types/services'
import { PeeringPeer, Settings } from '../@types/settings'
import { EventKinds, EventTags } from '../constants/base'
import { Transaction } from '../database/transaction'
import { createLogger } from '../factories/logger-factory'
import { decodeBolt11 } from '../utils/bolt11'
import { getPublicKey, getRelayPrivateKey } from '../utils/event'
import { fetchPeeringAdvertisement } from '../utils/peering-advertisement'
import { findConfiguredPeeringPeer, parsePeeringPeerPubkey } from '../utils/peering-auth'
import {
  PEERING_INVOICE_TAG,
  PEERING_PAYMENT_SETTLE_GRACE_SECONDS,
  PeeringBudgetSnapshot,
  peeringBudgetWindow,
  resolvePeeringBudget,
  resolvePeeringTerm,
} from '../utils/peering-billing'

const logger = createLogger('peering-buyer-service')

const RECOVERY_PAGE_SIZE = 100
const RECOVERY_LOOKUP_TIMEOUT_MS = 10_000

const tagValues = (event: Event, name: string): string[] =>
  event.tags.filter((tag) => tag[0] === name && typeof tag[1] === 'string').map((tag) => tag[1])

const expirationDate = (event: Event): Date | undefined => {
  const value = tagValues(event, EventTags.Expiration)[0]
  if (!value) {
    return undefined
  }

  const seconds = Number(value)
  return Number.isFinite(seconds) && seconds > 0 ? new Date(seconds * 1000) : undefined
}

const isInvoiceEventFor = (event: Event, selfPubkey: string): boolean => {
  if (event.kind !== EventKinds.INVOICE_UPDATE) {
    return false
  }

  return tagValues(event, EventTags.Pubkey).includes(selfPubkey) &&
    tagValues(event, EventTags.Tag).includes(PEERING_INVOICE_TAG) &&
    tagValues(event, EventTags.Invoice).length > 0
}

interface ReserveResult {
  reserved: boolean
  peerBudget?: PeeringBudgetSnapshot
  globalBudget?: PeeringBudgetSnapshot
  peerWindow?: { start: Date; end: Date }
  globalWindow?: { start: Date; end: Date }
}

export class PeeringBuyerService implements IPeeringBuyerService {
  private recoveryPass?: Promise<number>

  public constructor(
    private readonly dbClient: DatabaseClient,
    private readonly invoiceRepository: IPeeringInvoiceRepository,
    private readonly paymentsService: IPaymentsService,
    private readonly notificationOutboxRepository: INotificationOutboxRepository,
    private readonly settings: () => Settings,
    private readonly selfPubkey: () => string = () =>
      getPublicKey(getRelayPrivateKey(settings().info?.relay_url)),
  ) {}

  public async handleInvoice(
    peer: PeeringPeer,
    advertisement: PeeringAdvertisement,
    event: Event,
    now = new Date(),
  ): Promise<PeeringInvoice> {
    const configured = findConfiguredPeeringPeer(this.settings(), event.pubkey)
    const peerPubkey = parsePeeringPeerPubkey(peer.pubkey) ?? peer.pubkey.toLowerCase()

    let base: PeeringInvoice
    try {
      base = this.baseInvoice(peerPubkey, event)
    } catch (error) {
      logger('unable to decode a peering invoice from %s: %o', peerPubkey, error)
      const malformed = this.malformedInvoice(peerPubkey, event, now)
      const storedMalformed = await this.invoiceRepository.insertIfNew({
        ...malformed,
        status: PeeringInvoiceStatus.RECEIVED,
        reason: null,
      })
      return storedMalformed.inserted
        ? this.hold(storedMalformed.invoice, PeeringInvoiceReason.INVALID_INVOICE)
        : storedMalformed.invoice
    }

    const stored = await this.invoiceRepository.insertIfNew({
      ...base,
      status: PeeringInvoiceStatus.RECEIVED,
      reason: null,
    })
    const invoice = stored.invoice

    if (!stored.inserted) {
      if (stored.peerMismatch || event.pubkey.toLowerCase() !== invoice.peerPubkey.toLowerCase()) {
        logger.warn(
          'peer %s republished payment hash %s owned by %s',
          peerPubkey,
          invoice.paymentHash,
          invoice.peerPubkey,
        )
        // The unique key is the payment hash, so this cannot become a second
        // row. Hold the existing invoice only while it is still undecided; a
        // paid or in-flight invoice must not be disturbed by another peer.
        return this.hold(invoice, PeeringInvoiceReason.UNKNOWN_PEER, [PeeringInvoiceStatus.RECEIVED])
      }

      return invoice.status === PeeringInvoiceStatus.PAYING ? this.recoverInvoice(invoice, now) : invoice
    }

    if (event.pubkey.toLowerCase() !== peerPubkey || !configured) {
      return this.hold(invoice, PeeringInvoiceReason.UNKNOWN_PEER)
    }

    if (!isInvoiceEventFor(event, this.selfPubkey())) {
      return this.hold(invoice, PeeringInvoiceReason.INVALID_INVOICE)
    }

    const expiresAt = expirationDate(event)
    if (expiresAt && expiresAt.getTime() <= now.getTime()) {
      return this.hold({ ...invoice, expiresAt }, PeeringInvoiceReason.EXPIRED)
    }

    let expected
    try {
      expected = resolvePeeringTerm(advertisement.terms)
    } catch (error) {
      logger('peer %s advertised an invalid term: %o', peerPubkey, error)
      return this.hold(invoice, PeeringInvoiceReason.AMOUNT_MISMATCH)
    }

    if (!expected || expected.amountMsats !== invoice.amountMsats) {
      return this.hold(invoice, PeeringInvoiceReason.AMOUNT_MISMATCH)
    }

    const autoPay = this.settings().peering?.autoPay
    if (autoPay?.enabled !== true) {
      return this.hold({ ...invoice, termPeriodSeconds: expected.periodSeconds }, PeeringInvoiceReason.AUTO_PAY_DISABLED)
    }

    const peerBudget = resolvePeeringBudget(peer.budget)
    if (!peerBudget) {
      return this.hold(
        { ...invoice, termPeriodSeconds: expected.periodSeconds },
        PeeringInvoiceReason.BUDGET_NOT_CONFIGURED,
      )
    }

    return this.pay(invoice, peerBudget, expected.periodSeconds, expiresAt, true, now)
  }

  public async approve(paymentHash: string, now?: Date): Promise<PeeringInvoice> {
    let invoice = await this.invoiceRepository.findByHash(paymentHash)
    if (!invoice) {
      throw new Error(`peering invoice ${paymentHash} not found`)
    }

    if (invoice.paymentHash.startsWith('invalid:') || invoice.amountMsats <= 0n) {
      throw new Error('peering invoice has no decodable payment')
    }

    if (invoice.status === PeeringInvoiceStatus.PAYING) {
      invoice = await this.recoverInvoice(invoice, now ?? new Date())
    }
    if (invoice.status === PeeringInvoiceStatus.PAID) {
      return invoice
    }
    // A payment attempt that recovery could not resolve must keep running.
    // Only a row awaiting a decision may be approved or marked held.
    if (invoice.status !== PeeringInvoiceStatus.HELD && invoice.status !== PeeringInvoiceStatus.FAILED) {
      throw new Error(`peering invoice ${paymentHash} is not awaiting approval`)
    }

    // A hold can sit for days. Re-check the trust envelope against the peer as
    // it is configured now, not as it was when the invoice first arrived.
    const peer = findConfiguredPeeringPeer(this.settings(), invoice.peerPubkey)
    if (!peer) {
      return this.hold(invoice, PeeringInvoiceReason.UNKNOWN_PEER, [
        PeeringInvoiceStatus.HELD,
        PeeringInvoiceStatus.FAILED,
      ])
    }

    if (invoice.expiresAt && invoice.expiresAt.getTime() <= (now ?? new Date()).getTime()) {
      return this.hold(invoice, PeeringInvoiceReason.EXPIRED, [PeeringInvoiceStatus.HELD, PeeringInvoiceStatus.FAILED])
    }

    let advertisement
    try {
      advertisement = await fetchPeeringAdvertisement(peer.relayUrl)
    } catch (error) {
      logger('unable to revalidate peering invoice %s against current terms: %o', paymentHash, error)
      // Fail closed: keep the row held rather than paying an unverified price.
      throw new Error(`unable to verify the current peering terms for ${invoice.peerPubkey}`)
    }

    let expected
    try {
      expected = resolvePeeringTerm(advertisement.terms)
    } catch (error) {
      logger('peer %s advertised an invalid term: %o', invoice.peerPubkey, error)
      return this.hold(invoice, PeeringInvoiceReason.AMOUNT_MISMATCH, [
        PeeringInvoiceStatus.HELD,
        PeeringInvoiceStatus.FAILED,
      ])
    }

    if (!expected || expected.amountMsats !== invoice.amountMsats) {
      return this.hold(invoice, PeeringInvoiceReason.AMOUNT_MISMATCH, [
        PeeringInvoiceStatus.HELD,
        PeeringInvoiceStatus.FAILED,
      ])
    }

    // The advertisement read can outlive the hold. Use a fresh clock here when
    // the caller did not inject one for deterministic tests.
    const approvedAt = now ?? new Date()
    if (invoice.expiresAt && invoice.expiresAt.getTime() <= approvedAt.getTime()) {
      return this.hold(invoice, PeeringInvoiceReason.EXPIRED, [PeeringInvoiceStatus.HELD, PeeringInvoiceStatus.FAILED])
    }

    const attemptId = randomUUID()
    const claimed = await this.invoiceRepository.claimForAttempt(
      paymentHash,
      [PeeringInvoiceStatus.HELD, PeeringInvoiceStatus.FAILED],
      PeeringInvoiceStatus.PAYING,
      attemptId,
      { autoPaid: false, reason: null, termPeriodSeconds: expected.periodSeconds },
    )
    if (!claimed) {
      throw new Error(`peering invoice ${paymentHash} is not awaiting approval`)
    }

    const peerBudget = resolvePeeringBudget(peer.budget)

    return this.settle(claimed, peerBudget, expected.periodSeconds, false, approvedAt, undefined, attemptId)
  }

  public async reject(paymentHash: string): Promise<PeeringInvoice> {
    const invoice = await this.invoiceRepository.findByHash(paymentHash)
    if (invoice?.status === PeeringInvoiceStatus.PAYING) {
      await this.recoverInvoice(invoice, new Date())
    }

    const claimed = await this.invoiceRepository.claim(
      paymentHash,
      [PeeringInvoiceStatus.HELD, PeeringInvoiceStatus.FAILED],
      PeeringInvoiceStatus.REJECTED,
    )
    if (!claimed) {
      throw new Error(`peering invoice ${paymentHash} is not awaiting a decision`)
    }

    return claimed
  }

  public recover(now = new Date()): Promise<number> {
    if (this.recoveryPass) {
      return this.recoveryPass
    }

    this.recoveryPass = this.runRecovery(now).finally(() => {
      this.recoveryPass = undefined
    })

    return this.recoveryPass
  }

  private async runRecovery(now: Date): Promise<number> {
    const staleBefore = new Date(now.getTime() - PEERING_PAYMENT_SETTLE_GRACE_SECONDS * 1000)
    let changed = 0
    let cursor: PeeringInvoiceCursor | undefined

    for (;;) {
      const paying = await this.invoiceRepository.listStalePaying(staleBefore, RECOVERY_PAGE_SIZE, cursor)

      for (const invoice of paying) {
        const recovered = await this.recoverInvoice(invoice, now)
        if (recovered.status !== invoice.status) {
          changed++
        }
      }

      const last = paying[paying.length - 1]
      if (paying.length < RECOVERY_PAGE_SIZE || !last) {
        break
      }

      const next: PeeringInvoiceCursor = {
        paymentActivityAt: last.paymentActivityAt ?? null,
        paymentHash: last.paymentHash,
      }
      const activity = next.paymentActivityAt?.getTime() ?? null
      const previousActivity = cursor?.paymentActivityAt?.getTime() ?? null
      if (cursor && cursor.paymentHash === next.paymentHash && previousActivity === activity) {
        // A page that cannot advance would otherwise hold this pass forever.
        logger.warn('peering recovery page did not advance past %s', next.paymentHash)
        break
      }

      cursor = next
    }

    return changed
  }

  /**
   * A processor that never answers must not hold the shared recovery pass.
   * Rejecting here reaches recoverInvoice's catch, which leaves the invoice
   * unchanged in PAYING so the pass can continue and clear.
   */
  private async lookupInvoiceForRecovery(invoice: PeeringInvoice): Promise<Partial<Invoice>> {
    // NWC enforces its own configured reply window. Do not undercut it: a
    // 30-second wallet that answers at 12 seconds is still a valid answer.
    const settings = this.settings()
    const nwcReplyTimeoutMs =
      settings.payments?.processor === 'nwc' ? settings.paymentsProcessors?.nwc?.replyTimeoutMs : undefined
    const timeoutMs =
      typeof nwcReplyTimeoutMs === 'number' && nwcReplyTimeoutMs > 0
        ? Math.max(RECOVERY_LOOKUP_TIMEOUT_MS, nwcReplyTimeoutMs)
        : RECOVERY_LOOKUP_TIMEOUT_MS

    let timer: NodeJS.Timeout | undefined
    try {
      return await Promise.race([
        this.paymentsService.getInvoiceFromPaymentsProcessor(invoice.paymentHash, 'outgoing'),
        new Promise<never>((_resolve, reject) => {
          timer = setTimeout(
            () => reject(new Error(`peering invoice lookup timed out after ${timeoutMs}ms`)),
            timeoutMs,
          )
          timer.unref()
        }),
      ])
    } finally {
      if (timer) {
        clearTimeout(timer)
      }
    }
  }

  private async recoverInvoice(invoice: PeeringInvoice, now: Date): Promise<PeeringInvoice> {
    try {
      const result = await this.lookupInvoiceForRecovery(invoice)
      if (result.status === InvoiceStatus.COMPLETED) {
        const paid = invoice.paymentAttemptId
          ? await this.invoiceRepository.transitionAttempt(
              invoice.paymentHash,
              invoice.paymentAttemptId,
              [PeeringInvoiceStatus.PAYING],
              PeeringInvoiceStatus.PAID,
              { reason: null, autoPaid: invoice.autoPaid, paidAt: now },
            )
          : await this.invoiceRepository.update(invoice.paymentHash, {
              status: PeeringInvoiceStatus.PAID,
              reason: null,
              autoPaid: invoice.autoPaid,
              paidAt: now,
            })
        if (paid) {
          await this.notify(OperatorNotificationEventType.PEERING_INVOICE_PAID, {
            paymentHash: invoice.paymentHash,
            peerPubkey: invoice.peerPubkey,
            amountMsats: invoice.amountMsats.toString(),
            autoPaid: invoice.autoPaid,
          })
        }

        return (
          paid ??
          (await this.invoiceRepository.findByHash(invoice.paymentHash)) ?? {
            ...invoice,
            status: PeeringInvoiceStatus.PAYING,
            reason: null,
            autoPaid: invoice.autoPaid,
          }
        )
      }

      if (result.status !== InvoiceStatus.EXPIRED) {
        return invoice
      }

      const staleBefore = new Date(now.getTime() - PEERING_PAYMENT_SETTLE_GRACE_SECONDS * 1000)
      const transaction = new Transaction(this.dbClient)
      let started = false
      try {
        await transaction.begin()
        started = true
        const claimed = await this.invoiceRepository.transitionStale(
          invoice.paymentHash,
          invoice.paymentAttemptId,
          staleBefore,
          PeeringInvoiceStatus.HELD,
          { reason: PeeringInvoiceReason.PAYMENT_FAILED, autoPaid: false },
          transaction.transaction,
        )
        if (!claimed) {
          await transaction.rollback()
          return invoice
        }
        // Use the windows stored on the row we just claimed: reserve may have
        // committed them after this recovery read its snapshot.
        if (claimed.budgetPeriodStart && claimed.budgetPeriodEnd) {
          await this.invoiceRepository.releaseBudget(
            `peer:${invoice.peerPubkey.toLowerCase()}`,
            claimed.budgetPeriodStart,
            invoice.amountMsats,
            transaction.transaction,
          )
        }
        if (claimed.globalBudgetPeriodStart && claimed.globalBudgetPeriodEnd) {
          await this.invoiceRepository.releaseBudget(
            'global',
            claimed.globalBudgetPeriodStart,
            invoice.amountMsats,
            transaction.transaction,
          )
        }
        if (!invoice.paymentAttemptId) {
          await this.invoiceRepository.update(
            invoice.paymentHash,
            { reason: PeeringInvoiceReason.PAYMENT_FAILED, autoPaid: false },
            transaction.transaction,
          )
        }
        await transaction.commit()
        started = false

        await this.notify(OperatorNotificationEventType.PEERING_INVOICE_FAILED, {
          paymentHash: invoice.paymentHash,
          peerPubkey: invoice.peerPubkey,
          amountMsats: invoice.amountMsats.toString(),
          reason: PeeringInvoiceReason.PAYMENT_FAILED,
        })

        return claimed
      } catch (error) {
        if (started) {
          await transaction.rollback()
        }
        logger('unable to release and hold recovering invoice %s: %o', invoice.paymentHash, error)
        return invoice
      }
    } catch (error) {
      logger('unable to recover peering invoice %s: %o', invoice.paymentHash, error)
      return invoice
    }
  }

  public list(statuses?: PeeringInvoiceStatus[], limit = 100): Promise<PeeringInvoice[]> {
    return this.invoiceRepository.list(statuses, limit)
  }

  public async budgetSummary(now = new Date()): Promise<PeeringBudgetSummary[]> {
    const windows: Array<PeeringBudgetWindow & { limitMsats: bigint }> = []

    const addWindow = (
      scope: 'peer' | 'global',
      peerPubkey: string | undefined,
      budget: { amount: number; unit: string; period: number } | undefined,
    ) => {
      const resolved = resolvePeeringBudget(budget)
      if (!resolved) {
        return
      }

      const window = peeringBudgetWindow(now, resolved.periodSeconds)
      windows.push({
        scope: scope === 'global' ? 'global' : `peer:${peerPubkey!.toLowerCase()}`,
        ...(peerPubkey ? { peerPubkey } : {}),
        periodStart: window.start,
        periodEnd: window.end,
        limitMsats: resolved.amountMsats,
      })
    }

    addWindow('global', undefined, this.settings().peering?.autoPay?.globalBudget)
    for (const peer of this.settings().peering?.peers ?? []) {
      if (peer.enabled === false) {
        continue
      }
      addWindow('peer', parsePeeringPeerPubkey(peer.pubkey) ?? peer.pubkey, peer.budget)
    }

    if (!windows.length) {
      return []
    }

    const [usage, counts] = await Promise.all([
      this.invoiceRepository.listBudgets(
        windows.map((window) => ({ scope: window.scope, periodStart: window.periodStart })),
      ),
      this.invoiceRepository.countInWindows(windows),
    ])
    const byScope = new Map(usage.map((entry) => [`${entry.scope}|${entry.periodStart.toISOString()}`, entry]))

    return windows
      .map((window) => {
        const spent = byScope.get(`${window.scope}|${window.periodStart.toISOString()}`)?.spentMsats ?? 0n
        const windowCounts = counts.get(window.scope) ?? { received: 0, paid: 0, held: 0 }

        return {
          scope: window.scope === 'global' ? 'global' : 'peer',
          ...(window.peerPubkey ? { peerPubkey: window.peerPubkey } : {}),
          periodStart: window.periodStart,
          periodEnd: window.periodEnd,
          limitMsats: window.limitMsats,
          spentMsats: spent,
          remainingMsats: window.limitMsats > spent ? window.limitMsats - spent : 0n,
          ...windowCounts,
        } as PeeringBudgetSummary
      })
      .sort((left, right) => (left.peerPubkey ?? '').localeCompare(right.peerPubkey ?? ''))
  }

  private malformedInvoice(peerPubkey: Pubkey, event: Event, now: Date): PeeringInvoice {
    const digest = createHash('sha256').update(event.id).digest('hex')

    return {
      paymentHash: `invalid:${digest}`,
      eventId: event.id,
      peerPubkey,
      bolt11: tagValues(event, EventTags.Invoice)[0] ?? '',
      amountMsats: 0n,
      status: PeeringInvoiceStatus.RECEIVED,
      reason: null,
      autoPaid: false,
      budgetPeriodStart: null,
      budgetPeriodEnd: null,
      termPeriodSeconds: null,
      expiresAt: expirationDate(event) ?? null,
      seenCount: 1,
      paidAt: null,
      createdAt: now,
      updatedAt: now,
    }
  }

  private baseInvoice(peerPubkey: Pubkey, event: Event): PeeringInvoice {
    const bolt11 = tagValues(event, EventTags.Invoice)[0]
    const decoded = decodeBolt11(bolt11)
    const now = new Date()

    return {
      paymentHash: decoded.paymentHash,
      eventId: event.id,
      peerPubkey,
      bolt11,
      amountMsats: decoded.amountMsats,
      status: PeeringInvoiceStatus.RECEIVED,
      reason: null,
      autoPaid: false,
      budgetPeriodStart: null,
      budgetPeriodEnd: null,
      termPeriodSeconds: null,
      expiresAt: expirationDate(event) ?? null,
      seenCount: 1,
      paidAt: null,
      createdAt: now,
      updatedAt: now,
    }
  }

  /**
   * Holds a row, optionally only while it is still awaiting a decision.
   * Approval validates the peer over the network, so another writer (usually a
   * second approval) may claim the invoice while that read is in flight.
   */
  private async hold(
    invoice: PeeringInvoice,
    reason: PeeringInvoiceReason,
    onlyFrom?: PeeringInvoiceStatus[],
  ): Promise<PeeringInvoice> {
    const updated = await this.invoiceRepository.update(
      invoice.paymentHash,
      {
        status: PeeringInvoiceStatus.HELD,
        reason,
        autoPaid: false,
        termPeriodSeconds: invoice.termPeriodSeconds ?? null,
      },
      undefined,
      onlyFrom,
    )
    if (!updated) {
      return (await this.invoiceRepository.findByHash(invoice.paymentHash)) ?? invoice
    }

    await this.notify(OperatorNotificationEventType.PEERING_INVOICE_FAILED, {
      paymentHash: invoice.paymentHash,
      peerPubkey: invoice.peerPubkey,
      amountMsats: invoice.amountMsats.toString(),
      reason,
    })

    return updated
  }

  private async pay(
    invoice: PeeringInvoice,
    peerBudget: PeeringBudgetSnapshot,
    termPeriodSeconds: number,
    expiresAt: Date | undefined,
    auto: boolean,
    now: Date,
  ): Promise<PeeringInvoice> {
    const attemptId = randomUUID()
    const claimed = await this.invoiceRepository.claimForAttempt(
      invoice.paymentHash,
      [PeeringInvoiceStatus.RECEIVED],
      PeeringInvoiceStatus.PAYING,
      attemptId,
      { autoPaid: auto, reason: null, termPeriodSeconds },
    )
    if (!claimed) {
      // A restart can leave the row in PAYING. Check the wallet before letting
      // the redelivery return, and finalize or release it when the outcome is known.
      const current = (await this.invoiceRepository.findByHash(invoice.paymentHash)) ?? invoice
      return current.status === PeeringInvoiceStatus.PAYING ? this.recoverInvoice(current, now) : current
    }

    const reservation = await this.reserve(claimed, peerBudget, auto, now, attemptId)
    if (!reservation.reserved) {
      return this.failBudget(
        { ...claimed, termPeriodSeconds },
        { reserved: false },
        termPeriodSeconds,
        now,
        attemptId,
      )
    }

    return this.settle(
      { ...claimed, termPeriodSeconds, expiresAt: expiresAt ?? claimed.expiresAt ?? null },
      peerBudget,
      termPeriodSeconds,
      auto,
      now,
      reservation,
      attemptId,
    )
  }

  private async settle(
    invoice: PeeringInvoice,
    peerBudget: PeeringBudgetSnapshot | undefined,
    termPeriodSeconds: number | null,
    auto: boolean,
    now: Date,
    reservation?: ReserveResult,
    attemptId?: string,
  ): Promise<PeeringInvoice> {
    const current = reservation ?? (await this.reserve(invoice, peerBudget, auto, now, attemptId))
    if (!current.reserved) {
      // Never overwrite a row another attempt now owns.
      return this.failBudget(invoice, current, termPeriodSeconds, now, attemptId)
    }

    // Serialize submission against failure recovery: this write refreshes the
    // row's activity, and recovery refuses to release a recent attempt.
    const submission = await this.transition(invoice, attemptId, PeeringInvoiceStatus.PAYING, {
      paymentActivityAt: now,
    })
    if (!submission) {
      logger(
        'peering invoice %s left PAYING before submission; not paying it',
        invoice.paymentHash,
      )
      return (await this.invoiceRepository.findByHash(invoice.paymentHash)) ?? invoice
    }

    let payment
    try {
      payment = await this.paymentsService.payInvoice(invoice.bolt11)
    } catch (error) {
      logger('unable to pay peering invoice %s: %o', invoice.paymentHash, error)
      if (error instanceof PaymentsProcessorOutcomeUnknownError) {
        // The wallet may still settle. Keep the reservation and PAYING row so
        // recovery can reconcile the outcome instead of refunding twice.
        await this.transition(invoice, attemptId, PeeringInvoiceStatus.PAYING, {
          reason: PeeringInvoiceReason.PAYMENT_FAILED,
          autoPaid: auto,
          termPeriodSeconds,
        })
        return { ...invoice, status: PeeringInvoiceStatus.PAYING, reason: PeeringInvoiceReason.PAYMENT_FAILED }
      }

      const reason =
        error instanceof PaymentsProcessorCannotPayError
          ? PeeringInvoiceReason.UNSUPPORTED_PROCESSOR
          : PeeringInvoiceReason.PAYMENT_FAILED
      const held = await this.failAndHold(invoice, current, reason, termPeriodSeconds, now, attemptId)

      await this.notify(OperatorNotificationEventType.PEERING_INVOICE_FAILED, {
        paymentHash: invoice.paymentHash,
        peerPubkey: invoice.peerPubkey,
        amountMsats: invoice.amountMsats.toString(),
        reason,
      })

      return held
    }

    if (payment.settled !== true) {
      await this.transition(invoice, attemptId, PeeringInvoiceStatus.PAYING, {
        reason: null,
        autoPaid: auto,
        termPeriodSeconds,
      })
      return { ...invoice, status: PeeringInvoiceStatus.PAYING, reason: null, autoPaid: auto }
    }

    const paidHash = payment.paymentHash
    if (paidHash.toLowerCase() !== invoice.paymentHash.toLowerCase()) {
      logger(
        'processor reported payment hash %s for peering invoice %s; keeping the charge for recovery',
        paidHash,
        invoice.paymentHash,
      )
      await this.transition(invoice, attemptId, PeeringInvoiceStatus.PAYING, {
        reason: PeeringInvoiceReason.PAYMENT_FAILED,
        autoPaid: false,
      })

      return { ...invoice, status: PeeringInvoiceStatus.PAYING, reason: PeeringInvoiceReason.PAYMENT_FAILED }
    }

    try {
      const paid = await this.transition(invoice, attemptId, PeeringInvoiceStatus.PAID, {
        reason: null,
        autoPaid: auto,
        paidAt: now,
        termPeriodSeconds,
      })

      if (!paid) {
        logger.error(
          'wallet settled peering invoice %s but the PAID transition did not commit; keeping the charge',
          invoice.paymentHash,
        )

        return (await this.invoiceRepository.findByHash(invoice.paymentHash)) ?? invoice
      }

      await this.notify(OperatorNotificationEventType.PEERING_INVOICE_PAID, {
        paymentHash: invoice.paymentHash,
        peerPubkey: invoice.peerPubkey,
        amountMsats: invoice.amountMsats.toString(),
        autoPaid: auto,
      })

      return paid
    } catch (error) {
      // The wallet already paid. Keep the budget charge and PAYING status so
      // recover() can finish the row instead of releasing spent money.
      logger('wallet settled peering invoice %s but the invoice update failed: %o', invoice.paymentHash, error)
      return { ...invoice, status: PeeringInvoiceStatus.PAYING, reason: null, autoPaid: auto, paidAt: now }
    }
  }

  private async transition(
    invoice: PeeringInvoice,
    attemptId: string | undefined,
    to: PeeringInvoiceStatus,
    changes: Partial<PeeringInvoice>,
  ): Promise<PeeringInvoice | undefined> {
    if (attemptId) {
      return this.invoiceRepository.transitionAttempt(
        invoice.paymentHash,
        attemptId,
        [PeeringInvoiceStatus.PAYING],
        to,
        changes,
      )
    }

    return this.invoiceRepository.update(invoice.paymentHash, { status: to, ...changes })
  }

  private async failBudget(
    invoice: PeeringInvoice,
    reservation: ReserveResult,
    termPeriodSeconds: number | null,
    now: Date,
    attemptId?: string,
  ): Promise<PeeringInvoice> {
    const held = attemptId
      ? await this.failAndHold(
          invoice,
          reservation,
          PeeringInvoiceReason.BUDGET_EXCEEDED,
          termPeriodSeconds,
          now,
          attemptId,
        )
      : await this.hold(invoice, PeeringInvoiceReason.BUDGET_EXCEEDED)

    await this.notify(OperatorNotificationEventType.PEERING_INVOICE_FAILED, {
      paymentHash: invoice.paymentHash,
      peerPubkey: invoice.peerPubkey,
      amountMsats: invoice.amountMsats.toString(),
      reason: PeeringInvoiceReason.BUDGET_EXCEEDED,
    })

    return held
  }

  private async failAndHold(
    invoice: PeeringInvoice,
    reservation: ReserveResult,
    reason: PeeringInvoiceReason,
    termPeriodSeconds: number | null,
    now: Date,
    attemptId?: string,
  ): Promise<PeeringInvoice> {
    const transaction = new Transaction(this.dbClient)
    let started = false

    try {
      await transaction.begin()
      started = true
      const claimed = attemptId
        ? await this.invoiceRepository.transitionAttempt(
            invoice.paymentHash,
            attemptId,
            [PeeringInvoiceStatus.PAYING],
            PeeringInvoiceStatus.HELD,
            { reason, autoPaid: false, termPeriodSeconds },
            transaction.transaction,
          )
        : await this.invoiceRepository.claim(
            invoice.paymentHash,
            [PeeringInvoiceStatus.PAYING],
            PeeringInvoiceStatus.HELD,
            transaction.transaction,
          )
      if (!claimed) {
        await transaction.rollback()
        return (await this.invoiceRepository.findByHash(invoice.paymentHash)) ?? invoice
      }

      if (reservation.reserved && reservation.peerWindow) {
        await this.invoiceRepository.releaseBudget(
          `peer:${invoice.peerPubkey.toLowerCase()}`,
          reservation.peerWindow.start,
          invoice.amountMsats,
          transaction.transaction,
        )
      }
      if (reservation.reserved && reservation.globalWindow) {
        await this.invoiceRepository.releaseBudget(
          'global',
          reservation.globalWindow.start,
          invoice.amountMsats,
          transaction.transaction,
        )
      }

      const held = attemptId
        ? claimed
        : await this.invoiceRepository.update(
            invoice.paymentHash,
            { reason, autoPaid: false, termPeriodSeconds },
            transaction.transaction,
          )
      await transaction.commit()
      started = false

      return {
        ...(held ?? claimed),
        status: PeeringInvoiceStatus.HELD,
        reason,
        autoPaid: false,
      }
    } catch (error) {
      if (started) {
        await transaction.rollback()
      }
      logger('unable to release and hold failed invoice %s: %o', invoice.paymentHash, error)
      return { ...invoice, status: PeeringInvoiceStatus.PAYING, reason, autoPaid: false }
    }
  }

  private async reserve(
    invoice: PeeringInvoice,
    peerBudget: PeeringBudgetSnapshot | undefined,
    auto: boolean,
    now: Date,
    attemptId?: string,
  ): Promise<ReserveResult> {
    const globalBudget = resolvePeeringBudget(this.settings().peering?.autoPay?.globalBudget)
    const peerWindow = peerBudget ? peeringBudgetWindow(now, peerBudget.periodSeconds) : undefined
    const globalWindow = globalBudget ? peeringBudgetWindow(now, globalBudget.periodSeconds) : undefined

    if (auto && !peerBudget) {
      return { reserved: false }
    }

    if (!peerBudget && !globalBudget) {
      return { reserved: true, peerBudget, globalBudget }
    }

    const transaction = new Transaction(this.dbClient)
    let started = false

    try {
      await transaction.begin()
      started = true

      // Approval is the operator's decision to pay, not a way around the
      // spend control. Both auto-pay and manual approval are limit-checked.
      if (peerBudget && peerWindow) {
        const peerScope = `peer:${invoice.peerPubkey.toLowerCase()}`
        const peerSpent = await this.invoiceRepository.reserveBudget(
          peerScope,
          peerWindow.start,
          peerWindow.end,
          invoice.amountMsats,
          peerBudget.amountMsats,
          transaction.transaction,
        )
        if (peerSpent === undefined) {
          await transaction.rollback()
          return { reserved: false, peerBudget, peerWindow, globalBudget, globalWindow }
        }
      }

      if (globalBudget && globalWindow) {
        const globalSpent = await this.invoiceRepository.reserveBudget(
          'global',
          globalWindow.start,
          globalWindow.end,
          invoice.amountMsats,
          globalBudget.amountMsats,
          transaction.transaction,
        )
        if (globalSpent === undefined) {
          await transaction.rollback()
          return { reserved: false, peerBudget, peerWindow, globalBudget, globalWindow }
        }
      }

      // Persist the windows in the same transaction that reserves them so a
      // committed reservation can always be released by recovery.
      const windows = {
        autoPaid: auto,
        budgetPeriodStart: peerWindow?.start ?? null,
        budgetPeriodEnd: peerWindow?.end ?? null,
        globalBudgetPeriodStart: globalWindow?.start ?? null,
        globalBudgetPeriodEnd: globalWindow?.end ?? null,
      }
      if (attemptId) {
        const updated = await this.invoiceRepository.transitionAttempt(
          invoice.paymentHash,
          attemptId,
          [PeeringInvoiceStatus.PAYING],
          PeeringInvoiceStatus.PAYING,
          windows,
          transaction.transaction,
        )
        if (!updated) {
          await transaction.rollback()
          return { reserved: false, peerBudget, peerWindow, globalBudget, globalWindow }
        }
      } else {
        await this.invoiceRepository.update(invoice.paymentHash, windows, transaction.transaction)
      }

      await transaction.commit()
      started = false

      return { reserved: true, peerBudget, peerWindow, globalBudget, globalWindow }
    } catch (error) {
      if (started) {
        await transaction.rollback()
      }
      logger('unable to reserve a peering budget for %s: %o', invoice.paymentHash, error)

      return { reserved: false, peerBudget, peerWindow, globalBudget, globalWindow }
    }
  }


  private async notify(type: OperatorNotificationEventType, payload: Record<string, unknown>): Promise<void> {
    try {
      await this.notificationOutboxRepository.enqueue(type, payload)
    } catch (error) {
      logger('unable to enqueue %s: %o', type, error)
    }
  }
}
