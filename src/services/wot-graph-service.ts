import { randomBytes } from 'node:crypto'

import { ICacheAdapter } from '../@types/adapters'
import { Pubkey, Tag } from '../@types/base'
import { IEventRepository } from '../@types/repositories'
import { IWotGraphService } from '../@types/services'
import { Settings } from '../@types/settings'
import { EventKinds, EventTags } from '../constants/base'
import { createLogger } from '../factories/logger-factory'
import { toNostrEvent } from '../utils/event'

const logger = createLogger('wot-graph-service')

const HEX_PUBKEY_PATTERN = /^[0-9a-f]{64}$/i

export const DEFAULT_WOT_MAX_PUBKEYS = 500_000
export const DEFAULT_WOT_MAX_FOLLOW_LIST_READS = 10_000
export const DEFAULT_WOT_MAX_EDGES = 2_000_000
export const DEFAULT_WOT_MIN_REBUILD_INTERVAL_SECONDS = 60
export const WOT_FOLLOW_LIST_BATCH_SIZE = 100

// Every worker holds its own graph. A worker that applies a contact list publishes a new token here, and the others
// compare it with the one their graph was built under, so they rebuild too instead of keeping the old relationships.
export const WOT_INVALIDATION_KEY = 'wot:graph:invalidation'
// How long a worker trusts the token it read, so a lookup costs a cache read at most once per interval.
export const WOT_INVALIDATION_CHECK_INTERVAL_MS = 1000

// The longest delay a Node.js timer accepts; a longer wait is re-armed.
const MAX_TIMER_DELAY_MS = 2 ** 31 - 1

// An event author is always lowercase hex, but the value of a `p` tag is any string. One form for every key keeps an
// uppercase spelling from sitting in the graph and the cache next to the lowercase form of the same pubkey.
const normalizePubkey = (pubkey: string): Pubkey => pubkey.toLowerCase()

const followSetKey = (pubkey: Pubkey): string => `wot:follows:${normalizePubkey(pubkey)}`

type WotSettings = NonNullable<Settings['wot']>

const positiveIntegerOr = (value: unknown, fallback: number): number =>
  typeof value === 'number' && Number.isSafeInteger(value) && value > 0 ? value : fallback

const rebuildLimits = (wot: WotSettings | undefined) => ({
  maxPubkeys: positiveIntegerOr(wot?.maxPubkeys, DEFAULT_WOT_MAX_PUBKEYS),
  maxFollowListReads: positiveIntegerOr(wot?.maxFollowListReads, DEFAULT_WOT_MAX_FOLLOW_LIST_READS),
  maxEdges: positiveIntegerOr(wot?.maxEdges, DEFAULT_WOT_MAX_EDGES),
})

const minRebuildIntervalMs = (wot: WotSettings | undefined): number => {
  const seconds = wot?.minRebuildIntervalSeconds
  const valid = typeof seconds === 'number' && Number.isSafeInteger(seconds) && seconds >= 0
  return (valid ? seconds : DEFAULT_WOT_MIN_REBUILD_INTERVAL_SECONDS) * 1000
}

// The settings a built graph depends on. A graph built for one key must not
// answer for another: a hot-reloaded seed, depth or follower threshold would
// otherwise keep granting distances computed under the old values, and a
// changed rebuild limit applies at once.
const graphKey = (wot: WotSettings | undefined): string => {
  const { maxPubkeys, maxFollowListReads, maxEdges } = rebuildLimits(wot)
  return JSON.stringify([
    Boolean(wot?.enabled),
    wot?.seedPubkey ? normalizePubkey(wot.seedPubkey) : null,
    wot?.maxDepth ?? 2,
    wot?.minimumFollowers ?? 1,
    maxPubkeys,
    maxFollowListReads,
    maxEdges,
  ])
}

const extractFollowedPubkeys = (tags: Tag[]): Pubkey[] =>
  tags
    .filter((tag) => tag[0] === EventTags.Pubkey && typeof tag[1] === 'string' && tag[1].length > 0)
    .map((tag) => normalizePubkey(tag[1]))

export class WotGraphService implements IWotGraphService {
  private distances: Map<Pubkey, number> = new Map()

  private ready = false

  private builtKey: string | undefined

  private building: Promise<void> | undefined

  private rebuildQueued = false

  private rebuildRequested = false

  private rebuildTimer: NodeJS.Timeout | undefined

  private lastRebuildEndedAt: number | undefined

  // The invalidation token the current graph was built under, and the last one a rebuild was requested for.
  private builtInvalidation: string | undefined

