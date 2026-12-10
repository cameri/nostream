import { AdminModerationLimits, normalizeModerationIpAddress } from './admin-moderation'
import { RelayInformationField } from './admin-relay-info'
import { isHexPubkey } from './nip43-invites'

// The methods of NIP-86 the relay serves, and the reading and list changes behind them.

type PubkeyListChange = (current: AdminModerationLimits['pubkey'], pubkey: string) => AdminModerationLimits['pubkey']

const without = (list: string[], pubkey: string): string[] => list.filter((entry) => entry.toLowerCase() !== pubkey)

const with_ = (list: string[], pubkey: string): string[] => [...without(list, pubkey), pubkey]

// A ban takes the pubkey off the allow list and an allow takes it off the ban list, as NIP-86 asks. Removing a pubkey
// from one list does not put it on the other.
export const PUBKEY_CHANGES: Record<string, PubkeyListChange> = {
  banpubkey: (current, pubkey) => ({
    blacklist: with_(current.blacklist, pubkey),
    whitelist: without(current.whitelist, pubkey),
  }),
  unbanpubkey: (current, pubkey) => ({ ...current, blacklist: without(current.blacklist, pubkey) }),
  allowpubkey: (current, pubkey) => ({
    blacklist: without(current.blacklist, pubkey),
    whitelist: with_(current.whitelist, pubkey),
  }),
  unallowpubkey: (current, pubkey) => ({ ...current, whitelist: without(current.whitelist, pubkey) }),
}

export const PUBKEY_LISTS: Record<string, keyof AdminModerationLimits['pubkey']> = {
  listbannedpubkeys: 'blacklist',
  listallowedpubkeys: 'whitelist',
}

type KindEntry = AdminModerationLimits['kind']['whitelist'][number]
type KindListChange = (current: AdminModerationLimits['kind'], kind: number) => AdminModerationLimits['kind']

// Only single kinds are added or taken off. A [min, max] range already in a list is left as it is, so an allowed kind
// that sits inside a disallowed range stays disallowed.
const withoutKind = (list: KindEntry[], kind: number): KindEntry[] => list.filter((entry) => entry !== kind)

const withKind = (list: KindEntry[], kind: number): KindEntry[] => [...withoutKind(list, kind), kind]

export const KIND_CHANGES: Record<string, KindListChange> = {
  allowkind: (current, kind) => ({
    blacklist: withoutKind(current.blacklist, kind),
    whitelist: withKind(current.whitelist, kind),
  }),
  disallowkind: (current, kind) => ({
    blacklist: withKind(current.blacklist, kind),
    whitelist: withoutKind(current.whitelist, kind),
  }),
}

export const KIND_LISTS: Record<string, keyof AdminModerationLimits['kind']> = {
  listallowedkinds: 'whitelist',
  listdisallowedkinds: 'blacklist',
}

export const RELAY_INFORMATION_FIELDS: Record<string, RelayInformationField> = {
  changerelayname: 'name',
  changerelaydescription: 'description',
  changerelayicon: 'icon',
}

export const EVENT_METHODS = ['banevent', 'allowevent', 'listbannedevents']

export const IP_METHODS = ['blockip', 'unblockip', 'listblockedips']

export const NIP86_SUPPORTED_METHODS = [
  'supportedmethods',
  ...EVENT_METHODS,
  ...IP_METHODS,
  ...Object.keys(PUBKEY_CHANGES),
  ...Object.keys(PUBKEY_LISTS),
  ...Object.keys(KIND_CHANGES),
  ...Object.keys(KIND_LISTS),
  ...Object.keys(RELAY_INFORMATION_FIELDS),
]

export class InvalidParams extends Error {}

export const readPubkey = (params: unknown[]): string => {
  const [pubkey, reason] = params

  if (params.length < 1 || params.length > 2 || typeof pubkey !== 'string' || !isHexPubkey(pubkey)) {
    throw new InvalidParams('params must be ["<32-byte-hex-public-key>", "<optional-reason>"]')
  }

  if (reason !== undefined && typeof reason !== 'string') {
    throw new InvalidParams('the reason must be a string')
  }

  return pubkey.toLowerCase()
}

const MAX_EVENT_KIND = 65535

export const readKind = (params: unknown[]): number => {
  const [kind] = params

  if (params.length !== 1 || typeof kind !== 'number' || !Number.isInteger(kind) || kind < 0 || kind > MAX_EVENT_KIND) {
    throw new InvalidParams(`params must be [<kind-number>], a whole number from 0 to ${MAX_EVENT_KIND}`)
  }

  return kind
}

const RELAY_INFORMATION_LIMITS: Record<RelayInformationField, number> = { name: 256, description: 4096, icon: 2048 }

export const readRelayInformation = (field: RelayInformationField, params: unknown[]): string => {
  const [value] = params

  if (params.length !== 1 || typeof value !== 'string') {
    throw new InvalidParams('params must be ["<new-value>"]')
  }

  const trimmed = value.trim()
  if (trimmed.length > RELAY_INFORMATION_LIMITS[field]) {
    throw new InvalidParams(`the ${field} can be at most ${RELAY_INFORMATION_LIMITS[field]} characters`)
  }

  if (field === 'name' && trimmed.length === 0) {
    throw new InvalidParams('the name cannot be empty')
  }

  // An empty icon takes the icon off. Anything else has to be a web address, since it is published as one.
  if (field === 'icon' && trimmed.length > 0) {
    let protocol: string | undefined
    try {
      protocol = new URL(trimmed).protocol
    } catch {
      protocol = undefined
    }

    if (protocol !== 'http:' && protocol !== 'https:') {
      throw new InvalidParams('the icon must be an http or https URL')
    }
  }

  return trimmed
}

const HEX_EVENT_ID = /^[0-9a-fA-F]{64}$/

export const readEventId = (params: unknown[]): { id: string; reason?: string } => {
  const [id, reason] = params

  if (params.length < 1 || params.length > 2 || typeof id !== 'string' || !HEX_EVENT_ID.test(id)) {
    throw new InvalidParams('params must be ["<32-byte-hex-event-id>", "<optional-reason>"]')
  }

  if (reason !== undefined && typeof reason !== 'string') {
    throw new InvalidParams('the reason must be a string')
  }

  return { id: id.toLowerCase(), reason: reason as string | undefined }
}

export const readIp = (params: unknown[]): string => {
  const [ip, reason] = params

  if (params.length < 1 || params.length > 2 || typeof ip !== 'string') {
    throw new InvalidParams('params must be ["<ip-address>", "<optional-reason>"]')
  }

  if (reason !== undefined && typeof reason !== 'string') {
    throw new InvalidParams('the reason must be a string')
  }

  try {
    return normalizeModerationIpAddress(ip)
  } catch {
    throw new InvalidParams('the address must be a valid IPv4 or IPv6 address')
  }
}
