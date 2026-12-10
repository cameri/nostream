import { AdminModerationLimits } from './admin-moderation'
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

export const EVENT_METHODS = ['banevent', 'allowevent', 'listbannedevents']

export const NIP86_SUPPORTED_METHODS = [
  'supportedmethods',
  ...EVENT_METHODS,
  ...Object.keys(PUBKEY_CHANGES),
  ...Object.keys(PUBKEY_LISTS),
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
