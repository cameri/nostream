import { DatabaseClient } from '../@types/base'
import {
  DBPeeringInvoice,
  PeeringBudgetUsage,
  PeeringBudgetWindow,
  PeeringInvoice,
  PeeringInvoiceCounts,
  PeeringInvoiceReason,
  PeeringInvoiceStatus,
} from '../@types/peering'
import { IPeeringInvoiceRepository, PeeringInvoiceCursor } from '../@types/repositories'
import { createLogger } from '../factories/logger-factory'
import { fromBuffer, toBuffer } from '../utils/transform'

const logger = createLogger('peering-invoice-repository')

const toRow = (invoice: PeeringInvoice): DBPeeringInvoice => ({
  payment_hash: invoice.paymentHash,
  event_id: invoice.eventId,
  peer_pubkey: toBuffer(invoice.peerPubkey),
  bolt11: invoice.bolt11,
  amount_msats: invoice.amountMsats.toString(),
  status: invoice.status,
  reason: invoice.reason ?? null,
  auto_paid: invoice.autoPaid,
  budget_period_start: invoice.budgetPeriodStart ?? null,
  budget_period_end: invoice.budgetPeriodEnd ?? null,
  global_budget_period_start: invoice.globalBudgetPeriodStart ?? null,
  global_budget_period_end: invoice.globalBudgetPeriodEnd ?? null,
  payment_attempt_id: invoice.paymentAttemptId ?? null,
  payment_activity_at: invoice.paymentActivityAt ?? null,
  term_period_seconds: invoice.termPeriodSeconds ?? null,
  expires_at: invoice.expiresAt ?? null,
  seen_count: invoice.seenCount,
  paid_at: invoice.paidAt ?? null,
  created_at: invoice.createdAt,
  updated_at: invoice.updatedAt,
})

const fromRow = (row: DBPeeringInvoice): PeeringInvoice => ({
  paymentHash: row.payment_hash,
  eventId: row.event_id,
  peerPubkey: Buffer.isBuffer(row.peer_pubkey) ? fromBuffer(row.peer_pubkey) : String(row.peer_pubkey),
  bolt11: row.bolt11,
  amountMsats: BigInt(row.amount_msats),
  status: row.status,
  reason: (row.reason as PeeringInvoiceReason | null) ?? null,
  autoPaid: Boolean(row.auto_paid),
  budgetPeriodStart: row.budget_period_start,
  budgetPeriodEnd: row.budget_period_end,
  globalBudgetPeriodStart: row.global_budget_period_start,
  globalBudgetPeriodEnd: row.global_budget_period_end,
  paymentAttemptId: row.payment_attempt_id,
  paymentActivityAt: row.payment_activity_at,
  termPeriodSeconds: row.term_period_seconds,
  expiresAt: row.expires_at,
  seenCount: row.seen_count,
  paidAt: row.paid_at,
  createdAt: row.created_at,
  updatedAt: row.updated_at,
})

const firstRow = (result: any): any => (Array.isArray(result) ? result[0] : result?.rows?.[0])
const allRows = (result: any): any[] => (Array.isArray(result) ? result : Array.isArray(result?.rows) ? result.rows : [])

export class PeeringInvoiceRepository implements IPeeringInvoiceRepository {
  public constructor(private readonly dbClient: DatabaseClient) {}

  public async findByHash(
    paymentHash: string,
    client: DatabaseClient = this.dbClient,
  ): Promise<PeeringInvoice | undefined> {
    const row = await client<DBPeeringInvoice>('peering_invoices').where({ payment_hash: paymentHash }).first()

    return row ? fromRow(row) : undefined
  }

  public async insertIfNew(
    invoice: PeeringInvoice,
    client: DatabaseClient = this.dbClient,
  ): Promise<{ inserted: boolean; invoice: PeeringInvoice; peerMismatch: boolean }> {
    const rows = await client<DBPeeringInvoice>('peering_invoices')
      .insert(toRow(invoice))
      .onConflict('payment_hash')
      .ignore()
      .returning('*')

    if (rows.length > 0) {
      return { inserted: true, invoice: fromRow(rows[0]), peerMismatch: false }
    }

    const existing = await this.findByHash(invoice.paymentHash, client)
    if (!existing) {
      throw new Error(`Unable to load peering invoice ${invoice.paymentHash}`)
    }

    // A second peer must not claim (or inflate) another peer's row. Leave the
    // stored row alone and let the buyer service hold it for review.
    if (existing.peerPubkey.toLowerCase() !== invoice.peerPubkey.toLowerCase()) {
      return { inserted: false, invoice: existing, peerMismatch: true }
    }

    const now = new Date()
    const updatedRows = await client<DBPeeringInvoice>('peering_invoices')
      .where({ payment_hash: invoice.paymentHash })
      .update({
        seen_count: client.raw('seen_count + 1'),
        updated_at: now,
      })
      .returning('*')

    if (updatedRows.length > 0) {
      return { inserted: false, invoice: fromRow(updatedRows[0]), peerMismatch: false }
    }

    return {
      inserted: false,
      invoice: (await this.findByHash(invoice.paymentHash, client)) ?? existing,
      peerMismatch: false,
    }
  }

