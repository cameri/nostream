import {
  always,
  applySpec,
  ifElse,
  is,
  isNil,
  map,
  omit,
  path,
  paths,
  pipe,
  prop,
  propSatisfies,
} from 'ramda'
import { Settings } from '../@types/settings'

import {
  ContextMetadataKey,
  DEFAULT_FILTER_LIMIT,
  EventDeduplicationMetadataKey,
  EventExpirationTimeMetadataKey,
  EventKinds,
} from '../constants/base'
import { DatabaseClient, EventId, Pubkey } from '../@types/base'
import { DBEvent, Event } from '../@types/event'
import {
  BannedEvent,
  EventPurgeCounts,
  EventQueryOptions,
  EventRetentionOptions,
  IEventRepository,
  IQueryResult,
  ReconciliationItem,
} from '../@types/repositories'
import { toBuffer, toJSON } from '../utils/transform'
import { createLogger } from '../factories/logger-factory'
import { isGenericTagQuery, isGeohashPrefixCriterion, stripGeohashPrefixWildcard } from '../utils/filter'
import { SubscriptionFilter } from '../@types/subscription'

const logger = createLogger('event-repository')
const RETENTION_BATCH_SIZE = 1000
const SECONDS_PER_DAY = 86400

type HexCriterionGroups = {
  exact: string[]
  even: string[]
  odd: string[]
}

/** Default text-search configuration when nip50.language is unset. */
const DEFAULT_TS_CONFIG = 'simple'
/** Maximum search query length when nip50.maxQueryLength is unset. */
const DEFAULT_MAX_SEARCH_QUERY_LENGTH = 256

interface FilterConditionFlags {
  isSearchQuery: boolean
}

export class EventRepository implements IEventRepository {
  public constructor(
    private readonly masterDbClient: DatabaseClient,
    private readonly readReplicaDbClient: DatabaseClient,
    private readonly settings?: () => Settings,
  ) {}

  public findByFilters(
    filters: SubscriptionFilter[],
    options?: EventQueryOptions,
  ): IQueryResult<DBEvent[]> {
    logger('querying for %o', filters)
    if (!Array.isArray(filters) || !filters.length) {
      throw new Error('Filters cannot be empty')
    }
    const defaultLimit = options?.defaultLimit ?? DEFAULT_FILTER_LIMIT
    const now = Math.floor(Date.now() / 1000)
    const isSearchQueries: boolean[] = []
    const queries = filters.map((currentFilter) => {
      const builder = this.readReplicaDbClient<DBEvent>('events')

      const { isSearchQuery } = this.applyFilterConditions(builder, currentFilter)
      isSearchQueries.push(isSearchQuery)

      if (options?.excludeDeleted) {
        // Handler-side filtering is too late once LIMIT has been applied: a
        // soft-deleted or expired row would otherwise use a page slot.
        builder.whereNull('events.deleted_at').andWhere((bd) => {
          bd.whereNull('events.expires_at').orWhere('events.expires_at', '>', now)
        })
      }

      if (isSearchQuery) {
        const tsConfig = this.getNip50Language()
        const nip50Settings = this.settings?.()
        const maxLen = nip50Settings?.nip50?.maxQueryLength ?? DEFAULT_MAX_SEARCH_QUERY_LENGTH
        const searchQuery = currentFilter.search.trim().slice(0, maxLen)
        const searchSelection = this.readReplicaDbClient.raw(
          'events.*, ts_rank(to_tsvector(?::regconfig, event_content), plainto_tsquery(?::regconfig, ?)) AS search_rank',
          [tsConfig, tsConfig, searchQuery],
        )
        builder.select(searchSelection)
      }

      if (typeof currentFilter.limit === 'number') {
        builder.limit(currentFilter.limit)
      } else if (defaultLimit > 0) {
        builder.limit(defaultLimit)
      }
      this.applyFilterOrder(builder, currentFilter, isSearchQuery)

      return builder
    })

    if (queries.length === 1) {
      return queries[0]
    }

    const query = this.unionFilterQueries(queries)
    this.applyFilterOrder(query, filters[0], isSearchQueries[0])

    return query
  }