  private requestedInvalidation: string | undefined

  private invalidationCheckedAt: number | undefined

  public constructor(
    private readonly cache: ICacheAdapter,
    private readonly eventRepository: IEventRepository,
    private readonly settings: () => Settings,
  ) {}

  public isReady(): boolean {
    return this.ready
  }

  public warmUp(): void {
    // Do NOT call ensureBuilt() when WoT is disabled: rebuild()'s
    // disabled-graph branch marks `ready = true` permanently, and if an
    // operator later hot-enables WoT at runtime, getDistance() would see
    // `ready` already true and skip rebuilding, leaving the graph
    // permanently empty until the worker restarts. Only warm up when
    // there's an actual graph to build.
    if (!this.settings().wot?.enabled) {
      return
    }
    void this.ensureBuilt()
  }

  public async getDistance(pubkey: Pubkey): Promise<number | undefined> {
    const wot = this.settings().wot
    if (!wot?.enabled || !wot.seedPubkey) {
      return undefined
    }

    if (pubkey === normalizePubkey(wot.seedPubkey)) {
      return 0
    }

    await this.checkInvalidation()
    await this.ensureBuilt()

    // Fail closed: if the settings changed and the rebuild for them did not
    // finish (it failed), do not answer from a graph built for other settings.
    if (this.builtKey !== graphKey(this.settings().wot)) {
      return undefined
    }

    return this.distances.get(pubkey)
  }

  public async isTrusted(pubkey: Pubkey): Promise<boolean> {
    return typeof (await this.getDistance(pubkey)) === 'number'
  }

  public async updateFollowList(pubkey: Pubkey, follows: Pubkey[]): Promise<void> {
    const wot = this.settings().wot
    if (!wot?.enabled) {
      return
    }

    // A `p` tag without a value passes the tag schema, so the list can hold something that is not a pubkey.
    const followed = follows.filter((entry) => typeof entry === 'string' && entry.length > 0).map(normalizePubkey)
    await this.cache.deleteKey(followSetKey(pubkey))
    if (followed.length) {
      await this.cache.addToSet(followSetKey(pubkey), followed)
    }

    // The other workers are told of every contact list: this worker's graph cannot say whether theirs holds the
    // pubkey, because it may not be built yet, or may not have caught up with a change the others already applied.
    // Each worker rebuilds at most once per wot.minRebuildIntervalSeconds however many tokens arrive.
    await this.publishInvalidation()

    // A pubkey outside this worker's trust graph publishing a new follow list can't change anyone's distance from
    // the seed here, so only rebuild when the change could actually matter. The event path never waits for the
    // rebuild, and requestRebuild() spaces these rebuilds out.
    if (
      normalizePubkey(pubkey) === normalizePubkey(wot.seedPubkey ?? '') ||
      this.distances.has(normalizePubkey(pubkey))
    ) {
      this.requestRebuild()
    }
  }

  // Tells the other workers that a contact list changed. The follow lists are written before this, so a worker that
  // sees the token and rebuilds reads the change.
  private async publishInvalidation(): Promise<void> {
    const token = `${Date.now()}-${randomBytes(8).toString('hex')}`
    try {
      // requestedInvalidation is left alone: the token may cover a change another worker published that this one
      // has not checked yet, and only checkInvalidation() or a rebuild that reads it can claim it.
      await this.cache.setKey(WOT_INVALIDATION_KEY, token)
    } catch (error) {
      logger('could not publish the wot graph invalidation: %o', error)
    }
  }

  private async readInvalidation(): Promise<string> {
    try {
      return (await this.cache.getKey(WOT_INVALIDATION_KEY)) || ''
    } catch (error) {
      logger('could not read the wot graph invalidation: %o', error)
      return this.builtInvalidation ?? ''
    }
  }

  // A token other than the one this graph was built under means another worker applied a contact list since. The
  // rebuild is requested like one for a contact list this worker handled, so it is spaced out the same way.
  private async checkInvalidation(): Promise<void> {
    const now = performance.now()
    if (
      this.invalidationCheckedAt !== undefined &&
      now - this.invalidationCheckedAt < WOT_INVALIDATION_CHECK_INTERVAL_MS
    ) {
      return
    }
    this.invalidationCheckedAt = now

    const token = await this.readInvalidation()
    if (this.ready && token !== this.builtInvalidation && token !== this.requestedInvalidation) {
      this.requestedInvalidation = token
      this.requestRebuild()
    }
  }

