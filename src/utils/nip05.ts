import { Agent } from 'node:https'
import { isIP } from 'node:net'
import axios, { AxiosError } from 'axios'
import { z } from 'zod'

import { createLogger } from '../factories/logger-factory'
import { Event } from '../@types/event'
import { EventKinds } from '../constants/base'
import { pubkeySchema } from '../schemas/base-schema'
import { PinnedProxyAgent } from './pinned-proxy-agent'
import { createSafeLookup, isBlockedAddress } from './safe-lookup'
import { SettingsStatic } from './settings'

const logger = createLogger('nip05')

const VERIFICATION_TIMEOUT_MS = 10000
// NIP-05 responses are trivially small; cap hard to protect relay memory/bandwidth.
const MAX_RESPONSE_BYTES = 64 * 1024
// Allow at most a single redirect. Zero would break some operators that front
// their well-known under a redirect; unlimited would enable SSRF pivoting.
const MAX_REDIRECTS = 1
const DOMAIN_REGEX = /^[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]*[a-zA-Z0-9])?)*\.[a-zA-Z]{2,}$/
const nip05Lookup = createSafeLookup('NIP-05')
// Own agent: with NODE_USE_ENV_PROXY the global agent goes through a proxy,
// which resolves the host itself and skips nip05Lookup. Keep-alive is on
// explicitly: a plain `new Agent()` has it off (only `https.globalAgent`
// defaults to on), so sequential verifications against one origin would
// redo DNS, TCP and TLS; the guarded lookup still runs for every new socket.
const nip05HttpsAgent = new Agent({ keepAlive: true, keepAliveMsecs: 30_000 })

// `nip05.proxy: pin` sends the verification requests through the proxy in HTTPS_PROXY, but resolves the host here and
// asks the proxy for the address that was checked, so the proxy never decides where the request goes. One agent per
// proxy URL, so connections to the same origin are still reused.
const pinnedProxyAgents = new Map<string, Agent>()

const getPinnedProxyAgent = (proxyUrl: string): Agent => {
  let agent = pinnedProxyAgents.get(proxyUrl)
  if (!agent) {
    agent = new PinnedProxyAgent(proxyUrl, 'NIP-05', { keepAlive: true, keepAliveMsecs: 30_000 })
    pinnedProxyAgents.set(proxyUrl, agent)
  }
  return agent
}

const getVerificationAgent = (): Agent => {
  let proxyMode: string | undefined
  try {
    proxyMode = SettingsStatic.createSettings().nip05?.proxy
  } catch (error) {
    logger('could not read nip05.proxy, using a direct connection: %o', error)
  }

  const proxyUrl = process.env.HTTPS_PROXY || process.env.https_proxy
  return proxyMode === 'pin' && proxyUrl ? getPinnedProxyAgent(proxyUrl) : nip05HttpsAgent
}

// Public defaults used by callers when settings omit these fields. Exported so the
// runtime defaults stay in one place and are easy to unit test.
export const DEFAULT_NIP05_VERIFY_EXPIRATION_MS = 604800000
export const DEFAULT_NIP05_VERIFY_UPDATE_FREQUENCY_MS = 86400000
export const DEFAULT_NIP05_MAX_CONSECUTIVE_FAILURES = 20

/**
 * Result of a NIP-05 verification attempt.
 *
 * `verified` / `mismatch` / `invalid` are *definitive* outcomes: the remote host
 * responded with a well-formed document and we could decide the pubkey question.
 * Callers should update `isVerified` / `lastVerifiedAt` based on these.
 *
 * `error` is *transient* (network failure, timeout, malformed JSON, oversized
 * response, redirect to a disallowed target, etc.). Callers should keep any
 * prior successful verification intact and only bump `failureCount` / `lastCheckedAt`.
 */
export type Nip05VerificationOutcome =
  | { status: 'verified' }
  | { status: 'mismatch' }
  | { status: 'invalid'; reason: string }
  | { status: 'error'; reason: string }

interface Nip05ParsedIdentifier {
  localPart: string
  domain: string
}

// https://github.com/nostr-protocol/nips/blob/master/05.md
// `names` is a map of local-part -> 64-char lowercase hex pubkey.
// `relays` is optional and unused server-side; passthrough() keeps unknown keys.
const nip05ResponseSchema = z
  .object({
    names: z.record(z.string(), pubkeySchema),
  })
  .passthrough()

export function parseNip05Identifier(nip05: string): Nip05ParsedIdentifier | undefined {
  if (!nip05 || typeof nip05 !== 'string') {
    return undefined
  }

  const atIndex = nip05.lastIndexOf('@')
  if (atIndex <= 0 || atIndex === nip05.length - 1) {
    return undefined
  }

  const localPart = nip05.substring(0, atIndex)
  const domain = nip05.substring(atIndex + 1)

  if (!localPart || !domain || !DOMAIN_REGEX.test(domain)) {
    return undefined
  }

  return {
    localPart: localPart.toLowerCase(),
    domain: domain.toLowerCase(),
  }
}

