import { EventKinds, EventStoreBackend } from '../constants/base'
import { Pubkey, Secret } from './base'
import { MessageType } from './messages'
import { AdminNotificationsSettings } from './operator-notifications'
import { SubscriptionFilter } from './subscription'

export interface Info {
  relay_url: string
  name: string
  description: string
  pubkey: string
  banner?: string
  icon?: string
  self?: string
  contact: string
  terms_of_service?: string
}

export interface Network {
  maxPayloadSize?: number
  remoteIpHeader?: string
  trustedProxies?: string[]
}

export interface RateLimit {
  description?: string
  /**
   * Length of the window in milliseconds.
   *
   * Every shipped limit counts this way (`1000`, `60000`, `900000`, `3600000`),
   * and `rate` is how many hits one window allows. `period: 60`, written as if
   * it meant 60 seconds, is therefore read as a 60 ms window and makes the
   * limit a thousand times LOOSER: twelve hits per minute becomes twelve hits
   * per 60 ms. The relay honours it without complaint, and nothing can tell the
   * two apart from the number alone, which is why the unit is documented where
   * the value is set. The validator rejects anything that is not a whole count
   * of milliseconds, at least one.
   */
  period: number
  rate: number
}

export interface RateLimiterSettings {
  strategy: 'ewma' | 'sliding_window'
}

export interface EventIdLimits {
  minLeadingZeroBits?: number
}

export interface PubkeyLimits {
  minBalance: bigint
  minLeadingZeroBits: number
  whitelist?: Pubkey[]
  blacklist?: Pubkey[]
}

export type EventKindsRange = [EventKinds, EventKinds]

export interface EventRateLimit extends RateLimit {
  kinds?: (EventKinds | [EventKinds, EventKinds])[]
}

export interface KindLimits {
  whitelist?: (EventKinds | EventKindsRange)[]
  blacklist?: (EventKinds | EventKindsRange)[]
}

export interface CreatedAtLimits {
  /**
   * Maximum number of seconds allowed before the current unix timestamp
   */
  maxNegativeDelta?: number
  /**
   * Maximum number of seconds allowed after the current unix timestamp
   */
  maxPositiveDelta?: number
}

export interface ContentLimits {
  description?: string
  kinds?: (EventKinds | EventKindsRange)[]
  /**
   * Maximum number of characters allowed on events
   */
  maxLength?: number
}

export interface EventWhitelists {
  pubkeys?: Pubkey[]
  ipAddresses?: string[]
}

export interface EventRetentionKindLimits {
  whitelist?: (EventKinds | EventKindsRange)[]
}

export interface EventRetentionPubkeyLimits {
  whitelist?: Pubkey[]
}

export interface EventRetentionLimits {
  maxDays?: number
  kind?: EventRetentionKindLimits
  pubkey?: EventRetentionPubkeyLimits
}

export interface WotPowThreshold {
  /** Reporters at or under this WoT distance get this threshold's reduction. */
  maxDistance: number
  /**
   * Fraction of the computed adaptive difficulty required at this distance:
   * 0 bypasses eventId PoW entirely, 1 requires the full computed difficulty,
   * fractional values scale linearly in between.
   */
  difficultyFactor: number
}

export interface AdaptivePowSettings {
  /** Enables load-aware difficulty scaling on the eventId check, replacing eventId.minLeadingZeroBits while enabled. Does not affect the pubkey check -- pubkey.minLeadingZeroBits stays a static, non-adaptive knob. Defaults to false. */
  enabled: boolean
  /** Minimum required difficulty, used at or below approximately targetEventsPerSecond. */
  floorBits: number
  /** Maximum required difficulty, reached at approximately 2x targetEventsPerSecond and beyond. */
  ceilingBits: number
  /** Event-rate threshold, in real events/sec, above which difficulty starts climbing toward ceilingBits. */
  targetEventsPerSecond: number
  /** EWMA half-life in ms used to smooth the observed event rate. */
  periodMs: number
  /**
   * Optional WoT-distance-based reductions layered on top of the computed
   * adaptive difficulty. The eligible threshold with the smallest maxDistance
   * applies; a pubkey outside the trust graph (distance undefined) or beyond
   * every threshold's maxDistance gets the full computed difficulty. Requires
   * wot.enabled -- otherwise every distance lookup is undefined and this has
   * no effect.
   */
  wotThresholds?: WotPowThreshold[]
}

