import { PassThrough } from 'stream'
import { EventKinds } from '../constants/base'
import { DatabaseClient, EventId, Pubkey } from './base'
import { DvmJob } from './dvm'
import { DBEvent, Event } from './event'
import { FileHash, FileOwnership } from './file-store'
import { CreateInviteCodeOptions, InviteCode } from './invite-code'
import { Invoice } from './invoice'
import { Nip05Verification } from './nip05'
import { NotificationOutboxMessage, NotificationOutboxPayload } from './notification-outbox'
import {
  NotificationDeliveryLogEntry,
  NotificationDeliveryStatus,
  OperatorNotificationChannelType,
} from './operator-notifications'
import {
  PeeringAttestation,
  PeeringBudgetUsage,
  PeeringBudgetWindow,
  PeeringInvoice,
  PeeringInvoiceCounts,
  PeeringInvoiceStatus,
  PeeringPayment,
} from './peering'
import { Report } from './report'
import { EventKindsRange } from './settings'
import { SubscriptionFilter } from './subscription'
import { User } from './user'
import { UserSubscription } from './user-subscription'

export interface EventRetentionOptions {
  maxDays?: number
  /** Retention in days for subscribers on these plans, replacing `maxDays` for them while their access lasts. */
  planRetention?: { planId: string; maxDays: number }[]
  kindWhitelist?: (EventKinds | EventKindsRange)[]
  pubkeyWhitelist?: Pubkey[]
}

export interface EventPurgeCounts {
  deleted: number
  expired: number
  retained: number
}

export type ExposedPromiseKeys = 'then' | 'catch' | 'finally'

export type ReconciliationItem = Pick<DBEvent, 'event_created_at' | 'event_id'>

export interface IQueryResult<T> extends Pick<Promise<T>, keyof Promise<T> & ExposedPromiseKeys> {
  stream(options?: Record<string, any>): PassThrough & AsyncIterable<T>
}

export interface EventQueryOptions {
  /**
   * Limit applied to filters that omit `limit`. Defaults to
   * DEFAULT_FILTER_LIMIT. `0` means no limit, used for peer full feeds.
   */
  defaultLimit?: number
  /**
   * Exclude soft-deleted and expired rows in SQL, before the limit is applied.
   * Peer full feeds set this so dead rows cannot consume a page slot.
   */
  excludeDeleted?: boolean
}

export interface IEventRepository {
  create(event: Event): Promise<number>
  createMany(events: Event[]): Promise<number>
  upsert(event: Event): Promise<number>
  upsertMany(events: Event[]): Promise<number>
  findByFilters(filters: SubscriptionFilter[], options?: EventQueryOptions): IQueryResult<DBEvent[]>
  countByFilters(filters: SubscriptionFilter[], options?: { timeoutMs?: number }): Promise<number>
  findReconciliationItems(filter: SubscriptionFilter, limit?: number): IQueryResult<ReconciliationItem[]>
  findStoredReplaceable(pubkey: Pubkey, kind: number): IQueryResult<ReconciliationItem[]>
  deleteByPubkeyAndIds(pubkey: Pubkey, ids: EventId[]): Promise<number>
  deleteByPubkeyExceptKinds(pubkey: Pubkey, excludedKinds: number[]): Promise<number>
  hasActiveRequestToVanish(pubkey: Pubkey, client?: DatabaseClient): Promise<boolean>
  deleteExpiredAndRetained(options?: EventRetentionOptions): Promise<EventPurgeCounts>
}

export interface IInvoiceRepository {
  findById(id: string, client?: DatabaseClient): Promise<Invoice | undefined>
  upsert(invoice: Partial<Invoice>, client?: DatabaseClient): Promise<number>
  updateStatus(invoice: Pick<Invoice, 'id' | 'status'>, client?: DatabaseClient): Promise<Invoice | undefined>
  confirmInvoice(invoiceId: string, amountReceived: bigint, confirmedAt: Date, client?: DatabaseClient): Promise<void>
  updatePeriod(invoiceId: string, periodStart: Date, periodEnd: Date, client?: DatabaseClient): Promise<void>
  findPendingInvoices(offset?: number, limit?: number, client?: DatabaseClient): Promise<Invoice[]>
  /**
   * Completed peering invoices whose settlement never committed, oldest first.
   * `confirmed_at` stays null when the settlement transaction rolls back, so the
   * maintenance worker can retry them instead of stranding a paid peer.
   */
  findUnconfirmedPeeringInvoices(limit?: number, offset?: number, client?: DatabaseClient): Promise<Invoice[]>
  /** Increments the failed settlement counter for a completed peering invoice. */
  recordPeeringSettlementFailure(
    id: string,
    error: string,
    client?: DatabaseClient,
  ): Promise<{ attempts: number; lastError: string } | undefined>
  /**
   * Claims the one-time alert for a completed peering invoice at the threshold.
   * The caller enqueues the outbox row in the same transaction.
   */
  claimPeeringSettlementAlert(id: string, threshold: number, client?: DatabaseClient): Promise<boolean>
}

