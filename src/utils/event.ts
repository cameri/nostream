import * as secp256k1 from '@noble/secp256k1'
import cluster from 'cluster'
import { applySpec, pipe, prop } from 'ramda'
import { EventId, Pubkey, Tag } from '../@types/base'
import { CanonicalEvent, DBEvent, Event, UnidentifiedEvent, UnsignedEvent } from '../@types/event'
import { EventKindsRange } from '../@types/settings'
import { SubscriptionFilter } from '../@types/subscription'
import { WebSocketServerAdapterEvent } from '../constants/adapter'
import { ALL_RELAYS, EventKinds, EventTags } from '../constants/base'
import { isGenericTagName, isGenericTagQuery, isGeohashPrefixCriterion, stripGeohashPrefixWildcard } from './filter'
import { getLeadingZeroBits } from './proof-of-work'
import { deriveFromSecret } from './secret'
import { fromBuffer } from './transform'

export const serializeEvent = (event: UnidentifiedEvent): CanonicalEvent => [
  0,
  event.pubkey,
  event.created_at,
  event.kind,
  event.tags,
  event.content,
]

export const toNostrEvent: (event: DBEvent) => Event = applySpec({
  id: pipe(prop('event_id') as () => Buffer, fromBuffer),
  kind: prop('event_kind') as () => number,
  pubkey: pipe(prop('event_pubkey') as () => Buffer, fromBuffer),
  created_at: prop('event_created_at') as () => number,
  content: prop('event_content') as () => string,
  tags: prop('event_tags') as () => Tag[],
  sig: pipe(prop('event_signature') as () => Buffer, fromBuffer),
})

export const isEventKindOrRangeMatch =
  ({ kind }: Event) =>
  (item: EventKinds | EventKindsRange) =>
    typeof item === 'number' ? item === kind : kind >= item[0] && kind <= item[1]

interface TagCriteria {
  values: Set<string>
  prefixes: string[]
}

interface TagValues {
  values: Set<string>
  sorted?: string[]
}

export const lowerBound = (sorted: string[], target: string): number => {
  let low = 0
  let high = sorted.length
  while (low < high) {
    const middle = (low + high) >>> 1
    if (sorted[middle] < target) {
      low = middle + 1
    } else {
      high = middle
    }
  }
  return low
}

/**
 * Each single-letter tag's first value, grouped by name: what NIP-01 tag filters match against.
 * Built once and never refreshed: share it only while the tags cannot change, e.g. one broadcast.
 */
export class EventTagIndex {
  private index: Map<string, TagValues> | undefined

  public constructor(private readonly tags: Tag[]) {}

  public intersects(name: string, criteria: TagCriteria): boolean {
    const tagValues = this.getIndex().get(name)
    if (!tagValues) {
      return false
    }

    const [smaller, larger] =
      criteria.values.size <= tagValues.values.size
        ? [criteria.values, tagValues.values]
        : [tagValues.values, criteria.values]
    for (const value of smaller) {
      if (larger.has(value)) {
        return true
      }
    }

    if (!criteria.prefixes.length) {
      return false
    }

    // Values starting with a prefix sort together, from the first value not below it.
    if (!tagValues.sorted) {
      tagValues.sorted = [...tagValues.values].sort()
    }
    const sorted = tagValues.sorted
    return criteria.prefixes.some((prefix) => {
      const candidate = sorted[lowerBound(sorted, prefix)]
      return candidate !== undefined && candidate.startsWith(prefix)
    })
  }

  private getIndex(): Map<string, TagValues> {
    if (!this.index) {
      this.index = new Map()
      for (const tag of Array.isArray(this.tags) ? this.tags : []) {
        if (!Array.isArray(tag)) {
          continue
        }
        const [name, value] = tag
        if (typeof name !== 'string' || typeof value !== 'string' || !isGenericTagName(name)) {
          continue
        }
        const tagValues = this.index.get(name)
        if (tagValues) {
          tagValues.values.add(value)
        } else {
          this.index.set(name, { values: new Set([value]) })
        }
      }
    }
    return this.index
  }
}

const compileTagCriteria = (filter: SubscriptionFilter): Map<string, TagCriteria> => {
  const tagCriteria = new Map<string, TagCriteria>()
  for (const [key, criteria] of Object.entries(filter)) {
    if (!isGenericTagQuery(key) || !Array.isArray(criteria)) {
      continue
    }

    const compiled: TagCriteria = { values: new Set(), prefixes: [] }
    for (const criterion of criteria as string[]) {
      if (isGeohashPrefixCriterion(key, criterion)) {
        compiled.prefixes.push(stripGeohashPrefixWildcard(criterion))
      } else {
        compiled.values.add(criterion)
      }
    }
    tagCriteria.set(key[1], compiled)
  }
  return tagCriteria
}