export interface EventLimits {
  eventId?: EventIdLimits
  pubkey?: PubkeyLimits
  kind?: KindLimits
  createdAt?: CreatedAtLimits
  content?: ContentLimits | ContentLimits[]
  rateLimits?: EventRateLimit[]
  whitelists?: EventWhitelists
  retention?: EventRetentionLimits
  pow?: AdaptivePowSettings
}

export interface ClientSubscriptionLimits {
  maxSubscriptions?: number
  maxFilters?: number
  maxFilterValues?: number
  maxLimit?: number
  minPrefixLength?: number
  maxSubscriptionIdLength?: number
}

export interface ClientLimits {
  subscription?: ClientSubscriptionLimits
}

/**
 * Limits applied to configured peering peers instead of client limits. Peer
 * feeds need larger caps than end-user clients, while still being bounded.
 */
export interface PeerLimits {
  subscription?: ClientSubscriptionLimits
  message?: MessageLimits
  request?: PeerRequestLimits
}

export interface MessageRateLimit extends RateLimit {
  type?: MessageType
}

export interface MessageLimits {
  rateLimits?: MessageRateLimit[]
  ipWhitelist?: string[]
}

/** Bounds on on-demand peer requests (REQ, COUNT, NEG-OPEN). */
export interface PeerRequestLimits {
  rateLimits?: RateLimit[]
}

export interface ConnectionLimits {
  rateLimits: RateLimit[]
  ipWhitelist?: string[]
  ipBlacklist?: string[]
}

export interface InvoiceLimits {
  rateLimits: RateLimit[]
  ipWhitelist?: string[]
}

export interface AdmissionCheckLimits {
  rateLimits: RateLimit[]
  ipWhitelist?: string[]
}

export interface InviteLimits {
  rateLimits?: RateLimit[]
}

export interface AdminLimits {
  rateLimits?: RateLimit[]
  loginRateLimits?: RateLimit[]
  ipWhitelist?: string[]
}

export interface Limits {
  rateLimiter?: RateLimiterSettings
  invoice?: InvoiceLimits
  invite?: InviteLimits
  admissionCheck?: AdmissionCheckLimits
  admin?: AdminLimits
  connection?: ConnectionLimits
  client?: ClientLimits
  peer?: PeerLimits
  event?: EventLimits
  message?: MessageLimits
}

export interface Worker {
  count: number
}

export interface EventStoreSettings {
  /** Read once at startup, so changing it needs a restart. Defaults to postgres. */
  backend: EventStoreBackend
}

export interface FeeScheduleWhitelists {
  pubkeys?: Pubkey[]
  event_kinds?: (EventKinds | [EventKinds, EventKinds])[]
}

export interface FeeSchedule {
  enabled: boolean
  description?: string
  amount: bigint
  whitelists?: FeeScheduleWhitelists
}

export interface FeeSchedules {
  admission: FeeSchedule[]
  publication: FeeSchedule[]
}

export interface SubscriptionPlanLimits {
  /** Replaces limits.event.rateLimits for subscribers on this plan. */
  rateLimits?: EventRateLimit[]
  /** Replaces limits.event.retention.maxDays for subscribers on this plan. */
  retentionMaxDays?: number
}

