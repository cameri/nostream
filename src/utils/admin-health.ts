import { Client, ClientConfig } from 'pg'

import { getCacheClient } from '../cache/client'
import { getMasterConnectionConfig } from '../database/client'
import { createLogger } from '../factories/logger-factory'
import { delayMs } from './misc'

const logger = createLogger('admin-health')

const DEFAULT_ADMIN_DEPENDENCY_PING_TIMEOUT_MS = 3000
const MIN_ADMIN_DEPENDENCY_PING_TIMEOUT_MS = 100

export interface AdminDependencyHealth {
  ok: boolean
}

export interface AdminHealthSnapshot {
  status: 'ok' | 'degraded'
  uptimeSeconds: number
  worker: {
    type: string
    index?: string
  }
  database: AdminDependencyHealth
  redis: AdminDependencyHealth
}

export const getAdminDependencyPingTimeoutMs = (): number => {
  const configuredValue = process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS
  if (configuredValue === undefined || configuredValue.trim() === '') {
    return DEFAULT_ADMIN_DEPENDENCY_PING_TIMEOUT_MS
  }

  const timeoutCandidate = Number(configuredValue)
  if (!Number.isFinite(timeoutCandidate) || timeoutCandidate < MIN_ADMIN_DEPENDENCY_PING_TIMEOUT_MS) {
    logger.warn(
      'invalid ADMIN_DEPENDENCY_PING_TIMEOUT_MS=%o, falling back to %d',
      configuredValue,
      DEFAULT_ADMIN_DEPENDENCY_PING_TIMEOUT_MS,
    )
    return DEFAULT_ADMIN_DEPENDENCY_PING_TIMEOUT_MS
  }

  return timeoutCandidate
}

export const collectAdminHealthSnapshot = async (): Promise<AdminHealthSnapshot> => {
  const [database, redis] = await Promise.all([pingDatabase(), pingRedis()])

  return {
    status: database.ok && redis.ok ? 'ok' : 'degraded',
    uptimeSeconds: Math.floor(process.uptime()),
    worker: {
      type: process.env.WORKER_TYPE ?? 'primary',
      ...(process.env.WORKER_INDEX ? { index: process.env.WORKER_INDEX } : {}),
    },
    database,
    redis,
  }
}

const withTimeout = async <T>(operation: Promise<T>, timeoutMs: number): Promise<T> => {
  return Promise.race([
    operation,
    delayMs(timeoutMs).then(() => {
      throw new Error(`dependency ping timed out after ${timeoutMs}ms`)
    }),
  ])
}

/**
 * The parts of a `pg` client the readiness probe uses, so a test can stand one in.
 */
export interface ReadinessDbClient {
  connect: () => Promise<unknown>
  query: (text: string) => Promise<unknown>
  end: () => Promise<void>
  on?: (event: 'error', listener: (error: Error) => void) => unknown
  connection?: { stream?: { destroy: () => void } } | null
}

/**
 * A client the probe owns, so a saturated application pool cannot answer readiness.
 *
 * `max` on the master pool is 3 by default: three queries that never complete hold
 * every slot, and a ping that waits for one of them reports a healthy database as down.
 * A client of its own always has a slot, and the connect and query timeouts bound it
 * rather than leaving it queued behind an acquire that may take 60 s.
 */
const createReadinessDbClient = (timeoutMs: number): Client => {
  const connection = getMasterConnectionConfig()
  const config: ClientConfig =
    typeof connection === 'string' ? { connectionString: connection } : (connection as ClientConfig)

  return new Client({
    ...config,
    connectionTimeoutMillis: timeoutMs,
    query_timeout: timeoutMs,
    statement_timeout: timeoutMs,
    application_name: 'nostream-readyz',
  })
}

const destroyConnection = (client: ReadinessDbClient): void => {
  client.connection?.stream?.destroy()
}

/**
 * Runs the readiness query on `client` and answers within `timeoutMs`.
 *
 * The client is discarded whatever happens, and nothing it does may outlive the
 * deadline: a timeout destroys the socket rather than waiting for a query or a
 * close that may never finish, and an `error` event gets a listener because an
 * unhandled one would end the process — the query promise already reports the
 * failure the probe cares about.
 */
export const pingDatabaseWith = async (
  client: ReadinessDbClient,
  timeoutMs: number,
): Promise<AdminDependencyHealth> => {
  const deadline = Date.now() + timeoutMs
  let timer: NodeJS.Timeout | undefined

  // A reset socket emits `error` on the client as well as failing the query.
  client.on?.('error', () => undefined)

  const probe = (async () => {
    await client.connect()
    await client.query('SELECT 1')
  })()

  const timedOut = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      destroyConnection(client)
      reject(new Error(`dependency ping timed out after ${timeoutMs}ms`))
    }, timeoutMs)
  })

  try {
    await Promise.race([probe, timedOut])
    return { ok: true }
  } catch {
    return { ok: false }
  } finally {
    if (timer) {
      clearTimeout(timer)
    }
    // The loser of the race must not surface as an unhandled rejection.
    probe.catch(() => undefined)
    await closeClient(client, Math.max(0, deadline - Date.now()))
  }
}

/**
 * Ends `client` within `budgetMs`, destroying the socket if closing does not finish in
 * time: a silent network drop can keep `end()` waiting on an event that never arrives.
 */
const closeClient = async (client: ReadinessDbClient, budgetMs: number): Promise<void> => {
  let timer: NodeJS.Timeout | undefined
  const closing = client.end().catch(() => undefined)
  const expired = new Promise<void>((resolve) => {
    timer = setTimeout(() => {
      destroyConnection(client)
      resolve()
    }, budgetMs)
  })

  try {
    await Promise.race([closing, expired])
  } finally {
    if (timer) {
      clearTimeout(timer)
    }
  }
}

const pingDatabase = async (): Promise<AdminDependencyHealth> => {
  const timeoutMs = getAdminDependencyPingTimeoutMs()

  return pingDatabaseWith(createReadinessDbClient(timeoutMs), timeoutMs)
}

const pingRedis = async (): Promise<AdminDependencyHealth> => {
  const timeoutMs = getAdminDependencyPingTimeoutMs()

  try {
    const client = getCacheClient()
    if (!client.isOpen) {
      await withTimeout(client.connect(), timeoutMs)
    }
    const pong = await withTimeout(client.ping(), timeoutMs)
    return { ok: pong === 'PONG' }
  } catch {
    return { ok: false }
  }
}