  public async countByFilters(
    filters: SubscriptionFilter[],
    options?: { timeoutMs?: number },
  ): Promise<number> {
    logger('counting events for %o', filters)

    if (!Array.isArray(filters) || !filters.length) {
      throw new Error('Filters cannot be empty')
    }

    const now = Math.floor(Date.now() / 1000)

    const queries = filters.map((currentFilter) => {
      const builder = this.readReplicaDbClient<DBEvent>('events').select('events.event_id')

      this.applyFilterConditions(builder, currentFilter)

      if (typeof currentFilter.limit === 'number') {
        builder.limit(currentFilter.limit).orderBy('event_created_at', 'DESC').orderBy('event_id', 'asc')
      }

      builder.whereNull('events.deleted_at').andWhere((bd) => {
        bd.whereNull('events.expires_at').orWhere('events.expires_at', '>', now)
      })

      return builder
    })

    const query = queries.length === 1 ? queries[0] : this.unionFilterQueries(queries)

    // Rows are already unique: EXISTS never repeats an event and UNION drops overlaps between filters.
    const countQuery = this.readReplicaDbClient.from(query.as('matching_events')).count({ count: '*' })
    if (typeof options?.timeoutMs === 'number') {
      countQuery.timeout(options.timeoutMs, { cancel: true })
    }
    const result = await countQuery.first()

    return Number(result?.count ?? 0)
  }

  /**
   * Every live event matching the filter as (created_at, id), oldest first, for NIP-77 set
   * reconciliation. The filter's limit is ignored on purpose: reconciliation compares whole sets, so
   * truncating one side would report the cut-off events as missing. Deleted and expired events are
   * excluded because they must never be advertised to a peer. `limit` is a safety cap for callers
   * that refuse oversized sets (they ask for one more row than they accept); it is never a window.
   */
  public findReconciliationItems(filter: SubscriptionFilter, limit?: number): IQueryResult<ReconciliationItem[]> {
    logger('querying reconciliation items for %o', filter)

    const now = Math.floor(Date.now() / 1000)
    const builder = this.readReplicaDbClient<DBEvent>('events').select('events.event_created_at', 'events.event_id')

    this.applyFilterConditions(builder, filter)

    builder
      .whereNull('events.deleted_at')
      .andWhere((bd) => {
        bd.whereNull('events.expires_at').orWhere('events.expires_at', '>', now)
      })
      .orderBy('events.event_created_at', 'asc')
      .orderBy('events.event_id', 'asc')

    if (typeof limit === 'number') {
      builder.limit(limit)
    }

    return builder as unknown as IQueryResult<ReconciliationItem[]>
  }

  /**
   * The event that holds an author's slot for a replaceable kind without a d-tag (0, 3, 10000-19999), as
   * (created_at, id). It reads the row the replaceable upsert compares against, so it ignores what a
   * subscription would hide: NIP-56 reported events, soft-deleted and expired rows still occupy the slot.
   * It reads the primary rather than a replica, since the caller asks right after a write.
   */
  public findStoredReplaceable(pubkey: Pubkey, kind: number): IQueryResult<ReconciliationItem[]> {
    logger('querying the stored replaceable event of kind %d for %s', kind, pubkey)

    return this.masterDbClient<DBEvent>('events')
      .select('events.event_created_at', 'events.event_id')
      .where('events.event_pubkey', toBuffer(pubkey))
      .where('events.event_kind', kind)
      .orderBy('events.event_created_at', 'desc')
      .orderBy('events.event_id', 'asc')
      .limit(1) as unknown as IQueryResult<ReconciliationItem[]>
  }

  // Wraps every query so each keeps its own ORDER BY and LIMIT. first.union(rest) would put the
  // first query's ORDER BY and LIMIT after the UNION, applying them to the whole result.
  private unionFilterQueries(queries: any[]): any {
    return this.readReplicaDbClient.union(queries, true)
  }

