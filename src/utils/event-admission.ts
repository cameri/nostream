import { ICacheAdapter } from '../@types/adapters'
import { Event } from '../@types/event'
import {
  IEventRepository,
  INip05VerificationRepository,
  IUserRepository,
  IUserSubscriptionRepository,
} from '../@types/repositories'
import { IWotGraphService } from '../@types/services'
import { FeeSchedule, Settings } from '../@types/settings'
import { UserSubscription } from '../@types/user-subscription'
import { EventKinds } from '../constants/base'
import {
  admissionCacheKey,
  CacheAdmissionState,
  NO_SUBSCRIPTION_PLAN,
  SUBSCRIPTION_PLAN_PREFIX,
  subscriptionPlanCacheKey,
} from '../constants/caching'
import { createLogger } from '../factories/logger-factory'
import { getCurrentDifficulty as getAdaptivePowDifficulty } from './adaptive-pow'
import {
  getEventProofOfWork,
  getPubkeyProofOfWork,
  isDirectMessageEvent,
  isEventIdValid,
  isEventKindOrRangeMatch,
  isEventSignatureValid,
  isFileMessageEvent,
  isRequestToVanishEvent,
  isSealEvent,
  isWelcomeRumorEvent,
} from './event'
import {
  DEFAULT_NIP05_VERIFY_EXPIRATION_MS,
  isDomainAllowed,
} from './nip05'
import {
  areSubscriptionsEnabled,
  getAccessEndsAt,
  hasSubscriptionAccess,
} from './subscription'
import { applyWotPowPolicy } from './wot-pow-policy'

const logger = createLogger('event-admission')

/**
 * The relay's admission policy, independent of the transport that delivered the
 * event. The live EVENT path and the peering live-feed path both use it, so a
 * configured peer cannot store or fan out what a local client would be refused
 * for.
 *
 * Deliberately excludes checks that only make sense for a client socket:
 * rate limiting, AUTH-derived author identity and protected events. Peering
 * connections authenticate as a relay, not as each event's author.
 */
export interface EventAdmissionContext {
  settings: () => Settings
  relayPubkey: () => string
  userRepository?: Pick<IUserRepository, 'findByPubkey' | 'isVanished'>
  nip05VerificationRepository?: Pick<INip05VerificationRepository, 'findByPubkey'>
  cache?: ICacheAdapter
  wotGraphService?: Pick<IWotGraphService, 'getDistance'>
  userSubscriptionRepository?: Pick<IUserSubscriptionRepository, 'findByPubkey'>
  eventRepository?: Pick<IEventRepository, 'isEventBanned'>
  /** Lets a caller memoize the subscription read it also needs for rate limits. */
  readSubscription?: (event: Event) => Promise<UserSubscription | undefined>
}

/** The same decision `EventMessageHandler.handleMessage` applies to a local EVENT. */
export const admitEvent = async (event: Event, context: EventAdmissionContext): Promise<string | undefined> => {
  const reason = await getEventValidationError(event, () => context.settings().info.relay_url)
  if (reason) {
    return reason
  }

  return (
    (await getBannedEventError(event, context)) ??
    (await getEventLimitError(event, context)) ??
    (await getRequestToVanishError(event, context)) ??
    (await getUserAdmissionError(event, context)) ??
    (await getNip05VerificationError(event, context))
  )
}