export interface SubscriptionPlan {
  /** Unique, and never `grandfathered`, which is reserved. */
  id: string
  description?: string
  /** Price of one period in msats. Unique across plans, since the amount paid selects the plan. */
  amount: bigint
  intervalSeconds: number
  /** How long access lasts after a period ends without a renewal. */
  graceSeconds: number
  limits?: SubscriptionPlanLimits
}

export interface Payments {
  enabled: boolean
  processor: keyof PaymentsProcessors
  feeSchedules: FeeSchedules
  /** Recurring membership plans. Empty keeps the one-time admission fee. */
  subscriptionPlans?: SubscriptionPlan[]
  /** Fallback when the processor reports no expiry. A reported one always wins. */
  invoiceExpirySeconds?: number
}

export interface LnurlPaymentsProcessor {
  invoiceURL: string
}

export interface ZebedeePaymentsProcessor {
  baseURL: string
  callbackBaseURL: string
  ipWhitelist: string[]
}

export interface NodelessPaymentsProcessor {
  baseURL: string
  storeId: string
}

export interface LNbitsPaymentsProcessor {
  baseURL: string
  callbackBaseURL: string
}

export interface OpenNodePaymentsProcessor {
  baseURL: string
  callbackBaseURL: string
}

export interface NwcPaymentsProcessor {
  invoiceExpirySeconds: number
  replyTimeoutMs: number
}

export interface PaymentsProcessors {
  lnurl?: LnurlPaymentsProcessor
  zebedee?: ZebedeePaymentsProcessor
  lnbits?: LNbitsPaymentsProcessor
  nodeless?: NodelessPaymentsProcessor
  opennode?: OpenNodePaymentsProcessor
  nwc?: NwcPaymentsProcessor
}

export interface Local {
  secret: Secret
}

export interface Remote {
  secret: Secret
}

/**
 * @deprecated The static mirroring worker was removed. Setting `mirroring.static` only logs a warning at start-up.
 */
export interface Mirroring {
  static?: unknown[]
}

export interface DvmWorker {
  /** Command to spawn for this worker (e.g. an interpreter or executable path). */
  command: string
  /** Arguments passed to the spawned command. */
  args?: string[]
  /** NIP-90 job request kinds (5000-5999) this worker accepts. */
  kinds?: number[]
  /** Max time in ms to wait for a job result before considering it timed out. */
  timeoutMs?: number
}

export interface Dvm {
  workers?: DvmWorker[]
}

export type Nip05Mode = 'enabled' | 'passive' | 'disabled'

export type Nip05Proxy = 'disabled' | 'pin'

export interface Nip45Settings {
  enabled?: boolean
}

export interface Nip77Settings {
  /**
   * NIP-77 negentropy sync. Defaults to false. Even when true it only answers
   * if `eventStore.backend` is postgres: other backends (e.g. strfry) bring
   * their own negentropy implementation.
   */
  enabled?: boolean
  /**
   * Most events one session may hold in memory; larger queries are rejected
   * with `NEG-ERR blocked:`. Defaults to 100000.
   */
  maxEventsPerSession?: number
  /** Concurrent negentropy sessions allowed on one connection. Defaults to 3. */
  maxSessionsPerConnection?: number
  /** A session with no `NEG-MSG` for this long is closed with `NEG-ERR closed:`. Defaults to 60000. */
  sessionIdleTimeoutMs?: number
}

export interface Nip96Settings {
  /**
   * File storage for NIP-96 clients. Defaults to false. This is the storage layer only: the HTTP endpoints that
   * use it are separate.
   */
  enabled?: boolean
  storage?: {
    /**
     * Directory the files are stored under. Empty or absent means a `files` directory inside the configuration
     * directory. A relative path is read from the process's working directory.
     */
    path?: string
  }
  /** Largest file accepted, in bytes. Defaults to 10485760 (10 MiB). */
  maxFileSizeBytes?: number
  /**
   * Content types accepted, as `type/subtype` or `type/*`. An empty list accepts none. Defaults to images, video and
   * audio.
   */
  allowedContentTypes?: string[]
  /** Most bytes of files one pubkey may keep. `0` means no quota. Defaults to 0. */
  quotaBytesPerPubkey?: number
}

