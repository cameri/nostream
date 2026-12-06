import { recordEvent as recordAdaptivePowEvent } from '../utils/adaptive-pow'
import { ContextMetadataKey, EventExpirationTimeMetadataKey, EventKinds } from '../constants/base'
import { attemptValidation } from '../utils/validation'
import { eventSchema } from '../schemas/event-schema'
import {
  extractNip05FromEvent,
  isDomainAllowed,
  Nip05VerificationOutcome,
  parseNip05Identifier,
  verifyNip05Identifier,
} from '../utils/nip05'
import { Event, ExpiringEvent } from '../@types/event'
import { UserSubscription } from '../@types/user-subscription'
import { EventRateLimit, Settings } from '../@types/settings'
import {
  getEventExpiration,
  getPublicKey,
  getRelayPrivateKey,
  isEventIdValid,
  isEventKindOrRangeMatch,
  isEventSignatureValid,
  isExpiredEvent,
  isProtectedEvent,
} from '../utils/event'
import {
  areSubscriptionsEnabled,
  findSubscriptionPlan,
  getAccessEndsAt,
  getSubscriptionPlans,
  hasSubscriptionAccess,
} from '../utils/subscription'
import { isAuthRequired } from '../utils/nip42'
import {
  IEventRepository,
  INip05VerificationRepository,
  IUserRepository,
  IUserSubscriptionRepository,
} from '../@types/repositories'
import { IEventStrategy, IMessageHandler } from '../@types/message-handlers'
import {
  NO_SUBSCRIPTION_PLAN,
  SUBSCRIPTION_PLAN_PREFIX,
  subscriptionPlanCacheKey,
} from '../constants/caching'
import { createEventCommandResult } from '../telemetry/event-metrics'
import { createLogger } from '../factories/logger-factory'
import {
  EventAdmissionContext,
  getEventLimitError,
  getEventValidationError,
  getNip05VerificationError,
  getRequestToVanishError,
  getUserAdmissionError,
} from '../utils/event-admission'
import { Factory } from '../@types/base'
import { ICacheAdapter } from '../@types/adapters'
import { IncomingEventMessage } from '../@types/messages'
import { IRateLimiter, IRateLimiterResult } from '../@types/utils'
import { IWebSocketAdapter } from '../@types/adapters'
import { IWotGraphService } from '../@types/services'
import { Nip05Verification } from '../@types/nip05'
import { WebSocketAdapterEvent } from '../constants/adapter'
import { recordModerationRateLimitHitSafely } from '../utils/moderation-rate-limit-stats'

/**
 * Why an event was admitted or refused, in the terms the wire needs.
 *
 * `limited` always carries a backoff — the strategy's estimate when it has one,
 * the period when it does not. `unavailable` is our fault, not the client's, and
 * must not be announced as `rate-limited`: every client would back off for a
 * backend outage.
 */
type RateLimitVerdict = { status: 'allowed' } | { status: 'limited'; retryAfterMs: number } | { status: 'unavailable' }

const logger = createLogger('event-message-handler')

export class EventMessageHandler implements IMessageHandler {
  public constructor(
    protected readonly webSocket: IWebSocketAdapter,
    protected readonly strategyFactory: Factory<IEventStrategy<Event, Promise<void>>, [Event, IWebSocketAdapter]>,
    protected readonly eventRepository: IEventRepository,
    protected readonly userRepository: IUserRepository,
    private readonly settings: () => Settings,
    private readonly nip05VerificationRepository: INip05VerificationRepository,
    private readonly cache: ICacheAdapter,
    private readonly rateLimiter: Factory<IRateLimiter>,
    private readonly wotGraphService: IWotGraphService,
    private readonly userSubscriptionRepository?: IUserSubscriptionRepository,
  ) {}

  private readonly subscriptionReads = new WeakMap<Event, Promise<UserSubscription | undefined>>()

  public async handleMessage(message: IncomingEventMessage): Promise<void> {
    let [, event] = message

    event[ContextMetadataKey] = message[ContextMetadataKey]

    let reason = await this.isEventValid(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    if (isExpiredEvent(event)) {
      logger('event %s rejected: expired', event.id)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, 'event is expired'))
      return
    }

    event = this.addExpirationMetadata(event)