  private async ensureBuilt(): Promise<void> {
    // scheduleRebuild() hands back a rebuild that may already be in flight for
    // the previous settings, so check the key again once it finishes; a
    // second pass builds for the current settings. Two passes are enough: a
    // third settings change during the second pass is picked up by the next
    // call.
    for (let attempt = 0; attempt < 2; attempt++) {
      if (this.ready && this.builtKey === graphKey(this.settings().wot)) {
        return
      }
      await this.scheduleRebuild()
    }
  }

  // Ensures at most one rebuild runs at a time. A trigger that lands while a
  // rebuild is already in flight doesn't start a second one -- it just marks
  // that another rebuild should run once the current one finishes. Failures
  // are caught here (not left to the caller) so `this.building` always
  // clears -- otherwise every future call would keep awaiting the same
  // rejected promise until a restart.
  private scheduleRebuild(): Promise<void> {
    if (this.building) {
      this.rebuildQueued = true
      return this.building
    }

    // A rebuild that starts now reads every follow list stored before it, so
    // it answers any request still waiting.
    this.rebuildRequested = false
    clearTimeout(this.rebuildTimer)
    this.rebuildTimer = undefined

    this.building = this.rebuild()
      .catch((error) => {
        logger.error('wot graph rebuild failed: %o', error)
        // The graph was not replaced, so it is still older than the change that asked for this rebuild. Forgetting the
        // request lets the next token check ask again, spaced out like any other.
        this.requestedInvalidation = undefined
      })
      .finally(() => {
        this.building = undefined
        this.lastRebuildEndedAt = performance.now()
        if (this.rebuildQueued) {
          this.rebuildQueued = false
          void this.scheduleRebuild()
        } else {
          this.startRequestedRebuild()
        }
      })

    return this.building
  }

  // Rebuilds asked for by contact-list updates wait until
  // wot.minRebuildIntervalSeconds after the previous rebuild ended, and every
  // request made in the meantime is served by that one rebuild. Each request
  // re-arms the timer, so a changed interval applies from the next one.
  private requestRebuild(): void {
    this.rebuildRequested = true
    this.startRequestedRebuild()
  }

  private startRequestedRebuild(): void {
    if (!this.rebuildRequested || this.building) {
      return
    }

    clearTimeout(this.rebuildTimer)
    this.rebuildTimer = undefined
    const wait =
      this.lastRebuildEndedAt === undefined
        ? 0
        : this.lastRebuildEndedAt + minRebuildIntervalMs(this.settings().wot) - performance.now()
    if (wait <= 0) {
      void this.scheduleRebuild()
      return
    }

    this.rebuildTimer = setTimeout(
      () => {
        this.rebuildTimer = undefined
        this.startRequestedRebuild()
      },
      Math.min(Math.ceil(wait), MAX_TIMER_DELAY_MS),
    )
    this.rebuildTimer.unref()
  }

