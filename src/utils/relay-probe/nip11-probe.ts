import { isIP } from 'node:net'
import axios, { AxiosError, AxiosResponse } from 'axios'
import { z } from 'zod'

import { pubkeySchema } from '../../schemas/base-schema'
import { createSafeLookup, isBlockedAddress } from '../safe-lookup'
import { Nip11Result } from './types'

const MAX_RESPONSE_BYTES = 256 * 1024
const MAX_REDIRECTS = 1
const REDIRECT_STATUSES = new Set([301, 302, 303, 307, 308])

const nip11LimitationSchema = z
  .object({
    auth_required: z.boolean().optional(),
    restricted_writes: z.boolean().optional(),
    payment_required: z.boolean().optional(),
    min_pow_difficulty: z.number().optional(),
  })
  .passthrough()

const nip11DocumentSchema = z
  .object({
    name: z.string().optional(),
    pubkey: pubkeySchema.optional(),
    supported_nips: z.array(z.number().int().positive()).optional(),
    limitation: nip11LimitationSchema.optional(),
    fees: z
      .object({
        publication: z
          .array(
            z.object({
              kinds: z.array(z.number().int()).optional(),
            }),
          )
          .optional(),
      })
      .optional(),
    accepted_kinds: z.array(z.number().int()).optional(),
  })
  .passthrough()

export interface Nip11Fetcher {
  fetch(url: string, timeoutMs: number): Promise<Nip11Result>
}

export const isBlockedNip11Address = isBlockedAddress

export const safeNip11Lookup = createSafeLookup('NIP-11')

/**
 * Reject NIP-11 fetch targets that would turn relay probing into an SSRF primitive.
 * Mirrors the NIP-05 verification guard in src/utils/nip05.ts. This only inspects the
 * URL: assertSafeNip11Target also resolves the host before a request is made.
 */
export const isNip11FetchTargetSafe = (targetUrl: string): boolean => {
  let parsed: URL
  try {
    parsed = new URL(targetUrl)
  } catch {
    return false
  }

  if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') {
    return false
  }

  const host = parsed.hostname.toLowerCase()
  if (host === 'localhost' || host === '0.0.0.0' || host.endsWith('.localhost')) {
    return false
  }

  // URL.hostname keeps the brackets around an IPv6 literal.
  const bareHost = host.startsWith('[') && host.endsWith(']') ? host.slice(1, -1) : host

  // NIP-11 fetch targets should be hostnames, so refuse IPv6 literals outright.
  if (isIP(bareHost) === 6) {
    return false
  }

  // Node skips `lookup` for an IP literal, so judge IPv4 literals against the shared blocklist here.
  if (isIP(bareHost) === 4 && isBlockedAddress(bareHost)) {
    return false
  }

  return true
}

const timeoutError = (timeoutMs: number): Error => new Error(`NIP-11 request timed out after ${timeoutMs}ms`)

/**
 * Race a promise against a deadline so DNS resolution shares the fetch budget with the
 * request instead of adding an unbounded wait before it.
 */
const withDeadline = <T>(promise: Promise<T>, deadline: number, timeoutMs: number): Promise<T> => {
  const remaining = deadline - Date.now()
  if (remaining <= 0) {
    // Observe a late rejection from an operation the caller already started, so the
    // timeout does not leave it unhandled.
    promise.catch(() => undefined)
    return Promise.reject(timeoutError(timeoutMs))
  }

  let timer: NodeJS.Timeout | undefined
  const expired = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(timeoutError(timeoutMs)), remaining)
    timer.unref()
  })

  return Promise.race([promise, expired]).finally(() => {
    if (timer) {
      clearTimeout(timer)
    }
  })
}

const hostToResolve = (targetUrl: string): string | undefined => {
  if (!isNip11FetchTargetSafe(targetUrl)) {
    throw new Error(`refused unsafe NIP-11 fetch target: ${targetUrl}`)
  }

  const host = new URL(targetUrl).hostname.toLowerCase()
  const bareHost = host.startsWith('[') && host.endsWith(']') ? host.slice(1, -1) : host

  // IP literals skip Node's lookup; isNip11FetchTargetSafe already judged them.
  return isIP(bareHost) ? undefined : bareHost
}

/**
 * Reject a NIP-11 URL that is unsafe to request. Besides the syntactic check, resolve the
 * host so a name whose A/AAAA records point at a private address is refused before the
 * request is made. The connection-time `lookup` repeats the check for redirect hops.
 */
