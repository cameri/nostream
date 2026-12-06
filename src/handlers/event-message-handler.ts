import {
  getCurrentDifficulty as getAdaptivePowDifficulty,
  recordEvent as recordAdaptivePowEvent,
} from '../utils/adaptive-pow'
import { applyWotPowPolicy } from '../utils/wot-pow-policy'
import { ContextMetadataKey, EventExpirationTimeMetadataKey, EventKinds } from '../constants/base'
import { attemptValidation } from '../utils/validation'
import { eventSchema } from '../schemas/event-schema'
import {
  DEFAULT_NIP05_VERIFY_EXPIRATION_MS,
  extractNip05FromEvent,
  isDomainAllowed,
  Nip05VerificationOutcome,
  parseNip05Identifier,
  verifyNip05Identifier,
} from '../utils/nip05'
import { Event, ExpiringEvent } from '../@types/event'
import { UserSubscription } from '../@types/user-subscription'
import { EventRateLimit, FeeSchedule, Settings } from '../@types/settings'
import {
  getEventExpiration,
  getEventProofOfWork,
  getPubkeyProofOfWork,
  getPublicKey,
  getRelayPrivateKey,
  isDirectMessageEvent,
  isEventIdValid,
  isEventKindOrRangeMatch,
  isEventSignatureValid,
  isExpiredEvent,
  isFileMessageEvent,
  isProtectedEvent,
  isRequestToVanishEvent,
  isSealEvent,
  isWelcomeRumorEvent,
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
  admissionCacheKey,
  CacheAdmissionState,
  NO_SUBSCRIPTION_PLAN,
  SUBSCRIPTION_PLAN_PREFIX,
  subscriptionPlanCacheKey,
} from '../constants/caching'
import { createEventCommandResult } from '../telemetry/event-metrics'
import { createLogger } from '../factories/logger-factory'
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
    if (this.getRelayPublicKey() === event.pubkey) {
      return
    }
    const now = Math.floor(Date.now() / 1000)

    const limits = this.settings().limits?.event ?? {}

    if (Array.isArray(limits.content)) {
      for (const limit of limits.content) {
        if (
          typeof limit.maxLength !== 'undefined' &&
          limit.maxLength > 0 &&
          event.content.length > limit.maxLength &&
          (!Array.isArray(limit.kinds) || limit.kinds.some(isEventKindOrRangeMatch(event)))
        ) {
          return `rejected: content is longer than ${limit.maxLength} bytes`
        }
      }
    } else if (
      typeof limits.content?.maxLength !== 'undefined' &&
      limits.content?.maxLength > 0 &&
      event.content.length > limits.content.maxLength &&
      (!Array.isArray(limits.content.kinds) || limits.content.kinds.some(isEventKindOrRangeMatch(event)))
    ) {
      return `rejected: content is longer than ${limits.content.maxLength} bytes`
    }

    if (
      typeof limits.createdAt?.maxPositiveDelta !== 'undefined' &&
      limits.createdAt.maxPositiveDelta > 0 &&
      event.created_at > now + limits.createdAt.maxPositiveDelta
    ) {
      return `rejected: created_at is more than ${limits.createdAt.maxPositiveDelta} seconds in the future`
    }

    if (
      typeof limits.createdAt?.maxNegativeDelta !== 'undefined' &&
      limits.createdAt.maxNegativeDelta > 0 &&
      event.created_at < now - limits.createdAt.maxNegativeDelta
    ) {
      return `rejected: created_at is more than ${limits.createdAt.maxNegativeDelta} seconds in the past`
    }

    // Adaptive PoW applies to the eventId check only: a pubkey requirement is a
    // one-time, offline identity cost, not a per-event load signal, so it can't
    // respond to relay load the way an event id's mined-per-submission pow can.
    // The static pubkey.minLeadingZeroBits knob is left untouched regardless of
    // pow.enabled -- per maintainer direction on PR #756.
    if (event.kind === EventKinds.PEERING_REQUEST) {
      // Peering requests carry their own NIP-13 requirement, checked by the
      // strategy after the owner signature and AUTH identity are known.
    } else if (limits.pow?.enabled) {
      const computedDifficulty = getAdaptivePowDifficulty(limits.pow)
      // Only consult the WoT graph when thresholds are actually configured --
      // a distance lookup is unnecessary work otherwise, and skipping it also
      // means wot.enabled=false relays never pay for it.
      const distance = limits.pow.wotThresholds?.length
        ? await this.wotGraphService.getDistance(event.pubkey)
        : undefined
      const requiredBits = applyWotPowPolicy(computedDifficulty, distance, limits.pow.wotThresholds)

      const pow = getEventProofOfWork(event.id)
      if (pow < requiredBits) {
        return `pow: difficulty ${pow}<${requiredBits}`
      }
    } else if (typeof limits.eventId?.minLeadingZeroBits !== 'undefined' && limits.eventId.minLeadingZeroBits > 0) {
      const pow = getEventProofOfWork(event.id)
      if (pow < limits.eventId.minLeadingZeroBits) {
        return `pow: difficulty ${pow}<${limits.eventId.minLeadingZeroBits}`
      }
    }

    if (
      event.kind !== EventKinds.PEERING_REQUEST &&
      typeof limits.pubkey?.minLeadingZeroBits !== 'undefined' &&
      limits.pubkey.minLeadingZeroBits > 0
    ) {
      const pow = getPubkeyProofOfWork(event.pubkey)
      if (pow < limits.pubkey.minLeadingZeroBits) {
        return `pow: pubkey difficulty ${pow}<${limits.pubkey.minLeadingZeroBits}`
      }
    }

    if (
      event.kind !== EventKinds.PEERING_REQUEST &&
      typeof limits.pubkey?.whitelist !== 'undefined' &&
      limits.pubkey.whitelist.length > 0 &&
      !limits.pubkey.whitelist.includes(event.pubkey)
    ) {
      return 'blocked: pubkey not allowed'
    }

    if (
      typeof limits.pubkey?.blacklist !== 'undefined' &&
      limits.pubkey.blacklist.length > 0 &&
      limits.pubkey.blacklist.includes(event.pubkey)
    ) {
      return 'blocked: pubkey not allowed'
    }

    if (
      event.kind !== EventKinds.PEERING_REQUEST &&
      typeof limits.kind?.whitelist !== 'undefined' &&
      limits.kind.whitelist.length > 0 &&
      !limits.kind.whitelist.some(isEventKindOrRangeMatch(event))
    ) {
      return `blocked: event kind ${event.kind} not allowed`
    }

    if (
      event.kind !== EventKinds.PEERING_REQUEST &&
      typeof limits.kind?.blacklist !== 'undefined' &&
      limits.kind.blacklist.length > 0 &&
      limits.kind.blacklist.some(isEventKindOrRangeMatch(event))
    ) {
      return `blocked: event kind ${event.kind} not allowed`
    }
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
    if (!(await isEventIdValid(event))) {
      return 'invalid: event id does not match'
    }
    if (!(await isEventSignatureValid(event))) {
      return 'invalid: event signature verification failed'
    }

    if (event.kind === EventKinds.REQUEST_TO_VANISH && !isRequestToVanishEvent(event, this.settings().info.relay_url)) {
      return 'invalid: request to vanish relay tag invalid'
    }

    // NIP-17: kind 13 (Seal) and kind 14 (Direct Message) are inner events that
    // must never be published directly to a relay. They are encrypted inside a
    // kind 1059 Gift Wrap (NIP-59) before being sent here.
    // Marmot MIP-02: kind 444 (Welcome rumor) is similarly an inner event that
    // must only be delivered inside a kind 1059 gift wrap.
    if (isSealEvent(event) || isDirectMessageEvent(event) || isFileMessageEvent(event) || isWelcomeRumorEvent(event)) {
      return `blocked: kind ${event.kind} events must not be published directly; wrap them in a kind 1059 gift wrap`
    }

    // NIP-42: auth events must use the AUTH message type
    if (event.kind === EventKinds.AUTH) {
      return 'invalid: auth events must be sent using the AUTH message type'
    }
  }

  protected async isBlockedByRequestToVanish(event: Event): Promise<string | undefined> {
    if (isRequestToVanishEvent(event)) {
      return
    }

    const relayPubkey = this.getRelayPublicKey()
    if (relayPubkey === event.pubkey) {
      return
    }

    const isVanished = await this.userRepository.isVanished(event.pubkey)
    if (isVanished) {
      return 'blocked: request to vanish active for pubkey'
    }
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
    const currentSettings = this.settings()
    const paymentsEnabled = currentSettings.payments?.enabled === true
    // NIP-43: membership mode gates writes on admission even without payments
    const nip43Enabled = currentSettings.nip43?.enabled === true
    if (!paymentsEnabled && !nip43Enabled) {
      return
    }

    if (this.getRelayPublicKey() === event.pubkey) {
      return
    }

    // NIP-43: join/leave requests must bypass admission — they ARE the admission
    // flow. Invite requests bypass it too, not because they are valid to publish
    // (they never are) but so InviteRequestEventStrategy can tell the client to
    // use a REQ instead. Without this the people most likely to get 28935 wrong —
    // non-members trying to obtain a code — are the only ones who never see that
    // message.
    if (
      event.kind === EventKinds.NIP43_JOIN_REQUEST ||
      event.kind === EventKinds.NIP43_LEAVE_REQUEST ||
      event.kind === EventKinds.NIP43_INVITE_REQUEST ||
      event.kind === EventKinds.PEERING_REQUEST
    ) {
      return
    }

    const isApplicableFee = (feeSchedule: FeeSchedule) =>
      feeSchedule.enabled &&
      !feeSchedule.whitelists?.pubkeys?.includes(event.pubkey) &&
      !feeSchedule.whitelists?.event_kinds?.some(isEventKindOrRangeMatch(event))

    const feeSchedules = paymentsEnabled
      ? currentSettings.payments?.feeSchedules?.admission?.filter(isApplicableFee)
      : undefined
    // With plans and no admission fee at all, a plan is what admits a user.
    const subscriptionsEnabled = areSubscriptionsEnabled(currentSettings)
    const onlyPlansAdmit =
      subscriptionsEnabled && !currentSettings.payments?.feeSchedules?.admission?.some((schedule) => schedule.enabled)
    const admissionFeeRequired = (Array.isArray(feeSchedules) && feeSchedules.length > 0) || onlyPlansAdmit
    if (!admissionFeeRequired && !nip43Enabled) {
      return
    }

    const notAdmittedReason = nip43Enabled
      ? 'restricted: pubkey not admitted; send a join request (kind 28934) with a valid invite code'
      : 'blocked: pubkey not admitted'

    const cacheKey = admissionCacheKey(event.pubkey)

    try {
      const cachedValue = await this.cache.getKey(cacheKey)
      if (cachedValue === CacheAdmissionState.ADMITTED) {
        logger('cache hit for %s admission: admitted', event.pubkey)
        return
      }
      if (cachedValue === CacheAdmissionState.BLOCKED_NOT_ADMITTED) {
        logger('cache hit for %s admission: blocked', event.pubkey)
        return notAdmittedReason
      }
      if (cachedValue === CacheAdmissionState.BLOCKED_INSUFFICIENT_BALANCE) {
        logger('cache hit for %s admission: insufficient balance', event.pubkey)
        return 'blocked: insufficient balance'
      }
    } catch (error) {
      logger('cache error for %s: %o', event.pubkey, error)
    }

    const user = await this.userRepository.findByPubkey(event.pubkey)
    if (!user || !user.isAdmitted) {
      this.cacheSet(cacheKey, CacheAdmissionState.BLOCKED_NOT_ADMITTED, 60)
      return notAdmittedReason
    }

    const minBalance = paymentsEnabled ? (currentSettings.limits?.event?.pubkey?.minBalance ?? 0n) : 0n
    if (minBalance > 0n && user.balance < minBalance) {
      this.cacheSet(cacheKey, CacheAdmissionState.BLOCKED_INSUFFICIENT_BALANCE, 60)
      return 'blocked: insufficient balance'
    }

    let admittedTtl = 300
    if (subscriptionsEnabled && this.userSubscriptionRepository) {
      const subscription = await this.readSubscription(event)
      const now = new Date()
      if (!hasSubscriptionAccess(subscription, now)) {
        this.cacheSet(cacheKey, CacheAdmissionState.BLOCKED_NOT_ADMITTED, 60)
        return 'blocked: subscription expired'
      }

      // Cache no longer than access lasts, so the block lands when the period ends rather than minutes later.
      const accessEndsAt = subscription ? getAccessEndsAt(subscription) : undefined
      admittedTtl = this.cacheTtlUntil(admittedTtl, accessEndsAt, now)
      // The plan was just read, so what the rate limits need is cached with it.
      this.cacheSubscriptionPlan(event.pubkey, subscription?.planId, accessEndsAt, now)
    }

    return this.cacheAdmitted(event.pubkey, cacheKey, admittedTtl, notAdmittedReason)
  }

  /**
   * Caches an admitted verdict, then reads the admission again.
   *
   * A leave request revokes the admission and then deletes the cached verdict. A verdict read before that and cached
   * after it would outlive the leave by its whole ttl, so once the entry is written the admission is read once more:
   * if it is gone, the entry is deleted and the sender is turned away. Whatever order the leave and this write fall in,
   * the leave's delete or this check removes the entry. When the second read fails the entry cannot be vouched for, so
   * it is deleted too and the sender is told to retry.
   */
  private async cacheAdmitted(
    pubkey: string,
    cacheKey: string,
    ttl: number,
    notAdmittedReason: string,
  ): Promise<string | undefined> {
    try {
      await this.cache.setKey(cacheKey, CacheAdmissionState.ADMITTED, ttl)
    } catch (error) {
      // Nothing was cached, so there is nothing that can outlive a leave.
      logger('unable to cache %s: %o', cacheKey, error)
      return
    }

    let admitted: boolean
    try {
      admitted = Boolean((await this.userRepository.findByPubkey(pubkey))?.isAdmitted)
    } catch (error) {
      logger('unable to read the admission of %s again: %o', pubkey, error)
      await this.removeAdmittedEntry(cacheKey)
      return 'error: unable to check admission, please retry'
    }

    if (admitted) {
      return
    }

    await this.removeAdmittedEntry(cacheKey)

    return notAdmittedReason
  }

  private async removeAdmittedEntry(cacheKey: string): Promise<void> {
    try {
      await this.cache.deleteKey(cacheKey)
    } catch (error) {
      logger('unable to remove the admitted entry %s: %o', cacheKey, error)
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
    const nip05Settings = this.settings().nip05
    if (!nip05Settings || nip05Settings.mode !== 'enabled') {
      return
    }

    if (this.getRelayPublicKey() === event.pubkey) {
      return
    }

    // NIP-43: join/leave requests bypass NIP-05 — a new user won't have a
    // verification record yet, and requiring one would block the join flow.
    if (
      event.kind === EventKinds.NIP43_JOIN_REQUEST ||
      event.kind === EventKinds.NIP43_LEAVE_REQUEST ||
      event.kind === EventKinds.PEERING_REQUEST
    ) {
      return
    }

    if (event.kind === EventKinds.SET_METADATA) {
      return
    }

    const verification = await this.nip05VerificationRepository.findByPubkey(event.pubkey)

    if (!verification) {
      return 'blocked: NIP-05 verification required'
    }

    if (!isDomainAllowed(verification.domain, nip05Settings.domainWhitelist, nip05Settings.domainBlacklist)) {
      return 'blocked: NIP-05 domain not allowed'
    }

    // `lastVerifiedAt` is the single source of truth for "currently allowed".
    // A transient network error during background re-verification leaves this
    // value intact, so a verified author keeps publishing until the configured
    // expiration elapses. Only a definitive mismatch (handled in the maintenance
    // worker / processNip05Metadata) nulls this field and blocks the author.
    //
    // Historical rows could theoretically have `isVerified=true` with a null
    // `lastVerifiedAt`; treat that as "needs re-verification" rather than
    // "verified forever".
    if (!verification.lastVerifiedAt) {
      return 'blocked: NIP-05 verification required'
    }

    const expirationMs = nip05Settings.verifyExpiration ?? DEFAULT_NIP05_VERIFY_EXPIRATION_MS
    const elapsed = Date.now() - verification.lastVerifiedAt.getTime()
    if (elapsed > expirationMs) {
      return 'blocked: NIP-05 verification expired'
    }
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