export interface Nip50Settings {
  enabled?: boolean
  language?: string
  maxQueryLength?: number
}

export interface Nip66ProbeTimeouts {
  dnsMs: number
  tlsMs: number
  wsRttMs: number
  nip11Ms: number
}

export interface Nip66Settings {
  /**
   * Enable NIP-66 relay monitoring. When true, the primary process starts a
   * relay-monitor cluster worker that probes configured targets on an interval.
   * Defaults to false.
   */
  enabled: boolean
  /**
   * Interval in seconds between probe runs. Defaults to 3600.
   */
  probeIntervalSeconds: number
  /**
   * Per-check probe timeouts in milliseconds.
   */
  timeouts: Nip66ProbeTimeouts
  /**
   * Public relay WebSocket URLs to probe (for example wss://relay.example.com).
   * When empty, the monitor worker uses info.relay_url.
   */
  targets: string[]
  /**
   * DNS cache TTL in seconds for repeated probes of the same hostname.
   * Defaults to 300.
   */
  dnsCacheTtlSeconds: number
  /**
   * Optional NIP-52 geohash describing this monitor's network vantage for kind 10166 events.
   */
  geohash?: string
  historyRetentionRuns?: number
  historyRetentionHours?: number
}

export interface Nip05Settings {
  mode: Nip05Mode
  /**
   * Maximum age (in ms) of a successful verification before an author is blocked.
   * Defaults to 604800000 (7 days) when unset.
   */
  verifyExpiration?: number
  /**
   * Minimum interval (in ms) between background re-verifications per author.
   * Defaults to 86400000 (24 hours) when unset.
   */
  verifyUpdateFrequency?: number
  /**
   * Number of consecutive verification failures after which an author is no longer
   * re-checked. Defaults to 20 when unset.
   */
  maxConsecutiveFailures?: number
  domainWhitelist?: string[]
  domainBlacklist?: string[]
  /**
   * How verification requests reach the internet. `disabled` (the default) connects directly and ignores HTTPS_PROXY.
   * `pin` goes through the proxy in HTTPS_PROXY, but resolves the host here and asks the proxy for the address that
   * was checked.
   */
  proxy?: Nip05Proxy
}

export interface AdminNip98Settings {
  /** Accept NIP-98 Authorization headers on admin API routes. Defaults to false. */
  enabled: boolean
  /** Hex pubkeys allowed to authenticate via NIP-98. Fail-closed when empty. */
  allowedPubkeys?: Pubkey[]
  /** Max |now - created_at| in seconds. Defaults to 60. */
  maxSkewSeconds?: number
}

export interface AdminSettings {
  enabled: boolean
  passwordHash?: string
  sessionTtlSeconds?: number
  nip98?: AdminNip98Settings
  notifications?: AdminNotificationsSettings
}
export interface WoTSettings {
  enabled: boolean
  /**
   * The relay owner's pubkey (hex). The trust graph is rooted here.
   * Required when enabled is true.
   */
  seedPubkey: Pubkey
  /**
   * Minimum number of already-trusted accounts that must follow a pubkey
   * before it enters the trust graph at 2+ hops. Direct (1-hop) follows of
   * the seed are always trusted regardless of this value. Defaults to 1.
   */
  minimumFollowers: number
  /**
   * How many hops out from the seed pubkey the trust graph extends.
   * Direct follows are distance 1, follows-of-follows are distance 2, etc.
   * Defaults to 2.
   */
  maxDepth: number
  /**
   * Most distinct pubkeys one rebuild counts followers for. A rebuild that
   * reaches a limit stops, logs which one, and keeps the graph built so far.
   * Defaults to 500000.
   */
  maxPubkeys: number
  /** Most follow lists one rebuild reads. Defaults to 10000. */
  maxFollowListReads: number
  /** Most follows one rebuild counts, each listed account once per list. Defaults to 2000000. */
  maxEdges: number
  /**
   * Seconds a rebuild asked for by a contact-list update waits after the
   * previous rebuild ended. 0 rebuilds at once. Defaults to 60.
   */
  minRebuildIntervalSeconds: number
  /**
   * Reserved for a future periodic full consistency rebuild, on top of the
   * rebuilds already triggered as kind-3 events are ingested. Not
   * yet consumed by any code — no background worker reads this field.
   * Defaults to 24.
   */
  refreshIntervalHours: number
}