  private applyFilterOrder(builder: any, currentFilter: SubscriptionFilter, isSearchQuery: boolean): void {
    if (isSearchQuery) {
      // NIP-50: sort by relevance (ts_rank) descending, then by event_id for stability
      builder.orderBy('search_rank', 'DESC').orderBy('event_id', 'asc')
    } else if (typeof currentFilter.limit === 'number') {
      builder.orderBy('event_created_at', 'DESC').orderBy('event_id', 'asc')
    } else {
      builder.orderBy('event_created_at', 'asc').orderBy('event_id', 'asc')
    }
  }

  private applyFilterConditions(builder: any, currentFilter: SubscriptionFilter): FilterConditionFlags {
    this.applyHexFilterConditions(builder, currentFilter)
    this.applyActionableReportExclusion(builder)

    if (Array.isArray(currentFilter.kinds)) {
      builder.whereIn('event_kind', currentFilter.kinds)
    }

    if (typeof currentFilter.since === 'number') {
      builder.where('event_created_at', '>=', currentFilter.since)
    }

    if (typeof currentFilter.until === 'number') {
      builder.where('event_created_at', '<=', currentFilter.until)
    }

    // NIP-50: full-text search condition
    let isSearchQuery = false
    if (typeof currentFilter.search === 'string' && currentFilter.search.trim().length > 0) {
      const nip50Settings = this.settings?.()
      if (nip50Settings?.nip50?.enabled) {
        const tsConfig = this.getNip50Language()
        const maxLen = nip50Settings.nip50.maxQueryLength ?? DEFAULT_MAX_SEARCH_QUERY_LENGTH
        const searchQuery = currentFilter.search.trim().slice(0, maxLen)
        builder.andWhereRaw(
          'to_tsvector(?::regconfig, event_content) @@ plainto_tsquery(?::regconfig, ?)',
          [tsConfig, tsConfig, searchQuery],
        )
        isSearchQuery = true
      }
    }

    this.applyGenericTagFilterConditions(builder, currentFilter)

    return { isSearchQuery }
  }

  /**
   * NIP-56: excludes events matching an actionable report -- a pubkey-targeted
   * report hides every event from that pubkey, an event-targeted report hides
   * just that event. No-op unless both nip56.enabled and
   * nip56.hideActionableReports are set, so relays not using this feature pay
   * no extra query cost.
   */
  private applyActionableReportExclusion(builder: any): void {
    const nip56Settings = this.settings?.()?.nip56
    if (!nip56Settings?.enabled || !nip56Settings?.hideActionableReports) {
      return
    }

    builder.whereNotExists(function () {
      this.select('id')
        .from('reports')
        .where('reports.actionable', true)
        .andWhere((bd: any) => {
          bd.whereRaw('reports.reported_event_id = events.event_id').orWhereRaw(
            'reports.reported_pubkey = events.event_pubkey',
          )
        })
    })
  }

  /** Resolve the PostgreSQL text-search configuration name from settings. */
  private getNip50Language(): string {
    return this.settings?.()?.nip50?.language ?? DEFAULT_TS_CONFIG
  }

  private applyHexFilterConditions(builder: any, currentFilter: SubscriptionFilter): void {
    builder.andWhere((bd) => {
      this.applyHexCriteria(bd, ['event_pubkey'], currentFilter.authors)
    })

    builder.andWhere((bd) => {
      this.applyHexCriteria(bd, ['event_id'], currentFilter.ids)
    })
  }

  private applyHexCriteria(builder: any, tableFields: string[], criteria?: string[]): void {
    if (typeof criteria === 'undefined') {
      return
    }

    if (!criteria.length) {
      builder.whereRaw('1 = 0')
      return
    }

    const groups = this.groupHexCriteria(criteria)

    tableFields.forEach((tableField) => {
      if (groups.exact.length) {
        builder.orWhereIn(tableField, groups.exact.map(toBuffer))
      }

      groups.even.forEach((prefix) => {
        builder.orWhereRaw(`substring("${tableField}" from 1 for ?) = ?`, [prefix.length >> 1, toBuffer(prefix)])
      })

      groups.odd.forEach((prefix) => {
        builder.orWhereRaw(`substring("${tableField}" from 1 for ?) BETWEEN ? AND ?`, [
          (prefix.length >> 1) + 1,
          `\\x${prefix}0`,
          `\\x${prefix}f`,
        ])
      })
    })
  }