  public async update(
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
        | 'paymentAttemptId'
        | 'paymentActivityAt'
        | 'termPeriodSeconds'
      >
    >,
    client: DatabaseClient = this.dbClient,
    onlyFrom?: PeeringInvoiceStatus[],
  ): Promise<PeeringInvoice | undefined> {
    const patch: Record<string, unknown> = { updated_at: new Date() }
    if (changes.status !== undefined) {
      patch.status = changes.status
    }
    if (changes.reason !== undefined) {
      patch.reason = changes.reason
    }
    if (changes.autoPaid !== undefined) {
      patch.auto_paid = changes.autoPaid
    }
    if (changes.paidAt !== undefined) {
      patch.paid_at = changes.paidAt
    }
    if (changes.budgetPeriodStart !== undefined) {
      patch.budget_period_start = changes.budgetPeriodStart
    }
    if (changes.budgetPeriodEnd !== undefined) {
      patch.budget_period_end = changes.budgetPeriodEnd
    }
    if (changes.globalBudgetPeriodStart !== undefined) {
      patch.global_budget_period_start = changes.globalBudgetPeriodStart
    }
    if (changes.globalBudgetPeriodEnd !== undefined) {
      patch.global_budget_period_end = changes.globalBudgetPeriodEnd
    }
    if (changes.paymentAttemptId !== undefined) {
      patch.payment_attempt_id = changes.paymentAttemptId
    }
    if (changes.paymentActivityAt !== undefined) {
      patch.payment_activity_at = changes.paymentActivityAt
    }
    if (changes.termPeriodSeconds !== undefined) {
      patch.term_period_seconds = changes.termPeriodSeconds
    }
    if (changes.paymentActivityAt !== undefined) {
      patch.payment_activity_at = changes.paymentActivityAt
    }

    if (onlyFrom?.length === 0) {
      return undefined
    }
    const query = client<DBPeeringInvoice>('peering_invoices').where({ payment_hash: paymentHash })
    if (onlyFrom) {
      query.whereIn('status', onlyFrom)
    }
    const rows = await query.update(patch).returning('*')

    return rows.length > 0 ? fromRow(rows[0]) : undefined
  }

  public async claim(
    paymentHash: string,
    from: PeeringInvoiceStatus[],
    to: PeeringInvoiceStatus,
    client: DatabaseClient = this.dbClient,
  ): Promise<PeeringInvoice | undefined> {
    const rows = await client<DBPeeringInvoice>('peering_invoices')
      .where({ payment_hash: paymentHash })
      .whereIn('status', from)
      .whereNot('status', to)
      .update({ status: to, updated_at: new Date() })
      .returning('*')

    return rows.length > 0 ? fromRow(rows[0]) : undefined
  }

  public async claimForAttempt(
    paymentHash: string,
    from: PeeringInvoiceStatus[],
    to: PeeringInvoiceStatus,
    attemptId: string,
    changes: Partial<PeeringInvoice> = {},
    client: DatabaseClient = this.dbClient,
  ): Promise<PeeringInvoice | undefined> {
    const rows = await client<DBPeeringInvoice>('peering_invoices')
      .where({ payment_hash: paymentHash })
      .whereIn('status', from)
      .whereNot('status', to)
      .update(
        this.attemptPatch(attemptId, to, {
          ...changes,
          // Windows belong to the attempt that reserved them; a fresh attempt
          // must never inherit a stale release scope.
          budgetPeriodStart: null,
          budgetPeriodEnd: null,
          globalBudgetPeriodStart: null,
          globalBudgetPeriodEnd: null,
          paymentActivityAt: new Date(),
        }),
      )
      .returning('*')

    return rows.length > 0 ? fromRow(rows[0]) : undefined
  }

  public async transitionAttempt(
    paymentHash: string,
    attemptId: string,
    from: PeeringInvoiceStatus[],
    to: PeeringInvoiceStatus,
    changes: Partial<PeeringInvoice> = {},
    client: DatabaseClient = this.dbClient,
  ): Promise<PeeringInvoice | undefined> {
    const rows = await client<DBPeeringInvoice>('peering_invoices')
      .where({ payment_hash: paymentHash, payment_attempt_id: attemptId })
      .whereIn('status', from)
      .update(this.attemptPatch(attemptId, to, changes))
      .returning('*')

    return rows.length > 0 ? fromRow(rows[0]) : undefined
  }