export interface Nip42RestrictedReads {
  enabled: boolean
  // Restricted kinds/ranges. Defaults to [4, 1059] when unset.
  kinds?: (EventKinds | EventKindsRange)[]
}

export interface Nip42Settings {
  /**
   * When true, clients must NIP-42 AUTH as the event author before publishing.
   * Advertised via NIP-11 `limitation.restricted_writes` (not `auth_required`,
   * which means AUTH before any connection action).
   */
  authRequired?: boolean
  /**
   * Seconds after which an authenticated pubkey must AUTH again on this socket.
   * Omit, 0, or negative = session lasts for the connection lifetime (NIP-42 default).
   */
  sessionExpirySeconds?: number
  restrictedReads?: Nip42RestrictedReads
}

export interface Nip43Settings {
  enabled: boolean
  inviteCodeExpirySeconds?: number
  defaultMaxUses?: number
  allowInviteRequests?: boolean
  inviteRequestWhitelist?: Pubkey[]
  /**
   * Publish a kind 13534 membership list (a replaceable event signed by the relay's own key) and refresh it
   * after each successful join or leave. It makes every member's pubkey public, so it defaults to false.
   */
  publishMembershipList?: boolean
}

export interface Nip56Settings {
  enabled: boolean
  /**
   * Pubkeys (hex) whose kind-1984 reports are treated as coming from a
   * trusted moderator: their reports get maximum weight and are flagged
   * actionable, regardless of WoT graph distance. Reports from any other
   * pubkey are scored purely by WoT distance from `wot.seedPubkey` and are
   * never actionable on their own -- only stored for manual review.
   */
  trustedModerators: Pubkey[]
  /**
   * When true, events matching an `actionable` report (a trusted-moderator
   * report against a valid target) are excluded from REQ/COUNT results.
   * A pubkey-targeted report hides every event from that pubkey; an
   * event-targeted report hides just that event. Requires `enabled` to have
   * any effect. Defaults to false so enabling reporting alone never changes
   * what existing subscribers see.
   */
  hideActionableReports: boolean
}

export interface PeeringScope {
  /**
   * Event kinds this feed covers, as kinds or `[min, max]` ranges.
   */
  kinds: (EventKinds | EventKindsRange)[]
  /**
   * Inclusive lower bound of the feed's time range as a unix timestamp in
   * seconds. Omit for no lower bound.
   */
  since?: number
  /**
   * Inclusive upper bound of the feed's time range as a unix timestamp in
   * seconds. Omit for a feed that stays current.
   */
  until?: number
  /**
   * Rolling window in seconds: the feed covers events from the last
   * `windowSeconds` seconds. Mutually exclusive with `since`/`until`.
   */
  windowSeconds?: number
}

export interface PeeringTerm {
  /** Amount charged for one peering period, denominated in `unit`. */
  amount: number
  /** Unit of `amount`, for example `msats`. */
  unit: string
  /** Length of the peering period in seconds. */
  period: number
}