/**
 * The last row a page of peering payments ended on. Pages are ordered by
 * `(period_end, peer_pubkey)` and the next one starts strictly after this.
 */
export interface PeeringPaymentCursor {
  periodEnd: Date
  peerPubkey: Pubkey
}

export interface IPeeringPaymentRepository {
  findByPeer(pubkey: Pubkey, client?: DatabaseClient): Promise<PeeringPayment | undefined>
  /** Inserts an unpaid row when one does not exist, so the following lock always finds it. */
  ensureRow(pubkey: Pubkey, client: DatabaseClient): Promise<void>
  /** SELECT ... FOR UPDATE; must run inside a transaction. */
  lockByPeer(pubkey: Pubkey, client: DatabaseClient): Promise<PeeringPayment | undefined>
  save(payment: PeeringPayment, client?: DatabaseClient): Promise<PeeringPayment>
  /** Updates only the processor-check diagnostics, so a concurrent settlement is not overwritten. */
  recordCheck(pubkey: Pubkey, checkedAt: Date, error: string | null, client?: DatabaseClient): Promise<void>
  list(): Promise<PeeringPayment[]>
  /**
   * Active or renewal-pending relationships whose period ends by `before`, ordered by
   * `(period_end, peer_pubkey)`. Pass the last row of a page as `after` to continue.
   */
  findDueForRenewal(before: Date, limit: number, after?: PeeringPaymentCursor): Promise<PeeringPayment[]>
  /**
   * Active or renewal-pending relationships whose period has ended by `now`, ordered by
   * `(period_end, peer_pubkey)`. Pass the last row of a page as `after` to continue.
   */
  findPeriodEnded(now: Date, limit: number, after?: PeeringPaymentCursor): Promise<PeeringPayment[]>
}

export interface IFileOwnershipRepository {
  /** Records that the pubkey owns the file. Resolves with whether it was new: a repeated upload of it is not. */
  add(file: Omit<FileOwnership, 'createdAt'>): Promise<boolean>
  find(ownerPubkey: Pubkey, sha256: FileHash): Promise<FileOwnership | undefined>
  /** Resolves with whether the pubkey owned the file. */
  remove(ownerPubkey: Pubkey, sha256: FileHash): Promise<boolean>
  /** How many pubkeys own the file: the stored bytes can go when the last one removes it. */
  countOwners(sha256: FileHash): Promise<number>
  /** Bytes of the files the pubkey owns, for its quota. */
  usageOf(ownerPubkey: Pubkey): Promise<number>
}

export interface IPeeringAttestationRepository {
  /** Latest accepted owner attestation for this relay key. */
  findByRelayPubkey(pubkey: Pubkey, client?: DatabaseClient): Promise<PeeringAttestation | undefined>
  /** Replaces the relay's previous attestation with the accepted request. */
  save(attestation: PeeringAttestation, client?: DatabaseClient): Promise<PeeringAttestation>
}

/**
 * The last row a page of stale paying invoices ended on. Pages are ordered by
 * `(payment_activity_at, payment_hash)` with null activity first, and the next
 * one starts strictly after this.
 */
export interface PeeringInvoiceCursor {
  paymentActivityAt: Date | null
  paymentHash: string
}