    const rateLimit = await this.isRateLimited(event)
    if (rateLimit.status === 'limited') {
      logger('event %s rejected: rate-limited', event.id)
      void recordModerationRateLimitHitSafely(this.cache, {
        pubkey: event.pubkey,
        ip: event[ContextMetadataKey]?.remoteAddress?.address,
      })
      this.webSocket.emit(
        WebSocketAdapterEvent.Message,
        createEventCommandResult(event.id, false, 'rate-limited: slow down', String(rateLimit.retryAfterMs)),
      )
      return
    }

    if (rateLimit.status === 'unavailable') {
      // Not the client's fault, so it gets `error:` and no backoff: telling it to
      // slow down would make every client back off at once for our outage.
      logger('event %s rejected: rate limiter unavailable', event.id)
      this.webSocket.emit(
        WebSocketAdapterEvent.Message,
        createEventCommandResult(event.id, false, 'error: rate limiter unavailable'),
      )
      return
    }

    reason = await this.canAcceptEvent(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    reason = this.isAuthenticationRequired(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    reason = await this.isProtectedEventBlocked(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    reason = await this.isBlockedByRequestToVanish(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    reason = await this.isUserAdmitted(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    reason = await this.checkNip05Verification(event)
    if (reason) {
      logger('event %s rejected: %s', event.id, reason)
      this.webSocket.emit(WebSocketAdapterEvent.Message, createEventCommandResult(event.id, false, reason))
      return
    }

    // Recorded here, not inside canAcceptEvent's PoW branch: only events that
    // clear every admission check up to this point (PoW, blacklist, auth,
    // NIP-05, ...) should count toward the load signal. Recording earlier
    // would let cheap, easily-rejected spam (e.g. from rotating pubkeys) push
    // the difficulty to ceiling for everyone without the attacker ever doing
    // any real work. Note: a duplicate/no-op write still counts here, since
    // dedup is decided later inside the event strategy's own execute().
    const powSettings = this.settings().limits?.event?.pow
    if (powSettings?.enabled && event.kind !== EventKinds.PEERING_REQUEST) {
      recordAdaptivePowEvent(powSettings.periodMs)
    }

    const strategy = this.strategyFactory([event, this.webSocket])

    if (typeof strategy?.execute !== 'function') {
      this.webSocket.emit(
        WebSocketAdapterEvent.Message,
        createEventCommandResult(event.id, false, 'error: event not supported'),
      )
      return
    }

    try {
      await strategy.execute(event)
      await this.processNip05MetadataIfCurrent(event)
    } catch (error) {
      logger.error('error handling message', message, error)
      this.webSocket.emit(
        WebSocketAdapterEvent.Message,
        createEventCommandResult(event.id, false, 'error: unable to process event'),
      )
    }
  }

  protected getRelayPublicKey(): string {
    const relayPrivkey = getRelayPrivateKey(this.settings().info.relay_url)
    return getPublicKey(relayPrivkey)
  }

  protected async canAcceptEvent(event: Event): Promise<string | undefined> {
    return getEventLimitError(event, this.admissionContext())
  }

  protected isAuthenticationRequired(event: Event): string | undefined {
    if (!isAuthRequired(this.settings())) {
      return
    }

    // The owner signs the establishment record, but the relay key is the live
    // identity on the socket. The strategy verifies both.
    if (event.kind === EventKinds.PEERING_REQUEST) {
      return
    }

    if (this.getRelayPublicKey() === event.pubkey) {
      return
    }

    if (!this.webSocket.getAuthenticatedPubkeys().has(event.pubkey)) {
      return 'auth-required: authentication is required to publish events'
    }
  }

  protected async isProtectedEventBlocked(event: Event): Promise<string | undefined> {
    if (isProtectedEvent(event)) {
      if (!this.webSocket.getAuthenticatedPubkeys().has(event.pubkey)) {
        return 'auth-required: this event may only be published by its author'
      }
    }

    const checkEmbedded = async (evt: Event, depth = 0): Promise<boolean> => {
      if (depth > 10) {
        return false // Prevent infinite loops or excessive recursion
      }
      if ((evt.kind === EventKinds.REPOST || evt.kind === EventKinds.GENERIC_REPOST) && evt.content.length > 0) {
        try {
          const embedded = attemptValidation(eventSchema)(JSON.parse(evt.content)) as Event
          if (!(await isEventIdValid(embedded)) || !(await isEventSignatureValid(embedded))) {
            return false
          }
          if (isProtectedEvent(embedded)) {
            return true
          }
          return await checkEmbedded(embedded, depth + 1)
        } catch (error) {
          logger.warn('event %s repost embedded event validation failed: %o', evt.id, error)
          return false
        }
      }
      return false
    }

    if (await checkEmbedded(event)) {
      return 'blocked: reposts must not embed protected events'
    }
  }

  protected async isEventValid(event: Event): Promise<string | undefined> {
    return getEventValidationError(event, this.settings().info.relay_url)
  }

  protected async isBlockedByRequestToVanish(event: Event): Promise<string | undefined> {
    return getRequestToVanishError(event, this.admissionContext())
  }

  /**
   * Why an event was not admitted, in the terms the wire needs.
   *
   * `limited` carries the backoff when the strategy can estimate one, and the
   * caller sends the period when it cannot. `unavailable` is a different thing:
   * the limiter backend failed, so the event is rejected fail-closed, but the
   * client must not be told to slow down — every client would back off at once
   * for a fault that is ours.
   */
  protected async isRateLimited(event: Event): Promise<RateLimitVerdict> {
    if (this.getRelayPublicKey() === event.pubkey) {
      return { status: 'allowed' }
    }

    const currentSettings = this.settings()
    const { whitelists } = currentSettings.limits?.event ?? {}
    // A subscriber's plan can replace the global limits, which carry on for everyone else.
    const rateLimits =
      (await this.getPlanRateLimits(event, currentSettings)) ?? currentSettings.limits?.event?.rateLimits
    if (!rateLimits || !rateLimits.length) {
      return { status: 'allowed' }
    }

    if (
      typeof whitelists?.pubkeys !== 'undefined' &&
      Array.isArray(whitelists?.pubkeys) &&
      whitelists.pubkeys.includes(event.pubkey)
    ) {
      return { status: 'allowed' }
    }

    if (
      typeof whitelists?.ipAddresses !== 'undefined' &&
      Array.isArray(whitelists?.ipAddresses) &&
      whitelists.ipAddresses.includes(this.webSocket.getClientAddress())
    ) {
      return { status: 'allowed' }
    }

    const rateLimiter = this.rateLimiter()

    const toString = (input: any | any[]): string => {
      return Array.isArray(input) ? `[${input.map(toString)}]` : input.toString()
    }

    const hit = ({ period, rate, kinds = undefined }: EventRateLimit) => {
      const key = Array.isArray(kinds)
        ? `${event.pubkey}:events:${period}:${toString(kinds)}`
        : `${event.pubkey}:events:${period}`

      return rateLimiter.hit(key, 1, { period, rate })
    }

    for (const { rate, period, kinds } of rateLimits) {
      // skip if event kind does not apply
      if (Array.isArray(kinds) && !kinds.some(isEventKindOrRangeMatch(event))) {
        continue
      }

      let result: IRateLimiterResult
      try {
        result = await hit({ period, rate, kinds })
      } catch (error) {
        // Fail closed when the rate limiter backend is unavailable, but say so:
        // announcing `rate-limited` here made every connected client back off
        // for a fault on this side.
        logger('rate limiter unavailable for %s (%d/%d): %o', event.pubkey, rate, period, error)
        return { status: 'unavailable' }
      }

      if (result.limited) {
        logger('rate limited %s: %d events / %d ms exceeded', event.pubkey, rate, period)

        return {
          status: 'limited',
          retryAfterMs: result.retryAfterMs ?? Math.max(1, Math.ceil(period)),
        }
      }
    }

    return { status: 'allowed' }
  }

  /** The rate limits of the plan the sender is subscribed to, if it has its own and the subscription still gives access. */
  private async getPlanRateLimits(event: Event, settings: Settings): Promise<EventRateLimit[] | undefined> {
    if (!areSubscriptionsEnabled(settings) || !this.userSubscriptionRepository) {
      return undefined
    }

    if (!getSubscriptionPlans(settings).some((plan) => plan.limits?.rateLimits !== undefined)) {
      return undefined
    }

    return findSubscriptionPlan(settings, await this.getActivePlanId(event))?.limits?.rateLimits
  }

  /** Cached like admission, so it is read from the database once per pubkey and not once per event. */
  private async getActivePlanId(event: Event): Promise<string | undefined> {
    const pubkey = event.pubkey
    const cacheKey = subscriptionPlanCacheKey(pubkey)

    try {
      const cached = await this.cache.getKey(cacheKey)
      if (cached === NO_SUBSCRIPTION_PLAN) {
        return undefined
      }
      if (typeof cached === 'string' && cached.startsWith(SUBSCRIPTION_PLAN_PREFIX)) {
        return cached.slice(SUBSCRIPTION_PLAN_PREFIX.length)
      }
    } catch (error) {
      logger('cache error for %s subscription plan: %o', pubkey, error)
    }

    let subscription
    try {
      subscription = await this.readSubscription(event)
    } catch (error) {
      // Without the subscription the global limits apply, and nothing is cached so the next event asks again.
      logger('unable to read the subscription of %s: %o', pubkey, error)
      return undefined
    }

    const now = new Date()
    const planId = subscription && hasSubscriptionAccess(subscription, now) ? subscription.planId : undefined
    this.cacheSubscriptionPlan(pubkey, planId, subscription ? getAccessEndsAt(subscription) : undefined, now)

    return planId
  }

  private cacheSubscriptionPlan(pubkey: string, planId: string | undefined, accessEndsAt: Date | undefined, now: Date) {
    // Only a plan that is being cached ends with access; "no plan" is rechecked after a minute whatever the end was.
    const ttl = planId ? this.cacheTtlUntil(300, accessEndsAt, now) : 60
    this.cacheSet(
      subscriptionPlanCacheKey(pubkey),
      planId ? `${SUBSCRIPTION_PLAN_PREFIX}${planId}` : NO_SUBSCRIPTION_PLAN,
      ttl,
    )
  }

  /**
   * The subscription of the sender, read once per message: the rate limits and the admission check both need it,
   * and on a cold cache they would otherwise each ask the database for the same row.
   */
  private readSubscription(event: Event): Promise<UserSubscription | undefined> {
    let read = this.subscriptionReads.get(event)
    if (!read) {
      read = (this.userSubscriptionRepository as IUserSubscriptionRepository).findByPubkey(event.pubkey)
      this.subscriptionReads.set(event, read)
    }

    return read
  }

  /** No longer than access lasts, so a plan's limits end when its period does rather than minutes later. */
  private cacheTtlUntil(ttl: number, accessEndsAt: Date | undefined, now: Date): number {
    if (!accessEndsAt) {
      return ttl
    }

    return Math.max(1, Math.min(ttl, Math.ceil((accessEndsAt.getTime() - now.getTime()) / 1000)))
  }

  protected async isUserAdmitted(event: Event): Promise<string | undefined> {
    return getUserAdmissionError(event, this.admissionContext())
  }

  private admissionContext(): EventAdmissionContext {
    return {
      settings: this.settings,
      relayPubkey: () => this.getRelayPublicKey(),
      userRepository: this.userRepository,
      nip05VerificationRepository: this.nip05VerificationRepository,
      cache: this.cache,
      wotGraphService: this.wotGraphService,
      userSubscriptionRepository: this.userSubscriptionRepository,
      readSubscription: (event) => this.readSubscription(event),
    }
  }

  private cacheSet(key: string, value: string, ttl: number): void {
    this.cache.setKey(key, value, ttl).catch((error) => logger('unable to cache %s: %o', key, error))
  }

  protected addExpirationMetadata(event: Event): Event | ExpiringEvent {
    const eventExpiration: number = getEventExpiration(event)
    if (!eventExpiration) {
      return event
    }

    const expiringEvent: ExpiringEvent = {
      ...event,
      [EventExpirationTimeMetadataKey]: eventExpiration,
    }

    return expiringEvent
  }

  protected async checkNip05Verification(event: Event): Promise<string | undefined> {
    return getNip05VerificationError(event, this.admissionContext())
  }

  /**
   * A kind-0 profile the relay already replaced with a newer one is still accepted by the replaceable-event
   * strategy (the write is a no-op and the client gets `duplicate:`), but it must not change the author's
   * NIP-05 state: replaying someone's older signed profile would otherwise delete or swap the verification
   * that belongs to their current profile. Only a profile that is the author's current one is processed.
   */
  protected async processNip05MetadataIfCurrent(event: Event): Promise<void> {
    const nip05Settings = this.settings().nip05
    if (event.kind === EventKinds.SET_METADATA && nip05Settings && nip05Settings.mode !== 'disabled') {
      try {
        if (await this.isSupersededProfile(event)) {
          logger('kind-0 %s from %s was replaced by a newer profile, NIP-05 left as is', event.id, event.pubkey)
          return
        }
      } catch (error) {
        // Not being able to tell is not a reason to skip a genuine profile update.
        logger('unable to check whether kind-0 %s is the current profile: %o', event.id, error)
      }
    }

    this.processNip05Metadata(event)
  }

  // Mirrors which of two kind-0 events the replaceable upsert keeps: the later created_at, and for equal
  // created_at the lower id. The stored profile is read the way the upsert sees it, so a profile that
  // subscriptions hide (a NIP-56 report, a soft delete) still holds the slot. A stored profile that is not
  // newer does not count as superseding.
  private async isSupersededProfile(event: Event): Promise<boolean> {
    const [stored] = await this.eventRepository.findStoredReplaceable(event.pubkey, EventKinds.SET_METADATA)
    if (!stored) {
      return false
    }

    const storedId = stored.event_id.toString('hex')
    return (
      stored.event_created_at > event.created_at ||
      (stored.event_created_at === event.created_at && storedId < event.id)
    )
  }

  protected processNip05Metadata(event: Event): void {
    const nip05Settings = this.settings().nip05
    if (!nip05Settings || nip05Settings.mode === 'disabled') {
      return
    }

    if (event.kind !== EventKinds.SET_METADATA) {
      return
    }

    const nip05Identifier = extractNip05FromEvent(event)
    if (!nip05Identifier) {
      this.nip05VerificationRepository.deleteByPubkey(event.pubkey).catch((error) => {
        logger('failed to remove NIP-05 verification for %s: %o', event.pubkey, error)
      })
      return
    }

    const parsed = parseNip05Identifier(nip05Identifier)
    if (!parsed) {
      return
    }

    if (!isDomainAllowed(parsed.domain, nip05Settings.domainWhitelist, nip05Settings.domainBlacklist)) {
      logger('NIP-05 domain %s not allowed for %s', parsed.domain, event.pubkey)
      return
    }

    const repo = this.nip05VerificationRepository
    Promise.all([repo.findByPubkey(event.pubkey), verifyNip05Identifier(nip05Identifier, event.pubkey)])
      .then(([existing, outcome]) => {
        const verification = buildMetadataVerification(event.pubkey, nip05Identifier, parsed.domain, existing, outcome)
        return repo.upsert(verification)
      })
      .catch((error) => {
        logger('NIP-05 verification failed for %s: %o', event.pubkey, error)
      })
  }
}

/**
 * Build the row to upsert after a kind-0 verification attempt.
 *
 * - `verified` resets failureCount and refreshes lastVerifiedAt.
 * - `mismatch` / `invalid` are definitive: flip to unverified, null out
 *   lastVerifiedAt (the author is no longer the domain's owner), and bump
 *   failureCount relative to any prior row.
 * - `error` is transient: keep the prior isVerified/lastVerifiedAt so
 *   previously-verified authors aren't blocked by a single network hiccup, but
 *   only when the identifier is the one that was verified. A changed identifier
 *   (or domain) has not been proven yet, so it starts unverified instead of
 *   inheriting the earlier identity's verification. failureCount and
 *   lastCheckedAt are bumped either way so the re-verification backoff can
 *   take effect.
 */
function buildMetadataVerification(
  pubkey: string,
  nip05: string,
  domain: string,
  existing: Nip05Verification | undefined,
  outcome: Nip05VerificationOutcome,
): Nip05Verification {
  const now = new Date()
  const priorFailureCount = existing?.failureCount ?? 0
  const createdAt = existing?.createdAt ?? now

  switch (outcome.status) {
    case 'verified':
      return {
        pubkey,
        nip05,
        domain,
        isVerified: true,
        lastVerifiedAt: now,
        lastCheckedAt: now,
        failureCount: 0,
        createdAt,
        updatedAt: now,
      }
    case 'mismatch':
    case 'invalid':
      return {
        pubkey,
        nip05,
        domain,
        isVerified: false,
        lastVerifiedAt: null,
        lastCheckedAt: now,
        failureCount: priorFailureCount + 1,
        createdAt,
        updatedAt: now,
      }
    case 'error':
    default: {
      const sameIdentity =
        existing !== undefined &&
        existing.nip05.toLowerCase() === nip05.toLowerCase() &&
        existing.domain.toLowerCase() === domain.toLowerCase()

      return {
        pubkey,
        nip05,
        domain,
        isVerified: sameIdentity ? existing.isVerified : false,
        lastVerifiedAt: sameIdentity ? existing.lastVerifiedAt : null,
        lastCheckedAt: now,
        failureCount: priorFailureCount + 1,
        createdAt,
        updatedAt: now,
      }
    }
  }
}