  private groupHexCriteria(criteria: string[]): HexCriterionGroups {
    return criteria.reduce<HexCriterionGroups>(
      (groups, criterion) => {
        if (criterion.length === 64) {
          groups.exact.push(criterion)
        } else if (criterion.length % 2 === 0) {
          groups.even.push(criterion)
        } else {
          groups.odd.push(criterion)
        }

        return groups
      },
      {
        exact: [],
        even: [],
        odd: [],
      },
    )
  }

  private applyGenericTagFilterConditions(builder: any, currentFilter: SubscriptionFilter): void {
    const tagFilters = Object.entries(currentFilter).filter(([filterName]) => isGenericTagQuery(filterName))

    tagFilters.forEach(([filterName, criteria]) => {
      this.applyGenericTagCriteria(builder, filterName, criteria as string[])
    })
  }

  // One EXISTS per tag name, so every tag name must match. A single join on event_tags can't do
  // that, since each tag row has only one name.
  private applyGenericTagCriteria(builder: any, filterName: string, criteria: string[]): void {
    if (!criteria.length) {
      builder.andWhere((bd) => {
        bd.andWhereRaw('1 = 0')
      })
      return
    }

    const values = criteria.filter((criterion) => !isGeohashPrefixCriterion(filterName, criterion))
    const prefixes = criteria.filter((criterion) => isGeohashPrefixCriterion(filterName, criterion))

    builder.whereExists((subquery) => {
      subquery
        .select(this.readReplicaDbClient.raw('1'))
        .from('event_tags')
        .whereColumn('event_tags.event_id', 'events.event_id')
        .where('event_tags.tag_name', filterName[1])
        .where((bd) => {
          if (values.length) {
            bd.whereIn('event_tags.tag_value', values)
          }

          prefixes.forEach((prefix) => {
            bd.orWhere('event_tags.tag_value', 'like', `${stripGeohashPrefixWildcard(prefix)}%`)
          })
        })
    })
  }

  public async create(event: Event): Promise<number> {
    return this.insert(event).then(prop('rowCount') as () => number, () => 0)
  }

  public async createMany(events: Event[]): Promise<number> {
    if (!events.length) {
      return 0
    }

    const rows = events.map((event) => this.toInsertRow(event))

    return this.masterDbClient('events')
      .insert(rows)
      .onConflict()
      .ignore()
      .then(prop('rowCount') as () => number, () => 0)
  }

  private toInsertRow(event: Event) {
    return applySpec({
      event_id: pipe(prop('id'), toBuffer),
      event_pubkey: pipe(prop('pubkey'), toBuffer),
      event_created_at: prop('created_at'),
      event_kind: prop('kind'),
      event_tags: pipe(prop('tags'), toJSON),
      event_content: prop('content'),
      event_signature: pipe(prop('sig'), toBuffer),
      remote_address: path([ContextMetadataKey as any, 'remoteAddress', 'address']),
      expires_at: ifElse(
        propSatisfies(is(Number), EventExpirationTimeMetadataKey),
        prop(EventExpirationTimeMetadataKey as any),
        always(null),
      ),
    })(event)
  }

  private insert(event: Event) {
    logger('inserting event: %o', event)
    const row = this.toInsertRow(event)

    return this.masterDbClient('events').insert(row).onConflict().ignore()
  }

  public upsert(event: Event): Promise<number> {
    logger('upserting event: %o', event)

    const row = this.toUpsertRow(event)

    const query = this.masterDbClient('events')
      .insert(row)
      // NIP-16: Replaceable Events
      // NIP-33: Parameterized Replaceable Events
      .onConflict(
        this.masterDbClient.raw(
          '(event_pubkey, event_kind, event_deduplication) WHERE (event_kind = 0 OR event_kind = 3 OR event_kind = 41 OR (event_kind >= 10000 AND event_kind < 20000)) OR (event_kind >= 30000 AND event_kind < 40000)',
        ),
      )
      .merge(omit(['event_pubkey', 'event_kind', 'event_deduplication'])(row))
      .where(function () {
        this.where('events.event_created_at', '<', row.event_created_at).orWhere(function () {
          this.where('events.event_created_at', '=', row.event_created_at).andWhere(
            'events.event_id',
            '>',
            row.event_id,
          )
        })
      })

    return {
      then: <T1, T2>(
        onfulfilled: (value: number) => T1 | PromiseLike<T1>,
        onrejected: (reason: any) => T2 | PromiseLike<T2>,
      ) => query.then(prop('rowCount') as () => number).then(onfulfilled, onrejected),
      catch: <T>(onrejected: (reason: any) => T | PromiseLike<T>) => query.catch(onrejected),
      toString: (): string => query.toString(),
    } as Promise<number>
  }

