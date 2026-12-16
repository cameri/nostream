import { Settings } from '../@types/settings'
import { normalizeModerationIpAddress } from './admin-moderation'

const IPV4_MAPPED_PREFIX = '::ffff:'

// A socket can report an IPv4 client as `::ffff:1.2.3.4`. It is the same client as `1.2.3.4`, so both are looked up.
const candidates = (address: string): string[] => {
  let normalized: string
  try {
    normalized = normalizeModerationIpAddress(address)
  } catch {
    return []
  }

  if (normalized.toLowerCase().startsWith(IPV4_MAPPED_PREFIX)) {
    try {
      return [normalized, normalizeModerationIpAddress(normalized.slice(IPV4_MAPPED_PREFIX.length))]
    } catch {
      return [normalized]
    }
  }

  return [normalized]
}

/** Whether two addresses are the same client, whatever their spelling (IPv6 forms, IPv4-mapped IPv6). */
export const isSameAddress = (left: string, right: string): boolean => {
  if (left === right) {
    return true
  }

  const known = new Set(candidates(left))

  return candidates(right).some((address) => known.has(address))
}

/**
 * Whether `limits.connection.ipBlacklist` refuses this address. An address on `limits.connection.ipWhitelist` is never
 * refused, and one that is not a valid IP address is left to the other checks.
 */
export const isIpBlocked = (remoteAddress: string, settings: Settings): boolean => {
  const { ipBlacklist = [], ipWhitelist = [] } = settings.limits?.connection ?? {}

  if (!ipBlacklist.length || ipWhitelist.some((address) => isSameAddress(address, remoteAddress))) {
    return false
  }

  const blocked = new Set(ipBlacklist.flatMap(candidates))

  return candidates(remoteAddress).some((address) => blocked.has(address))
}