  private async rebuild(): Promise<void> {
    const wot = this.settings().wot
    const key = graphKey(wot)
    if (!wot?.enabled || !wot.seedPubkey) {
      this.distances = new Map()
      this.builtKey = key
      this.ready = true
      return
    }

    if (!HEX_PUBKEY_PATTERN.test(wot.seedPubkey)) {
      logger.error('wot.seedPubkey %o is not a 64-character hex pubkey; trust graph will be empty', wot.seedPubkey)
      this.distances = new Map()
      this.builtKey = key
      this.ready = true
      return
    }

    // Read before any follow list, so a change published after this is seen as newer than the graph. It becomes the
    // graph's token only when the graph replaces the old one.
    const startedUnder = await this.readInvalidation()

    const maxDepth = wot.maxDepth ?? 2
    const minimumFollowers = wot.minimumFollowers ?? 1
    const limits = rebuildLimits(wot)

    const distances = new Map<Pubkey, number>()
    // Persists across depth levels (not reset per level) so a candidate's
    // follower count reflects every already-trusted account that follows it,
    // not just the immediately preceding frontier -- matches minimumFollowers'
    // documented meaning at any maxDepth, not only maxDepth=2.
    const followerCounts = new Map<Pubkey, number>()
    // The seed is spelled as the operator wrote it, which the pattern allows in either case.
    const seed = normalizePubkey(wot.seedPubkey)
    let frontier = [seed]
    let reads = 0
    let edges = 0
    // Set when a limit stops the rebuild. Every layer before the current one
    // is complete and the current one only misses votes, so the graph kept is
    // part of the full graph, with the same distances.
    let stoppedAt: string | undefined

    for (let depth = 1; depth <= maxDepth && frontier.length && !stoppedAt; depth++) {
      const layerCandidates = new Set<Pubkey>()

      let start = 0
      while (start < frontier.length && !stoppedAt) {
        if (reads === limits.maxFollowListReads) {
          stoppedAt = 'wot.maxFollowListReads'
          break
        }
        // A follow list is materialised whole, so the batch is capped by what
        // the edge budget can still consume: with the budget nearly spent the
        // rebuild reads one list at a time instead of a full window whose
        // edges would only be discarded after the limit stopped the walk.
        const batch = frontier.slice(
          start,
          start +
            Math.min(
              WOT_FOLLOW_LIST_BATCH_SIZE,
              limits.maxFollowListReads - reads,
              Math.max(1, limits.maxEdges - edges),
            ),
        )
        start += batch.length
        reads += batch.length

        for (const follows of await this.getFollowLists(batch)) {
          // One account is one vote: a contact list that repeats a `p` tag must
          // not count more than once towards minimumFollowers.
          for (const followed of new Set(follows.map(normalizePubkey))) {
            if (edges === limits.maxEdges) {
              stoppedAt = 'wot.maxEdges'
              break
            }
            if (followed !== seed && !distances.has(followed)) {
              const followers = followerCounts.get(followed)
              if (followers === undefined && followerCounts.size === limits.maxPubkeys) {
                stoppedAt = 'wot.maxPubkeys'
                break
              }
              followerCounts.set(followed, (followers ?? 0) + 1)
              layerCandidates.add(followed)
            }
            edges++
          }
          if (stoppedAt) {
            break
          }
        }
      }

      // Direct follows of the seed are always trusted; deeper hops need at
      // least `minimumFollowers` already-trusted accounts pointing at them.
      const threshold = depth === 1 ? 1 : minimumFollowers
      const nextFrontier: Pubkey[] = []
      for (const candidate of layerCandidates) {
        if ((followerCounts.get(candidate) ?? 0) >= threshold) {
          distances.set(candidate, depth)
          nextFrontier.push(candidate)
        }
      }

      frontier = nextFrontier
    }

    this.distances = distances
    this.builtKey = key
    this.builtInvalidation = startedUnder
    this.ready = true
    if (stoppedAt) {
      logger.warn(
        'wot graph rebuild stopped at %s after %d follow list reads and %d follows; kept %d pubkeys within %d hops of %s',
        stoppedAt,
        reads,
        edges,
        distances.size,
        maxDepth,
        wot.seedPubkey,
      )
    } else {
      logger('rebuilt wot graph: %d pubkeys within %d hops of %s', distances.size, maxDepth, wot.seedPubkey)
    }
  }

  // Redis is the fast path once a pubkey's follow list has gone through
  // updateFollowList(); a pubkey that genuinely follows no one is
  // indistinguishable from an uncached one here and falls back to the DB on
  // every rebuild -- acceptable for a first pass, since that's the rare case
  // in a real follow graph. The pubkeys Redis has no list for share one query.
  private async getFollowLists(pubkeys: Pubkey[]): Promise<Pubkey[][]> {
    const lists = await Promise.all(pubkeys.map((pubkey) => this.cache.getSetMembers(followSetKey(pubkey))))

    // A `p` value that is not a 64-character hex key would be read as an
    // author prefix and match other authors' contact lists.
    const misses = [
      ...new Set(
        pubkeys
          .filter((pubkey, index) => !lists[index].length && HEX_PUBKEY_PATTERN.test(pubkey))
          .map((pubkey) => pubkey.toLowerCase()),
      ),
    ]
    if (!misses.length) {
      return lists
    }

    const stored = new Map<Pubkey, Pubkey[]>()
    const rows = await this.eventRepository.findByFilters([
      { kinds: [EventKinds.CONTACT_LIST], authors: misses, limit: misses.length },
    ])
    for (const row of rows) {
      const event = toNostrEvent(row)
      if (!stored.has(event.pubkey)) {
        stored.set(event.pubkey, extractFollowedPubkeys(event.tags))
      }
    }

    await Promise.all(
      pubkeys.map(async (pubkey, index) => {
        const follows = lists[index].length ? undefined : stored.get(pubkey.toLowerCase())
        if (follows?.length) {
          lists[index] = follows
          await this.cache.addToSet(followSetKey(pubkey), follows)
        }
      }),
    )

    return lists
  }
}