export function extractNip05FromEvent(event: Event): string | undefined {
  if (event.kind !== EventKinds.SET_METADATA) {
    return undefined
  }

  try {
    const metadata = JSON.parse(event.content)
    if (metadata && typeof metadata.nip05 === 'string' && metadata.nip05.length > 0) {
      return metadata.nip05
    }
  } catch {
    logger('failed to parse metadata content for event %s', event.id)
  }

  return undefined
}

/**
 * Reject redirect targets that would turn this endpoint into an SSRF primitive:
 * non-https schemes, non-public IPv4 literals, and IPv6 literals. Domain-based
 * checks (e.g. `localhost`) are included for belt-and-suspenders; hostnames are
 * checked again by nip05Lookup when they resolve.
 */
function isRedirectTargetSafe(targetUrl: string): boolean {
  let parsed: URL
  try {
    parsed = new URL(targetUrl)
  } catch {
    return false
  }

  if (parsed.protocol !== 'https:') {
    return false
  }

  const host = parsed.hostname.toLowerCase()
  if (host === 'localhost' || host === '0.0.0.0' || host.endsWith('.localhost')) {
    return false
  }

  // Node skips `lookup` for an IP literal, so check it here.
  if (isIP(host) === 4 && isBlockedAddress(host)) {
    return false
  }

  // IPv6 literal: reject any bracketed v6 address; NIP-05 hosts are domain names.
  if (host.startsWith('[') && host.endsWith(']')) {
    return false
  }

  return true
}

// Keep only scheme and host: the rest of the URL may carry credentials.
function describeRedirectTarget(targetUrl: string): string {
  try {
    const { protocol, host } = new URL(targetUrl)
    return `${protocol}//${host}`
  } catch {
    return 'an invalid URL'
  }
}

export async function verifyNip05Identifier(nip05: string, pubkey: string): Promise<Nip05VerificationOutcome> {
  const parsed = parseNip05Identifier(nip05)
  if (!parsed) {
    return { status: 'invalid', reason: 'unparseable NIP-05 identifier' }
  }

  const { localPart, domain } = parsed
  const url = `https://${domain}/.well-known/nostr.json?name=${encodeURIComponent(localPart)}`

  try {
    logger('verifying %s for pubkey %s via %s', nip05, pubkey, url)

    const response = await axios.get(url, {
      timeout: VERIFICATION_TIMEOUT_MS,
      headers: { Accept: 'application/json' },
      responseType: 'json',
      validateStatus: (status) => status === 200,
      maxRedirects: MAX_REDIRECTS,
      maxContentLength: MAX_RESPONSE_BYTES,
      maxBodyLength: MAX_RESPONSE_BYTES,
      // axios must not pick up a proxy itself: nip05Lookup (or the pinned agent) checks every host, redirects included.
      proxy: false,
      httpsAgent: getVerificationAgent(),
      lookup: nip05Lookup,
      // `beforeRedirect` is forwarded to follow-redirects by axios. Any throw
      // here aborts the request with that error, which we catch below.
      beforeRedirect: (options: { href?: string; protocol?: string; hostname?: string }) => {
        const href = options.href ?? `${options.protocol ?? ''}//${options.hostname ?? ''}`
        if (!isRedirectTargetSafe(href)) {
          throw new Error(`refused redirect to unsafe target: ${describeRedirectTarget(href)}`)
        }
      },
    })

    const parseResult = nip05ResponseSchema.safeParse(response.data)

    if (!parseResult.success) {
      const zodError = parseResult as z.SafeParseError<z.infer<typeof nip05ResponseSchema>>
      const reason = zodError.error.issues.map((i) => i.message).join('; ')
      logger('malformed response from %s: %s', url, reason)
      return { status: 'invalid', reason: `malformed response: ${reason}` }
    }

    const registeredPubkey = parseResult.data.names[localPart]
    if (typeof registeredPubkey !== 'string') {
      logger('name %s not found in response from %s', localPart, domain)
      return { status: 'mismatch' }
    }

    if (registeredPubkey.toLowerCase() !== pubkey.toLowerCase()) {
      logger('pubkey mismatch for %s (got %s)', nip05, registeredPubkey)
      return { status: 'mismatch' }
    }

    logger('verification succeeded for %s', nip05)
    return { status: 'verified' }
  } catch (error: unknown) {
    const axiosError = error as AxiosError
    const message = axiosError?.message ?? (error instanceof Error ? error.message : String(error))
    logger('verification request failed for %s: %s', nip05, message)
    return { status: 'error', reason: message }
  }
}

export function isDomainAllowed(domain: string, whitelist?: string[], blacklist?: string[]): boolean {
  const lowerDomain = domain.toLowerCase()

  if (Array.isArray(blacklist) && blacklist.length > 0) {
    if (blacklist.some((d) => lowerDomain === d.toLowerCase())) {
      return false
    }
  }

  if (Array.isArray(whitelist) && whitelist.length > 0) {
    if (!whitelist.some((d) => lowerDomain === d.toLowerCase())) {
      return false
    }
  }

  return true
}
