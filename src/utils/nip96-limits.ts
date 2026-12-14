import { join } from 'path'

import { Settings } from '../@types/settings'
import { getConfigBaseDir } from './settings-paths'

export const DEFAULT_NIP96_MAX_FILE_SIZE_BYTES = 10 * 1024 * 1024

const CONTENT_TYPE_PATTERN = /^[a-z0-9][a-z0-9!#$&^_.+-]*\/([a-z0-9][a-z0-9!#$&^_.+-]*|\*)$/i

/** Whether `value` is a content type the `allowedContentTypes` setting can hold: `type/subtype` or `type/*`. */
export const isContentTypePattern = (value: unknown): value is string =>
  typeof value === 'string' && CONTENT_TYPE_PATTERN.test(value)

// The type and subtype are case-insensitive, and parameters such as `; charset=utf-8` are not part of the type.
const essence = (contentType: string): string => contentType.split(';')[0].trim().toLowerCase()

/** Whether the content type is on the list: by its exact name, or by its type through a `type/*` entry. */
export const isContentTypeAllowed = (contentType: string, allowed: readonly string[]): boolean => {
  const type = essence(contentType)
  if (!isContentTypePattern(type) || type.endsWith('/*')) {
    return false
  }

  return allowed.some((entry) => {
    const pattern = entry.toLowerCase()

    return pattern === type || (pattern.endsWith('/*') && type.startsWith(pattern.slice(0, -1)))
  })
}

/** Whether a pubkey that keeps `used` bytes may add `incoming` more. A quota of `0` is no quota. */
export const isWithinQuota = (used: number, incoming: number, quotaBytes: number): boolean =>
  quotaBytes === 0 || used + incoming <= quotaBytes

/** Where files are stored: the `nip96.storage.path` setting, or a `files` directory in the configuration directory. */
export const getNip96StoragePath = (settings: Settings): string =>
  settings.nip96?.storage?.path || join(getConfigBaseDir(), 'files')

export const getNip96MaxFileSizeBytes = (settings: Settings): number =>
  settings.nip96?.maxFileSizeBytes ?? DEFAULT_NIP96_MAX_FILE_SIZE_BYTES