const compileFilter = (filter: SubscriptionFilter) => {
  const tagCriteria = compileTagCriteria(filter)

  return (event: Event, tagIndex: EventTagIndex): boolean => {
    const startsWith = (input: string) => (prefix: string) => input.startsWith(prefix)

    // NIP-01: Basic protocol flow description

    if (Array.isArray(filter.ids) && !filter.ids.some(startsWith(event.id))) {
      return false
    }

    if (Array.isArray(filter.kinds) && !filter.kinds.includes(event.kind)) {
      return false
    }

    if (typeof filter.since === 'number' && event.created_at < filter.since) {
      return false
    }

    if (typeof filter.until === 'number' && event.created_at > filter.until) {
      return false
    }

    if (Array.isArray(filter.authors)) {
      if (!filter.authors.some(startsWith(event.pubkey))) {
        return false
      }
    }

    // NIP-27: Multicast
    // const targetMulticastGroups: string[] = event.tags.reduce(
    //   (acc, tag) => (tag[0] === EventTags.Multicast)
    //     ? [...acc, tag[1]]
    //     : acc,
    //   [] as string[]
    // )

    // if (targetMulticastGroups.length && !Array.isArray(filter['#m'])) {
    //   return false
    // }

    // NIP-01: Support #e and #p tags
    // NIP-12: Support generic tag queries

    for (const [name, criteria] of tagCriteria) {
      if (!tagIndex.intersects(name, criteria)) {
        return false
      }
    }

    // NIP-50
    if (typeof filter.search === 'string' && filter.search.length > 0) {
      const contentLower = event.content.toLowerCase()
      const terms = filter.search.toLowerCase().split(/\s+/).filter(Boolean)
      if (terms.length === 0 || !terms.every((term) => contentLower.includes(term))) {
        return false
      }
    }

    return true
  }
}

export const isEventMatchingFilter = (filter: SubscriptionFilter) => {
  const matches = compileFilter(filter)
  return (event: Event): boolean => matches(event, new EventTagIndex(event.tags))
}

export const createSubscriptionMatcher = (filters: SubscriptionFilter[]) => {
  const matchers = filters.map(compileFilter)
  return (event: Event, tagIndex = new EventTagIndex(event.tags)): boolean =>
    matchers.some((matches) => matches(event, tagIndex))
}

export const getEventHash = async (event: Event | UnidentifiedEvent | UnsignedEvent): Promise<string> => {
  const id = await secp256k1.utils.sha256(Buffer.from(JSON.stringify(serializeEvent(event))))

  return Buffer.from(id).toString('hex')
}

export const isEventIdValid = async (event: Event): Promise<boolean> => {
  return event.id === (await getEventHash(event))
}

export const isEventSignatureValid = async (event: Event): Promise<boolean> => {
  return secp256k1.schnorr.verify(event.sig, event.id, event.pubkey)
}

export const identifyEvent = async (event: UnidentifiedEvent): Promise<UnsignedEvent> => {
  const id = await getEventHash(event)

  return { ...event, id }
}

let privateKeyCache: string | undefined
export function getRelayPrivateKey(secret?: string): string {
  if (privateKeyCache) {
    return privateKeyCache
  }

  if (process.env.RELAY_PRIVATE_KEY) {
    privateKeyCache = process.env.RELAY_PRIVATE_KEY

    return privateKeyCache
  }

  privateKeyCache = deriveFromSecret(secret).toString('hex')

  return privateKeyCache
}

const publicKeyCache: Record<string, string> = {}
export const getPublicKey = (privkey: string) => {
  if (privkey in publicKeyCache) {
    return publicKeyCache[privkey]
  }

  publicKeyCache[privkey] = secp256k1.utils.bytesToHex(secp256k1.getPublicKey(privkey, true).subarray(1))

  return publicKeyCache[privkey]
}

export const signEvent =
  (privkey: string | Buffer | undefined) =>
  async (event: UnsignedEvent): Promise<Event> => {
    const sig = await secp256k1.schnorr.sign(event.id, privkey as any)
    return { ...event, sig: Buffer.from(sig).toString('hex') }
  }

export const broadcastEvent = async (event: Event): Promise<Event> => {
  return new Promise((resolve, reject) => {
    if (!cluster.isWorker || typeof process.send === 'undefined') {
      return resolve(event)
    }

    process.send(
      {
        eventName: WebSocketServerAdapterEvent.Broadcast,
        event,
      },
      undefined,
      undefined,
      (error: Error | null) => {
        if (error) {
          return reject(error)
        }
        resolve(event)
      },
    )
  })
}