  public async upsertMany(events: Event[]): Promise<number> {
    if (!events.length) {
      return 0
    }

    const rows = events.map((event) => this.toUpsertRow(event))

    return this.masterDbClient('events')
      .insert(rows)
      .onConflict(
        this.masterDbClient.raw(
          '(event_pubkey, event_kind, event_deduplication) WHERE (event_kind = 0 OR event_kind = 3 OR event_kind = 41 OR (event_kind >= 10000 AND event_kind < 20000)) OR (event_kind >= 30000 AND event_kind < 40000)',
        ),
      )
      .merge([
        'deleted_at',
        'event_content',
        'event_created_at',
        'event_id',
        'event_signature',
        'event_tags',
        'expires_at',
      ])
      .whereRaw(
        '("events"."event_created_at" < "excluded"."event_created_at" or ("events"."event_created_at" = "excluded"."event_created_at" and "events"."event_id" > "excluded"."event_id"))',
      )
      .then(prop('rowCount') as () => number, () => 0)
  }

  private toUpsertRow(event: Event) {
    const toJSON = (input: any) => JSON.stringify(input)

    return applySpec<DBEvent>({
      event_id: pipe(prop('id'), toBuffer),
      event_pubkey: pipe(prop('pubkey'), toBuffer),
      event_created_at: prop('created_at'),
      event_kind: prop('kind'),
      event_tags: pipe(prop('tags'), toJSON),
      event_content: prop('content'),
      event_signature: pipe(prop('sig'), toBuffer),
      event_deduplication: ifElse(
        propSatisfies(isNil, EventDeduplicationMetadataKey),
        pipe(paths([['pubkey'], ['kind']]), toJSON),
        pipe(prop(EventDeduplicationMetadataKey as any), toJSON),
      ),
      remote_address: path([ContextMetadataKey as any, 'remoteAddress', 'address']),
      expires_at: ifElse(
        propSatisfies(is(Number), EventExpirationTimeMetadataKey),
        prop(EventExpirationTimeMetadataKey as any),
        always(null),
      ),
      deleted_at: always(null),
    })(event)
  }

  public deleteByPubkeyAndIds(pubkey: string, eventIdsToDelete: EventId[]): Promise<number> {
    logger('deleting events from %s: %o', pubkey, eventIdsToDelete)

    return this.masterDbClient('events')
      .where('event_pubkey', toBuffer(pubkey))
      .whereIn('event_id', map(toBuffer)(eventIdsToDelete))
      .whereNot('event_kind', EventKinds.REQUEST_TO_VANISH)
      // NIP-09: a deletion request against a deletion request has no effect. The kind is written into the statement
      // rather than bound, so the bind parameters MAX_IMPORTED_DELETION_TARGETS counts on stay as they are.
      .whereRaw(`"event_kind" <> ${EventKinds.DELETE}`)
      .whereNull('deleted_at')
      .update({
        deleted_at: this.masterDbClient.raw('now()'),
      })
  }

  public deleteByPubkeyExceptKinds(pubkey: string, excludedKinds: number[]): Promise<number> {
    logger('deleting events from %s except kinds %o', pubkey, excludedKinds)

    return this.masterDbClient('events')
      .where('event_pubkey', toBuffer(pubkey))
      .whereNotIn('event_kind', excludedKinds)
      .whereNull('deleted_at')
      .update({
        deleted_at: this.masterDbClient.raw('now()'),
      })
  }