export interface IPeeringInvoiceRepository {
  /**
   * Inserts once per payment hash; returns the stored row and whether it was new.
   * `peerMismatch` is set when a different peer already owns the hash, in which
   * case the stored row is returned untouched and its seen count is not bumped.
   */
  insertIfNew(
    invoice: PeeringInvoice,
    client?: DatabaseClient,
  ): Promise<{ inserted: boolean; invoice: PeeringInvoice; peerMismatch: boolean }>
  findByHash(paymentHash: string, client?: DatabaseClient): Promise<PeeringInvoice | undefined>
  update(
    paymentHash: string,
    changes: Partial<
      Pick<
        PeeringInvoice,
        | 'status'
        | 'reason'
        | 'autoPaid'
        | 'paidAt'
        | 'budgetPeriodStart'
        | 'budgetPeriodEnd'
        | 'globalBudgetPeriodStart'
        | 'globalBudgetPeriodEnd'
        | 'termPeriodSeconds'
      >
    >,
    client?: DatabaseClient,
    /** When set, only update a row currently in one of these states. */
    onlyFrom?: PeeringInvoiceStatus[],
  ): Promise<PeeringInvoice | undefined>
  /** Atomically moves one row from an allowed state; undefined when another writer won. */
  claim(
    paymentHash: string,
    from: PeeringInvoiceStatus[],
    to: PeeringInvoiceStatus,
    client?: DatabaseClient,
  ): Promise<PeeringInvoice | undefined>
  /** Claims an invoice for a new wallet attempt and records its attempt id. */
  claimForAttempt(
    paymentHash: string,
    from: PeeringInvoiceStatus[],
    to: PeeringInvoiceStatus,
    attemptId: string,
    changes?: Partial<PeeringInvoice>,
    client?: DatabaseClient,
  ): Promise<PeeringInvoice | undefined>
  /** Transitions only the invoice still owned by `attemptId` in one of `from`. */
  transitionAttempt(
    paymentHash: string,
    attemptId: string,
    from: PeeringInvoiceStatus[],
    to: PeeringInvoiceStatus,
    changes?: Partial<PeeringInvoice>,
    client?: DatabaseClient,
  ): Promise<PeeringInvoice | undefined>
  /**
   * Transitions a PAYING invoice whose attempt has been idle since
   * `staleBefore`. Serializes failure recovery against payment submission.
   */
  transitionStale(
    paymentHash: string,
    attemptId: string | undefined,
    staleBefore: Date,
    to: PeeringInvoiceStatus,
    changes?: Partial<PeeringInvoice>,
    client?: DatabaseClient,
  ): Promise<PeeringInvoice | undefined>
  list(statuses?: PeeringInvoiceStatus[], limit?: number): Promise<PeeringInvoice[]>
  /**
   * One page of PAYING invoices idle since `staleBefore`, oldest activity first.
   * Pass the last row of a page as `after` to continue.
   */
  listStalePaying(staleBefore: Date, limit: number, after?: PeeringInvoiceCursor): Promise<PeeringInvoice[]>
  /** Atomically adds `amount` when the resulting spend stays inside `limit`. */
  reserveBudget(
    scope: string,
    periodStart: Date,
    periodEnd: Date,
    amountMsats: bigint,
    limitMsats: bigint,
    client: DatabaseClient,
  ): Promise<bigint | undefined>
  releaseBudget(scope: string, periodStart: Date, amountMsats: bigint, client: DatabaseClient): Promise<void>
  /** Budget counters only for the windows being summarised, never the whole history. */
  listBudgets(windows: Pick<PeeringBudgetWindow, 'scope' | 'periodStart'>[]): Promise<PeeringBudgetUsage[]>
  /** Invoice counts for many windows in one grouped query, keyed by scope. */
  countInWindows(windows: PeeringBudgetWindow[]): Promise<Map<string, PeeringInvoiceCounts>>
  /** Deletes budget windows older than `before`, returning the number removed. */
  pruneBudgets(before: Date): Promise<number>
}

export interface IUserSubscriptionRepository {
  findByPubkey(pubkey: Pubkey, client?: DatabaseClient): Promise<UserSubscription | undefined>
  upsert(subscription: Omit<UserSubscription, 'createdAt' | 'updatedAt'>, client?: DatabaseClient): Promise<number>
  /**
   * Applies `changes` only while the stored row still matches `expected` (status, plan, period end
   * and grace end), so a payment confirmed after the row was read is not overwritten.
   * Returns false when the row has changed.
   */
  updateIfCurrent(
    expected: UserSubscription,
    changes: Partial<Pick<UserSubscription, 'status' | 'graceEndsAt'>>,
    client?: DatabaseClient,
  ): Promise<boolean>
  /**
   * Subscriptions whose period ends by `before` and that need a renewal invoice: active ones, and
   * renewal-pending ones whose invoice has expired unpaid. `offset` skips rows already tried.
   */
  findDueForRenewal(before: Date, limit?: number, offset?: number, client?: DatabaseClient): Promise<UserSubscription[]>
  /** Active or renewal-pending subscriptions whose period has ended by `now`. */
  findPeriodEnded(now: Date, limit?: number, offset?: number, client?: DatabaseClient): Promise<UserSubscription[]>
  /** Past-due subscriptions whose grace period has ended by `now`. */
  findGraceEnded(now: Date, limit?: number, offset?: number, client?: DatabaseClient): Promise<UserSubscription[]>
}

export interface IUserRepository {
  findByPubkey(pubkey: Pubkey, client?: DatabaseClient): Promise<User | undefined>
  /**
   * Writes only the fields `user` supplies. An existing row keeps everything else — admission,
   * vanish state and the ToS timestamp are never reset by omission — and a missing row is
   * created with `false` for the flags, except that its vanish state comes from the stored
   * request-to-vanish events when the caller does not give one.
   *
   * Resolves with the number of rows written, so `0` means the row already existed.
   */
  upsert(user: Partial<User>, client?: DatabaseClient): Promise<number>
  getBalanceByPubkey(pubkey: Pubkey, client?: DatabaseClient): Promise<bigint>
  isVanished(pubkey: Pubkey, client?: DatabaseClient): Promise<boolean>
  setVanished(pubkey: Pubkey, vanished: boolean, client?: DatabaseClient): Promise<number>
  admitUser(pubkey: Pubkey, admittedAt: Date, client?: DatabaseClient): Promise<void>
  revokeAdmission(pubkey: Pubkey, client?: DatabaseClient): Promise<number>
  findAdmittedPubkeys(limit: number, client?: DatabaseClient): Promise<Pubkey[]>
}