export const isContactListEvent = (event: Event): boolean => {
  return event.kind === EventKinds.CONTACT_LIST
}

export const isReplaceableEvent = (event: Event): boolean => {
  return (
    event.kind === EventKinds.SET_METADATA ||
    event.kind === EventKinds.CONTACT_LIST ||
    event.kind === EventKinds.CHANNEL_METADATA ||
    (event.kind >= EventKinds.REPLACEABLE_FIRST && event.kind <= EventKinds.REPLACEABLE_LAST)
  )
}

export const isEphemeralEvent = (event: Event): boolean => {
  return event.kind >= EventKinds.EPHEMERAL_FIRST && event.kind <= EventKinds.EPHEMERAL_LAST
}

export const isDvmJobRequestEvent = (event: Event): boolean => {
  return event.kind >= EventKinds.DVM_JOB_REQUEST_FIRST && event.kind <= EventKinds.DVM_JOB_REQUEST_LAST
}

export const isParameterizedReplaceableEvent = (event: Event): boolean => {
  return (
    event.kind >= EventKinds.PARAMETERIZED_REPLACEABLE_FIRST && event.kind <= EventKinds.PARAMETERIZED_REPLACEABLE_LAST
  )
}

export const isDeleteEvent = (event: Event): boolean => {
  return event.kind === EventKinds.DELETE
}

export const isRequestToVanishEvent = (event: Event, relayUrl?: string): boolean => {
  if (event.kind !== EventKinds.REQUEST_TO_VANISH) {
    return false
  }

  if (typeof relayUrl === 'undefined') {
    return true
  }

  const relayTags = event.tags.filter((tag) => tag.length >= 2 && tag[0] === EventTags.Relay).map((tag) => tag[1])

  // NIP-62: a request may name several relays. It applies here when any target
  // is this relay or ALL_RELAYS; it does not need every target to match.
  return relayTags.some((relay) => relay === relayUrl || relay === ALL_RELAYS)
}

export const isExpiredEvent = (event: Event): boolean => {
  if (!event.tags.length) {
    return false
  }

  const expirationTime = getEventExpiration(event)

  if (!expirationTime) {
    return false
  }

  const now = Math.floor(new Date().getTime() / 1000)

  return expirationTime <= now
}

// Postgres int4 max (2038-01-19T03:14:07Z). events.expires_at is a signed 32-bit
// integer column — Knex's .unsigned() is a no-op on Postgres — so anything beyond
// this would fail the INSERT and get silently dropped instead of stored.
const MAX_EXPIRATION_TIME = 2147483647

export const getEventExpiration = (event: Event): number | undefined => {
  const [, rawExpirationTime] = event.tags.find((tag) => tag.length >= 2 && tag[0] === EventTags.Expiration) ?? []
  if (!rawExpirationTime) {
    return
  }

  const expirationTime = Number(rawExpirationTime)

  if (Number.isSafeInteger(expirationTime) && expirationTime > 0 && expirationTime <= MAX_EXPIRATION_TIME) {
    return expirationTime
  }
}

export const getEventProofOfWork = (eventId: EventId): number => {
  return getLeadingZeroBits(Buffer.from(eventId, 'hex'))
}

export const getPubkeyProofOfWork = (pubkey: Pubkey): number => {
  return getLeadingZeroBits(Buffer.from(pubkey, 'hex'))
}

// NIP-17: Private Direct Messages helpers

export const isGiftWrapEvent = (event: Event): boolean => {
  return event.kind === EventKinds.GIFT_WRAP
}

export const isSealEvent = (event: Event): boolean => {
  return event.kind === EventKinds.SEAL
}

export const isDirectMessageEvent = (event: Event): boolean => {
  return event.kind === EventKinds.DIRECT_MESSAGE
}

export const isFileMessageEvent = (event: Event): boolean => {
  return event.kind === EventKinds.FILE_MESSAGE
}

// NIP-03: OpenTimestamps attestation
export const isOpenTimestampsEvent = (event: Event): boolean => {
  return event.kind === EventKinds.OPEN_TIMESTAMPS
}

// Marmot Protocol helpers

export const isWelcomeRumorEvent = (event: Event): boolean => {
  return event.kind === EventKinds.MARMOT_WELCOME_RUMOR
}

export const isMarmotGroupEvent = (event: Event): boolean => {
  return event.kind === EventKinds.MARMOT_GROUP_EVENT
}

// NIP-70: Protected Events

export const isProtectedEvent = (event: Event): boolean => {
  return event.tags.some((tag) => tag[0] === EventTags.Protected)
}