  public async banEvent(id: EventId, reason?: string): Promise<void> {
    logger('banning event %s', id)

    await this.masterDbClient.transaction(async (trx) => {
      // An insert that passed the trigger's check before this ban commits cannot be seen by the update below. This
      // lock conflicts with the row exclusive lock of every insert, so the ban waits for the inserts in flight to
      // commit (and then deletes them) and the inserts that come after it see the ban. It is held only for this
      // transaction, and a ban that cannot get it in time fails instead of stalling writes for long.
      await trx.raw("set local lock_timeout = '5s'")
      await trx.raw('lock table events in share row exclusive mode')

      await trx('banned_events')
        .insert({ event_id: toBuffer(id), reason: reason ?? null })
        .onConflict('event_id')
        .merge(['reason'])

      await trx('events')
        .where('event_id', toBuffer(id))
        .whereNull('deleted_at')
        .update({ deleted_at: trx.raw('now()') })
    })
  }

  public async unbanEvent(id: EventId): Promise<boolean> {
    const removed = await this.masterDbClient('banned_events').where('event_id', toBuffer(id)).delete()

    return removed > 0
  }

  // Read from the master: an event banned a moment ago must not be accepted from a replica that has not caught up.
  public async isEventBanned(id: EventId): Promise<boolean> {
    const row = await this.masterDbClient('banned_events').select('event_id').where('event_id', toBuffer(id)).first()

    return Boolean(row)
  }

  // Read from the master and unfiltered: a replica that is behind, or a report that hides the event from queries, must
  // not make a stored event look missing.
  public async isEventStored(id: EventId): Promise<boolean> {
    const row = await this.masterDbClient('events').select('event_id').where('event_id', toBuffer(id)).first()

    return Boolean(row)
  }

  public async findBannedEvents(): Promise<BannedEvent[]> {
    const rows: { event_id: Buffer; reason: string | null }[] = await this.masterDbClient('banned_events')
      .select('event_id', 'reason')
      .orderBy('banned_at', 'desc')

    return rows.map((row) => ({ id: row.event_id.toString('hex'), reason: row.reason }))
  }

  // The answer becomes the user's stored vanish state, so it is never read from a replica that may lag.
  public async hasActiveRequestToVanish(
    pubkey: string,
    client: DatabaseClient = this.masterDbClient,
  ): Promise<boolean> {
    const result = await client('events')
      .select('event_id')
      .where('event_pubkey', toBuffer(pubkey))
      .where('event_kind', EventKinds.REQUEST_TO_VANISH)
      .whereNull('deleted_at')
      .first()

    return Boolean(result)
  }

  public deleteExpiredAndRetained(options?: EventRetentionOptions): Promise<EventPurgeCounts> {
    const now = Math.floor(Date.now() / 1000)
    const maxDays = options?.maxDays

    if (typeof maxDays !== 'number' || isNaN(maxDays) || maxDays <= 0) {
      logger('skipping purge: retention.maxDays is not a positive number')
      return Promise.resolve({
        deleted: 0,
        expired: 0,
        retained: 0,
      })
    }

    const retentionLimit = now - maxDays * SECONDS_PER_DAY
    // Anything the retention rule purges is older than the latest of the limits, which is what the counts use.
    const countLimit = Math.max(
      retentionLimit,
      ...this.getPlanRetention(options).map((plan) => now - plan.maxDays * SECONDS_PER_DAY),
    )

    logger(
      'deleting expired and retained events (retentionLimit: %d, now: %d, batchSize: %d)',
      retentionLimit,
      now,
      RETENTION_BATCH_SIZE,
    )

    const candidates = this.buildRetentionCandidateQuery(now, retentionLimit, options)

    const query = this.masterDbClient('events')
      .whereIn('event_id', candidates)
      .del(['deleted_at', 'expires_at', 'event_created_at'])

    const getPromise = () => query.then((rows: any) => this.mapToPurgeCounts(rows, now, countLimit))

    return {
      then: <T1, T2>(
        onfulfilled?: ((value: EventPurgeCounts) => T1 | PromiseLike<T1>) | null,
        onrejected?: ((reason: any) => T2 | PromiseLike<T2>) | null,
      ) => getPromise().then(onfulfilled as any, onrejected as any),
      catch: <T>(onrejected?: ((reason: any) => T | PromiseLike<T>) | null) => getPromise().catch(onrejected as any),
      finally: (onfinally?: (() => void) | null) => getPromise().finally(onfinally as any),
      toString: (): string => query.toString(),
    } as Promise<EventPurgeCounts> & { toString(): string }
  }