  public async transitionStale(
    paymentHash: string,
    attemptId: string | undefined,
    staleBefore: Date,
    to: PeeringInvoiceStatus,
    changes: Partial<PeeringInvoice> = {},
    client: DatabaseClient = this.dbClient,
  ): Promise<PeeringInvoice | undefined> {
    const rows = await client<DBPeeringInvoice>('peering_invoices')
      .where({ payment_hash: paymentHash })
      .whereIn('status', [PeeringInvoiceStatus.PAYING])
      .where((builder) => {
        if (attemptId) {
          builder.where('payment_attempt_id', attemptId)
        }
        builder.where((stale) => {
          stale.whereNull('payment_activity_at').orWhere('payment_activity_at', '<', staleBefore)
        })
      })
      .update(this.attemptPatch(attemptId, to, changes))
      .returning('*')

    return rows.length > 0 ? fromRow(rows[0]) : undefined
  }

  private attemptPatch(
    attemptId: string | undefined,
    status: PeeringInvoiceStatus,
    changes: Partial<PeeringInvoice>,
  ): Record<string, unknown> {
    const patch: Record<string, unknown> = {
      status,
      ...(attemptId ? { payment_attempt_id: attemptId } : {}),
      updated_at: new Date(),
    }
    if (changes.reason !== undefined) {
      patch.reason = changes.reason
    }
    if (changes.autoPaid !== undefined) {
      patch.auto_paid = changes.autoPaid
    }
    if (changes.paidAt !== undefined) {
      patch.paid_at = changes.paidAt
    }
    if (changes.budgetPeriodStart !== undefined) {
      patch.budget_period_start = changes.budgetPeriodStart
    }
    if (changes.budgetPeriodEnd !== undefined) {
      patch.budget_period_end = changes.budgetPeriodEnd
    }
    if (changes.globalBudgetPeriodStart !== undefined) {
      patch.global_budget_period_start = changes.globalBudgetPeriodStart
    }
    if (changes.globalBudgetPeriodEnd !== undefined) {
      patch.global_budget_period_end = changes.globalBudgetPeriodEnd
    }
    if (changes.termPeriodSeconds !== undefined) {
      patch.term_period_seconds = changes.termPeriodSeconds
    }
    if (changes.paymentActivityAt !== undefined) {
      patch.payment_activity_at = changes.paymentActivityAt
    }

    return patch
  }

  public async list(statuses?: PeeringInvoiceStatus[], limit = 100): Promise<PeeringInvoice[]> {
    const query = this.dbClient<DBPeeringInvoice>('peering_invoices').orderBy('created_at', 'desc').limit(limit)
    if (statuses?.length) {
      query.whereIn('status', statuses)
    }

    const rows = await query
    return rows.map(fromRow)
  }

  /**
   * Stuck payments are the oldest ones. Order by last wallet activity so a
   * capped page never hides them, and page by `(payment_activity_at,
   * payment_hash)` so a pass can walk the whole backlog.
   */
  public async listStalePaying(
    staleBefore: Date,
    limit: number,
    after?: PeeringInvoiceCursor,
  ): Promise<PeeringInvoice[]> {
    const query = this.dbClient<DBPeeringInvoice>('peering_invoices')
      .where('status', PeeringInvoiceStatus.PAYING)
      .where((stale) => stale.whereNull('payment_activity_at').orWhere('payment_activity_at', '<', staleBefore))
      .orderBy([
        { column: 'payment_activity_at', order: 'asc', nulls: 'first' },
        { column: 'payment_hash', order: 'asc' },
      ])
      .limit(limit)

    if (after) {
      query.where((builder) => {
        if (after.paymentActivityAt === null) {
          builder
            .where((nulls) =>
              nulls.whereNull('payment_activity_at').andWhere('payment_hash', '>', after.paymentHash),
            )
            .orWhereNotNull('payment_activity_at')
        } else {
          builder
            .where('payment_activity_at', '>', after.paymentActivityAt)
            .orWhere((same) =>
              same
                .where('payment_activity_at', '=', after.paymentActivityAt)
                .andWhere('payment_hash', '>', after.paymentHash),
            )
        }
      })
    }

    const rows = await query
    return rows.map(fromRow)
  }

