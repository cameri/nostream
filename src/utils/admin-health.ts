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
 * A timeout destroys the socket before the client is ended: a query that never returns
 * would otherwise leave the connection open until the server notices, and the client
 * ends a destroyed connection at once.
 */
export const pingDatabaseWith = async (
  client: ReadinessDbClient,
  timeoutMs: number,
): Promise<AdminDependencyHealth> => {
  let timer: NodeJS.Timeout | undefined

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
    try {
      await client.end()
    } catch {
      // The socket is already gone; there is nothing left to close.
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