export const getEventValidationError = async (
  event: Event,
  relayUrl: () => string,
): Promise<string | undefined> => {
  if (!(await isEventIdValid(event))) {
    return 'invalid: event id does not match'
  }
  if (!(await isEventSignatureValid(event))) {
    return 'invalid: event signature verification failed'
  }

  // Read the relay URL at the check, not before the signature awaits: a settings
  // reload during them must not validate a vanish request against the old URL.
  if (event.kind === EventKinds.REQUEST_TO_VANISH && !isRequestToVanishEvent(event, relayUrl())) {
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

export const getEventLimitError = async (
  event: Event,
  context: EventAdmissionContext,
): Promise<string | undefined> => {
  if (context.relayPubkey() === event.pubkey) {
    return
  }
  const now = Math.floor(Date.now() / 1000)

  const limits = context.settings().limits?.event ?? {}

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
      ? await context.wotGraphService?.getDistance(event.pubkey)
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

export const getBannedEventError = async (
  event: Event,
  context: EventAdmissionContext,
): Promise<string | undefined> => {
  if (await context.eventRepository?.isEventBanned(event.id)) {
    return 'blocked: this event has been banned by the relay'
  }
}

export const getRequestToVanishError = async (
  event: Event,
  context: EventAdmissionContext,
): Promise<string | undefined> => {
  if (isRequestToVanishEvent(event)) {
    return
  }

  if (context.relayPubkey() === event.pubkey) {
    return
  }

  const isVanished = await context.userRepository?.isVanished(event.pubkey)
  if (isVanished) {
    return 'blocked: request to vanish active for pubkey'
  }
}

export const getUserAdmissionError = async (
  event: Event,
  context: EventAdmissionContext,
): Promise<string | undefined> => {
  const currentSettings = context.settings()
  const paymentsEnabled = currentSettings.payments?.enabled === true
  // NIP-43: membership mode gates writes on admission even without payments
  const nip43Enabled = currentSettings.nip43?.enabled === true
  if (!paymentsEnabled && !nip43Enabled) {
    return
  }

  if (context.relayPubkey() === event.pubkey) {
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

  const userRepository = context.userRepository
  if (!userRepository) {
    // Admission is configured but the peering worker cannot read users. Fail
    // closed rather than letting the feed bypass the policy.
    return 'blocked: pubkey not admitted'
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
    const cachedValue = await context.cache?.getKey(cacheKey)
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

  const user = await userRepository.findByPubkey(event.pubkey)
  if (!user || !user.isAdmitted) {
    cacheSet(context.cache, cacheKey, CacheAdmissionState.BLOCKED_NOT_ADMITTED, 60)
    return notAdmittedReason
  }

  const minBalance = paymentsEnabled ? (currentSettings.limits?.event?.pubkey?.minBalance ?? 0n) : 0n
  if (minBalance > 0n && user.balance < minBalance) {
    cacheSet(context.cache, cacheKey, CacheAdmissionState.BLOCKED_INSUFFICIENT_BALANCE, 60)
    return 'blocked: insufficient balance'
  }

  let admittedTtl = 300
  if (subscriptionsEnabled && context.userSubscriptionRepository) {
    const subscription = await readSubscription(event, context)
    const now = new Date()
    if (!hasSubscriptionAccess(subscription, now)) {
      cacheSet(context.cache, cacheKey, CacheAdmissionState.BLOCKED_NOT_ADMITTED, 60)
      return 'blocked: subscription expired'
    }

    // Cache no longer than access lasts, so the block lands when the period ends rather than minutes later.
    const accessEndsAt = subscription ? getAccessEndsAt(subscription) : undefined
    admittedTtl = cacheTtlUntil(admittedTtl, accessEndsAt, now)
    // The plan was just read, so what the rate limits need is cached with it.
    cacheSubscriptionPlan(context.cache, event.pubkey, subscription?.planId, accessEndsAt, now)
  }

  return cacheAdmitted(context, event.pubkey, cacheKey, admittedTtl, notAdmittedReason)
}

export const getNip05VerificationError = async (
  event: Event,
  context: EventAdmissionContext,
): Promise<string | undefined> => {
  const nip05Settings = context.settings().nip05
  if (!nip05Settings || nip05Settings.mode !== 'enabled') {
    return
  }

  if (context.relayPubkey() === event.pubkey) {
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

  const verification = await context.nip05VerificationRepository?.findByPubkey(event.pubkey)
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

/** No longer than access lasts, so a plan's limits end when its period does rather than minutes later. */
const cacheTtlUntil = (ttl: number, accessEndsAt: Date | undefined, now: Date): number => {
  if (!accessEndsAt) {
    return ttl
  }

  return Math.max(1, Math.min(ttl, Math.ceil((accessEndsAt.getTime() - now.getTime()) / 1000)))
}

const readSubscription = (event: Event, context: EventAdmissionContext): Promise<UserSubscription | undefined> => {
  if (context.readSubscription) {
    return context.readSubscription(event)
  }

  return context.userSubscriptionRepository?.findByPubkey(event.pubkey) ?? Promise.resolve(undefined)
}

/**
 * Caches an admitted verdict, then reads the admission again.
 *
 * A leave request revokes the admission and then deletes the cached verdict. A
 * verdict read before that and cached after it would outlive the leave by its
 * whole ttl, so once the entry is written the admission is read once more: if
 * it is gone, the entry is deleted and the sender is turned away. Whatever
 * order the leave and this write fall in, the leave's delete or this check
 * removes the entry. When the second read fails the entry cannot be vouched
 * for, so it is deleted too and the sender is told to retry.
 */
const cacheAdmitted = async (
  context: EventAdmissionContext,
  pubkey: string,
  cacheKey: string,
  ttl: number,
  notAdmittedReason: string,
): Promise<string | undefined> => {
  const cache = context.cache
  if (!cache) {
    return
  }

  try {
    await cache.setKey(cacheKey, CacheAdmissionState.ADMITTED, ttl)
  } catch (error) {
    // Nothing was cached, so there is nothing that can outlive a leave.
    logger('unable to cache %s: %o', cacheKey, error)
    return
  }

  let admitted: boolean
  try {
    admitted = Boolean((await context.userRepository?.findByPubkey(pubkey))?.isAdmitted)
  } catch (error) {
    logger('unable to read the admission of %s again: %o', pubkey, error)
    await removeAdmittedEntry(cache, cacheKey)
    return 'error: unable to check admission, please retry'
  }

  if (admitted) {
    return
  }

  await removeAdmittedEntry(cache, cacheKey)

  return notAdmittedReason
}

const removeAdmittedEntry = async (cache: ICacheAdapter, cacheKey: string): Promise<void> => {
  try {
    await cache.deleteKey(cacheKey)
  } catch (error) {
    logger('unable to remove the admitted entry %s: %o', cacheKey, error)
  }
}

const cacheSet = (cache: ICacheAdapter | undefined, key: string, value: string, ttl: number): void => {
  cache?.setKey(key, value, ttl).catch((error) => logger('unable to cache %s: %o', key, error))
}

const cacheSubscriptionPlan = (
  cache: ICacheAdapter | undefined,
  pubkey: string,
  planId: string | undefined,
  accessEndsAt: Date | undefined,
  now: Date,
): void => {
  // Only a plan that is being cached ends with access; "no plan" is rechecked after a minute whatever the end was.
  const ttl = planId ? cacheTtlUntil(300, accessEndsAt, now) : 60
  cacheSet(cache, subscriptionPlanCacheKey(pubkey), planId ? `${SUBSCRIPTION_PLAN_PREFIX}${planId}` : NO_SUBSCRIPTION_PLAN, ttl)
}