  private buildRetentionCandidateQuery(
    now: number,
    retentionLimit: number,
    options?: EventRetentionOptions,
  ): any {
    const planRetention = this.getPlanRetention(options)
    const subscribersOf = (planIds: string[]) =>
      this.masterDbClient('user_subscriptions')
        .select('pubkey')
        .whereIn('plan_id', planIds)
        .whereNot('status', 'expired')
        .where((access) =>
          access
            .whereRaw('COALESCE(grace_ends_at, current_period_end) IS NULL')
            .orWhereRaw('COALESCE(grace_ends_at, current_period_end) > ?', [new Date(now * 1000)]),
        )

    return this.masterDbClient('events')
      .select('event_id')
      .where((builder) => {
        builder.where('expires_at', '<', now).orWhereNotNull('deleted_at')

        if (!planRetention.length) {
          builder.orWhere('event_created_at', '<', retentionLimit)
          return
        }

        // Subscribers on a plan with its own retention are held to it instead of the global one.
        builder.orWhere((global) =>
          global
            .where('event_created_at', '<', retentionLimit)
            .whereNotIn('event_pubkey', subscribersOf(planRetention.map(({ planId }) => planId))),
        )
        for (const { planId, maxDays } of planRetention) {
          builder.orWhere((plan) =>
            plan
              .where('event_created_at', '<', now - maxDays * SECONDS_PER_DAY)
              .whereIn('event_pubkey', subscribersOf([planId])),
          )
        }
      })
      .modify((query) => {
        this.applyRetentionKindWhitelist(query, options?.kindWhitelist)

        if (Array.isArray(options?.pubkeyWhitelist) && options.pubkeyWhitelist.length > 0) {
          query.whereNotIn('event_pubkey', map(toBuffer)(options.pubkeyWhitelist))
        }
      })
      .limit(RETENTION_BATCH_SIZE)
  }

  private getPlanRetention(options?: EventRetentionOptions): { planId: string; maxDays: number }[] {
    return (options?.planRetention ?? []).filter(
      ({ maxDays }) => typeof maxDays === 'number' && !isNaN(maxDays) && maxDays > 0,
    )
  }

  private applyRetentionKindWhitelist(query: any, kindWhitelist?: EventRetentionOptions['kindWhitelist']): void {
    const seen = new Set<string>()
    const configuredWhitelist = Array.isArray(kindWhitelist) ? kindWhitelist : []
    const dedupedWhitelist = [...configuredWhitelist, EventKinds.REQUEST_TO_VANISH].filter((item) => {
      const key = Array.isArray(item) ? `range:${item[0]}-${item[1]}` : `kind:${item}`

      if (seen.has(key)) {
        return false
      }

      seen.add(key)
      return true
    })
    query.whereNot((builder) => {
      dedupedWhitelist.forEach((kindOrRange) => {
        if (Array.isArray(kindOrRange)) {
          builder.orWhereBetween('event_kind', kindOrRange)
        } else {
          builder.orWhere('event_kind', kindOrRange)
        }
      })
    })
  }

  private mapToPurgeCounts(
    deletedRows: Pick<DBEvent, 'deleted_at' | 'expires_at' | 'event_created_at'>[],
    now: number,
    retentionLimit: number,
  ): EventPurgeCounts {
    return deletedRows.reduce((counts, row) => {
      if (row.deleted_at) {
        counts.deleted += 1
      } else if (typeof row.expires_at === 'number' && row.expires_at < now) {
        counts.expired += 1
      } else if (row.event_created_at < retentionLimit) {
        counts.retained += 1
      }

      return counts
    }, {
      deleted: 0,
      expired: 0,
      retained: 0,
    })
  }
}
