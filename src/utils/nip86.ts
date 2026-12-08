import { Settings } from '../@types/settings'

// NIP-86 is served when the admin API is on, NIP-98 is on for it, and at least one pubkey may use it.
export const isNip86Active = (settings: Settings): boolean =>
  settings.admin?.enabled === true &&
  settings.admin.nip98?.enabled === true &&
  (settings.admin.nip98.allowedPubkeys?.length ?? 0) > 0