export interface Nip05VerificationAdminListQuery {
  domain?: string
  verified?: boolean
  stale?: boolean
  minFailures?: number
  verifyExpirationMs: number
  limit: number
  offset: number
}

export interface INip05VerificationRepository {
  findByPubkey(pubkey: Pubkey): Promise<Nip05Verification | undefined>
  upsert(verification: Nip05Verification): Promise<number>
  /**
   * Upsert only while `profileEventId` is still the author's current kind-0
   * event, decided in the same statement as the write. A slow verification must
   * not restore an identity that a newer profile already replaced or removed.
   */
  upsertIfCurrentProfile?(verification: Nip05Verification, profileEventId: string): Promise<number>
  /**
   * Update only the row this re-check read, and only if no newer check has
   * landed. A profile change or delete in the meantime wins.
   */
  updateIfIdentityUnchanged?(verification: Nip05Verification, expected: Nip05Verification): Promise<number>
  findPendingVerifications(updateFrequencyMs: number, maxFailures: number, limit: number): Promise<Nip05Verification[]>
  listForAdmin(query: Nip05VerificationAdminListQuery): Promise<{ rows: Nip05Verification[]; total: number }>
  deleteByPubkey(pubkey: Pubkey): Promise<number>
}

export interface IInviteCodeRepository {
  create(code: string, options?: CreateInviteCodeOptions): Promise<InviteCode>
  findByCode(code: string): Promise<InviteCode | undefined>
  claimCode(code: string, pubkey: Pubkey): Promise<boolean>
  findActiveCodes(limit?: number): Promise<InviteCode[]>
  deleteExpiredCodes(): Promise<number>
}

export interface IDvmJobRepository {
  create(id: string, requesterPubkey: Pubkey, kind: number): Promise<DvmJob>
  findById(id: string): Promise<DvmJob | undefined>
  assignWorker(id: string, workerIndex: number): Promise<boolean>
  updateStatus(
    job: Pick<DvmJob, 'id' | 'status'> & Partial<Pick<DvmJob, 'resultEventId' | 'error'>>,
  ): Promise<DvmJob | undefined>
  findPendingJobs(limit?: number, kinds?: number[]): Promise<DvmJob[]>
}

export interface IReportRepository {
  create(report: Omit<Report, 'id' | 'createdAt'>): Promise<Report>
  /** Inserts every row in a single transaction, so a mid-batch failure leaves none of them. */
  createMany(reports: Omit<Report, 'id' | 'createdAt'>[]): Promise<Report[]>
  findByEventId(eventId: EventId): Promise<Report[]>
  findActionable(limit?: number): Promise<Report[]>
  /** Every distinct actionable report target, unpaginated -- feeds the hidden-content cache's boot-time warm-up. */
  findActionableTargets(): Promise<{ reportedPubkey: Pubkey | null; reportedEventId: EventId | null }[]>
}

export interface INotificationDeliveryLogRepository {
  append(
    entry: {
      outboxId: string | null
      eventType: string
      targetId: string
      targetType: OperatorNotificationChannelType
      status: NotificationDeliveryStatus
      attemptNumber: number
      errorSnippet: string | null
    },
    client?: DatabaseClient,
  ): Promise<void>
  findRecent(
    limit?: number,
    filters?: { status?: NotificationDeliveryStatus; eventType?: string },
    client?: DatabaseClient,
  ): Promise<NotificationDeliveryLogEntry[]>
  findSuccessfulTargetIds(outboxId: string, client?: DatabaseClient): Promise<string[]>
  deleteOlderThan(cutoff: Date, client?: DatabaseClient): Promise<number>
}

export interface INotificationOutboxRepository {
  enqueue(
    eventType: string,
    payload: NotificationOutboxPayload,
    client?: DatabaseClient,
  ): Promise<NotificationOutboxMessage>
  claimBatch(limit: number, client?: DatabaseClient): Promise<NotificationOutboxMessage[]>
  markDelivered(id: string, client?: DatabaseClient): Promise<void>
  markFailed(
    id: string,
    error: string,
    attemptCount: number,
    maxAttempts: number,
    baseDelayMs: number,
    client?: DatabaseClient,
  ): Promise<void>
  deleteTerminalOlderThan(cutoff: Date, client?: DatabaseClient): Promise<number>
}