  public async reserveBudget(
    scope: string,
    periodStart: Date,
    periodEnd: Date,
    amountMsats: bigint,
    limitMsats: bigint,
    client: DatabaseClient,
  ): Promise<bigint | undefined> {
    if (amountMsats < 0n) {
      throw new Error('budget reservation amount must be non-negative')
    }

    const result = await client.raw(
      `INSERT INTO peering_budgets (scope, period_start, period_end, spent_msats)
       SELECT ?, ?, ?, ?
       WHERE CAST(? AS bigint) <= CAST(? AS bigint)
       ON CONFLICT (scope, period_start) DO UPDATE
       SET spent_msats = peering_budgets.spent_msats + EXCLUDED.spent_msats,
           period_end = EXCLUDED.period_end
       WHERE peering_budgets.spent_msats <= CAST(? AS bigint) - CAST(? AS bigint)
       RETURNING spent_msats`,
      [
        scope,
        periodStart,
        periodEnd,
        amountMsats.toString(),
        amountMsats.toString(),
        limitMsats.toString(),
        limitMsats.toString(),
        amountMsats.toString(),
      ],
    )
    const row = firstRow(result)
    if (!row) {
      logger('budget %s exhausted for period %s', scope, periodStart.toISOString())
      return undefined
    }

    return BigInt(row.spent_msats)
  }

  public async releaseBudget(
    scope: string,
    periodStart: Date,
    amountMsats: bigint,
    client: DatabaseClient,
  ): Promise<void> {
    if (amountMsats < 0n) {
      throw new Error('budget release amount must be non-negative')
    }

    await client.raw(
      `UPDATE peering_budgets
       SET spent_msats = GREATEST(spent_msats - ?, 0)
       WHERE scope = ? AND period_start = ?`,
      [amountMsats.toString(), scope, periodStart],
    )
  }

  public async countInWindow(
    peerPubkey: string | undefined,
    start: Date,
    end: Date,
  ): Promise<{ received: number; paid: number; held: number }> {
    const result = await this.dbClient.raw(
      `SELECT COUNT(*) AS received,
              COUNT(*) FILTER (WHERE status = 'paid') AS paid,
              COUNT(*) FILTER (WHERE status IN ('held', 'failed')) AS held
       FROM peering_invoices
       WHERE created_at >= ? AND created_at < ?
       ${peerPubkey ? 'AND peer_pubkey = ?' : ''}`,
      peerPubkey ? [start, end, toBuffer(peerPubkey)] : [start, end],
    )
    const row = firstRow(result) ?? {}

    return {
      received: Number(row.received ?? 0),
      paid: Number(row.paid ?? 0),
      held: Number(row.held ?? 0),
    }
  }

  public async listBudgets(
    windows: Pick<PeeringBudgetWindow, 'scope' | 'periodStart'>[],
  ): Promise<PeeringBudgetUsage[]> {
    if (!windows.length) {
      return []
    }

    // The primary key is (scope, period_start), so the composite condition reads
    // only the windows the admin request is about instead of the whole history.
    const placeholders = windows.map(() => '(?, ?)').join(', ')
    const bindings = windows.flatMap((window) => [window.scope, window.periodStart])
    const rows = await this.dbClient<any>('peering_budgets')
      .whereRaw(`(scope, period_start) in (${placeholders})`, bindings)
      .orderBy('period_start', 'desc')

    return rows.map((row) => ({
      scope: row.scope,
      periodStart: row.period_start,
      periodEnd: row.period_end,
      spentMsats: BigInt(row.spent_msats),
    }))
  }

  public async countInWindows(windows: PeeringBudgetWindow[]): Promise<Map<string, PeeringInvoiceCounts>> {
    if (!windows.length) {
      return new Map()
    }

    // One query for the global window and every peer window. A null peer is the
    // global scope: it joins all invoices inside its own time range.
    const values = windows.map(() => '(?::text, ?::bytea, ?::timestamptz, ?::timestamptz)').join(', ')
    const bindings = windows.flatMap((window) => [
      window.scope,
      window.peerPubkey ? toBuffer(window.peerPubkey) : null,
      window.periodStart,
      window.periodEnd,
    ])
    const result = await this.dbClient.raw(
      `SELECT w.scope AS scope,
              COUNT(i.payment_hash) AS received,
              COUNT(*) FILTER (WHERE i.status = 'paid') AS paid,
              COUNT(*) FILTER (WHERE i.status IN ('held', 'failed')) AS held
       FROM (VALUES ${values}) AS w(scope, peer_pubkey, window_start, window_end)
       LEFT JOIN peering_invoices i
         ON (w.peer_pubkey IS NULL OR i.peer_pubkey = w.peer_pubkey)
        AND i.created_at >= w.window_start
        AND i.created_at < w.window_end
       GROUP BY w.scope`,
      bindings,
    )

    return new Map(
      allRows(result).map((row) => [
        String(row.scope),
        {
          received: Number(row.received ?? 0),
          paid: Number(row.paid ?? 0),
          held: Number(row.held ?? 0),
        },
      ]),
    )
  }

  public async pruneBudgets(before: Date): Promise<number> {
    return this.dbClient('peering_budgets').where('period_start', '<', before).delete()
  }
}