export const assertSafeNip11Target = async (
  targetUrl: string,
  controls?: { deadline: number; timeoutMs: number },
): Promise<void> => {
  const host = hostToResolve(targetUrl)
  if (host === undefined) {
    return
  }

  if (controls && controls.deadline - Date.now() <= 0) {
    throw timeoutError(controls.timeoutMs)
  }

  const lookup = safeNip11Lookup(host, {})
  await (controls ? withDeadline(lookup, controls.deadline, controls.timeoutMs) : lookup)
}

export interface FetchNip11DocumentOptions {
  timeoutMs: number
  maxContentBytes: number
}

// Abort the request at the shared deadline, so DNS, connect, headers and body all stay
// inside the timeout even if the transport's own timer starts late.
const requestNip11Document = async (
  target: string,
  options: FetchNip11DocumentOptions,
  deadline: number,
): Promise<AxiosResponse> => {
  const remaining = deadline - Date.now()
  if (remaining <= 0) {
    throw timeoutError(options.timeoutMs)
  }

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), remaining)
  timer.unref()

  try {
    return await axios.get(target, {
      timeout: remaining,
      signal: controller.signal,
      headers: { Accept: 'application/nostr+json' },
      responseType: 'json',
      validateStatus: (status) => status === 200 || REDIRECT_STATUSES.has(status),
      // Redirects are followed below so each hop is resolved and checked first.
      maxRedirects: 0,
      maxContentLength: options.maxContentBytes,
      maxBodyLength: options.maxContentBytes,
      // Direct egress: a proxy would resolve/connect on our behalf and
      // bypass safeNip11Lookup's private-address rejection.
      proxy: false,
      lookup: safeNip11Lookup,
    })
  } catch (error) {
    if (controller.signal.aborted) {
      throw timeoutError(options.timeoutMs)
    }
    throw error
  } finally {
    clearTimeout(timer)
  }
}

/**
 * Fetch a NIP-11 document, following at most one redirect. Redirects are handled here
 * instead of by axios so every hop is checked with assertSafeNip11Target, including a
 * target hostname that resolves to a private address. The deadline starts before the
 * first lookup, so DNS and both requests share one timeout.
 */
export const fetchNip11Document = async (url: string, options: FetchNip11DocumentOptions): Promise<unknown> => {
  const deadline = Date.now() + options.timeoutMs
  let target = url

  for (let redirects = 0; ; redirects++) {
    await assertSafeNip11Target(target, { deadline, timeoutMs: options.timeoutMs })

    const response = await requestNip11Document(target, options, deadline)

    if (response.status === 200) {
      return response.data
    }

    const location = response.headers.location
    if (typeof location !== 'string' || location.length === 0) {
      throw new Error(`NIP-11 request failed with status ${response.status}`)
    }

    if (redirects >= MAX_REDIRECTS) {
      throw new Error(`NIP-11 request exceeded the ${MAX_REDIRECTS}-redirect limit`)
    }

    try {
      target = new URL(location, target).toString()
    } catch {
      throw new Error(`refused redirect to invalid NIP-11 target: ${location}`)
    }
  }
}

export const createNodeNip11Fetcher = (): Nip11Fetcher => ({
  fetch: async (url, timeoutMs) => {
    try {
      const data = await fetchNip11Document(url, {
        timeoutMs,
        maxContentBytes: MAX_RESPONSE_BYTES,
      })

      const parsed = nip11DocumentSchema.safeParse(data)
      if (!parsed.success) {
        const reason = parsed.error.issues.map((issue) => issue.message).join('; ')
        throw new Error(`invalid NIP-11 document: ${reason}`)
      }

      const limitation = parsed.data.limitation
      const acceptedKinds = parsed.data.accepted_kinds?.length
        ? [...parsed.data.accepted_kinds].sort((a, b) => a - b)
        : undefined

      return {
        statusCode: 200,
        name: parsed.data.name,
        pubkey: parsed.data.pubkey,
        supportedNips: parsed.data.supported_nips,
        limitation: limitation
          ? {
              authRequired: limitation.auth_required,
              restrictedWrites: limitation.restricted_writes,
              paymentRequired: limitation.payment_required,
              minPowDifficulty: limitation.min_pow_difficulty,
            }
          : undefined,
        acceptedKinds,
        rawDocument: JSON.stringify(parsed.data),
      }
    } catch (error: unknown) {
      const axiosError = error as AxiosError
      if (axiosError.response?.status) {
        throw new Error(`NIP-11 request failed with status ${axiosError.response.status}`)
      }

      const message = axiosError?.message ?? (error instanceof Error ? error.message : String(error))
      throw new Error(message)
    }
  },
})

export const probeNip11 = async (fetcher: Nip11Fetcher, url: string, timeoutMs: number): Promise<Nip11Result> => {
  return fetcher.fetch(url, timeoutMs)
}