export interface PeeringPeer {
  /**
   * The peer relay's own pubkey (hex or `npub1...`). Peers are identified by
   * this key, never by URL alone.
   */
  pubkey: Pubkey
  /**
   * WebSocket URL used when connecting to this peer. Inbound AUTH is matched
   * by `pubkey`; the URL is where this relay reaches it outbound.
   */
  relayUrl: string
  /** Whether this configured peer is active. Defaults to true. */
  enabled?: boolean
  /**
   * The operator key expected to sign this peer's owner attestation. When set,
   * a request signed by any other key is rejected, and a stored attestation for
   * a different owner no longer grants peer treatment.
   */
  ownerPubkey?: Pubkey
  /**
   * Buying side only: how much this relay may auto-pay to this peer per budget
   * period. Absent means invoices from this peer are held for an operator.
   */
  budget?: PeeringTerm
}

/** Buying-side automatic payment policy. */
export interface PeeringAutoPaySettings {
  /** Master switch. Per-peer budgets still decide which peers can be paid. */
  enabled: boolean
  /** Optional cap across every peer, per its own period. */
  globalBudget?: PeeringTerm
}

export type PeeringOwnerAttestationPolicy = 'required' | 'preferred' | 'waived'

export interface PeeringSettings {
  /**
   * Whether this relay offers peering feeds. Advertised as `peering.enabled`
   * in the NIP-11 document. Advertising terms does not accept peers.
   */
  enabled: boolean
  /**
   * Contact URI (for example `mailto:` or `https:`) for peering requests.
   * At least one of `contact` or `endpoint` is required when enabled.
   */
  contact?: string
  /**
   * WebSocket endpoint peers should connect to. At least one of `contact` or
   * `endpoint` is required when enabled.
   */
  endpoint?: string
  /**
   * NIP-13 proof-of-work bits required on peering requests. Absent or 0 means
   * none. Advertised as `peering.min_pow_difficulty`.
   */
  minRequestPowDifficulty?: number
  /**
   * Whether a peer must present a valid owner-signed request before it is
   * recognized. `required` withholds peer treatment until a valid request is
   * recorded; `preferred` records one when presented; `waived` ignores
   * attestation. Defaults to `waived` so configured peers keep working.
   */
  ownerAttestation?: PeeringOwnerAttestationPolicy
  /**
   * Skip the request proof-of-work requirement for peers already configured by
   * pubkey. Defaults to true: configured trust is the v1 path.
   */
  waiveRequestPowForConfiguredPeers?: boolean
  /**
   * Failed settlement attempts before an operator alert is enqueued for a
   * completed-but-unconfirmed peering invoice. Defaults to 5.
   */
  settlementFailureThreshold?: number
  /**
   * Feeds this relay offers. At least one scope is required when enabled.
   */
  scopes?: PeeringScope[]
  /**
   * Terms for peering in the NIP-11 fee-object shape (`amount`, `unit`,
   * `period`). An empty list means settlement-free peering.
   */
  terms?: PeeringTerm[]
  /**
   * Configured peering peers, trusted by pubkey. A connection that proves one
   * of these pubkeys with NIP-42 AUTH is recognized as a peer; any other
   * pubkey receives no peer recognition, even with a valid signature.
   */
  peers?: PeeringPeer[]
  /**
   * Buying side: pay invoices from configured peers automatically while they
   * stay inside the per-peer budget (and the optional global cap).
   */
  autoPay?: PeeringAutoPaySettings
}

export interface Settings {
  info: Info
  admin?: AdminSettings
  payments?: Payments
  paymentsProcessors?: PaymentsProcessors
  network: Network
  workers?: Worker
  eventStore?: EventStoreSettings
  limits?: Limits
  mirroring?: Mirroring
  dvm?: Dvm
  nip05?: Nip05Settings
  nip42?: Nip42Settings
  nip43?: Nip43Settings
  nip45?: Nip45Settings
  nip50?: Nip50Settings
  nip56?: Nip56Settings
  nip66?: Nip66Settings
  nip77?: Nip77Settings
  nip96?: Nip96Settings
  peering?: PeeringSettings
  wot?: WoTSettings
}
