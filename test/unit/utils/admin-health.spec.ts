import { expect } from 'chai'
import type * as PgModule from 'pg'
import sinon from 'sinon'

import * as cacheClient from '../../../src/cache/client'
import * as databaseClient from '../../../src/database/client'
import {
  collectAdminHealthSnapshot,
  getAdminDependencyPingTimeoutMs,
  pingDatabaseWith,
  ReadinessDbClient,
} from '../../../src/utils/admin-health'

describe('admin-health', () => {
  const originalTimeout = process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS

  afterEach(() => {
    if (originalTimeout === undefined) {
      delete process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS
    } else {
      process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS = originalTimeout
    }
  })

  it('defaults dependency ping timeout when unset', () => {
    delete process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS

    expect(getAdminDependencyPingTimeoutMs()).to.equal(3000)
  })

  it('uses a valid configured dependency ping timeout', () => {
    process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS = '2500'

    expect(getAdminDependencyPingTimeoutMs()).to.equal(2500)
  })

  it('falls back when configured dependency ping timeout is below the minimum', () => {
    process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS = '50'

    expect(getAdminDependencyPingTimeoutMs()).to.equal(3000)
  })

  it('falls back when configured dependency ping timeout is not numeric', () => {
    process.env.ADMIN_DEPENDENCY_PING_TIMEOUT_MS = 'abc'

    expect(getAdminDependencyPingTimeoutMs()).to.equal(3000)
  })

  describe('pingDatabaseWith', () => {
    const client = (overrides: Partial<ReadinessDbClient> = {}): ReadinessDbClient => ({
      connect: async () => undefined,
      query: async () => undefined,
      end: async () => undefined,
      ...overrides,
    })

    it('answers ok when the probe query answers', async () => {
      let ended = false
      const probe = client({
        end: async () => {
          ended = true
        },
      })

      expect(await pingDatabaseWith(probe, 100)).to.deep.equal({ ok: true })
      expect(ended).to.equal(true)
    })

    it('answers not ok when the connection cannot be made', async () => {
      const probe = client({
        connect: async () => {
          throw new Error('connection refused')
        },
      })

      expect(await pingDatabaseWith(probe, 100)).to.deep.equal({ ok: false })
    })

    it('destroys a hung probe at the timeout instead of waiting for it', async () => {
      let destroyed = false
      let ended = false
      const probe = client({
        query: () => new Promise(() => undefined),
        connection: {
          stream: {
            destroy: () => {
              destroyed = true
            },
          },
        },
        end: async () => {
          ended = true
        },
      })

      const startedAt = Date.now()
      const result = await pingDatabaseWith(probe, 50)

      expect(result).to.deep.equal({ ok: false })
      expect(destroyed).to.equal(true)
      expect(ended).to.equal(true)
      expect(Date.now() - startedAt).to.be.lessThan(1000)
    })

    it('still ends the client when ending it throws', async () => {
      const probe = client({
        end: async () => {
          throw new Error('already closed')
        },
      })

      expect(await pingDatabaseWith(probe, 100)).to.deep.equal({ ok: true })
    })

    it('listens for the error event a reset socket emits', async () => {
      const listeners: string[] = []
      const probe = client({
        on: (event: 'error') => {
          listeners.push(event)
        },
      })

      await pingDatabaseWith(probe, 100)

      expect(listeners).to.deep.equal(['error'])
    })

    it('does not outlive the deadline waiting for a close that never finishes', async () => {
      let destroyed = false
      const probe = client({
        end: () => new Promise(() => undefined),
        connection: {
          stream: {
            destroy: () => {
              destroyed = true
            },
          },
        },
      })

      const startedAt = Date.now()
      const result = await pingDatabaseWith(probe, 50)

      expect(result).to.deep.equal({ ok: true })
      expect(destroyed).to.equal(true)
      expect(Date.now() - startedAt).to.be.lessThan(1000)
    })
  })

  describe('collectAdminHealthSnapshot database probe', () => {
    const envNames = [
      'ADMIN_DEPENDENCY_PING_TIMEOUT_MS',
      'DB_URI',
      'DB_HOST',
      'DB_PORT',
      'DB_USER',
      'DB_PASSWORD',
      'DB_NAME',
    ] as const
    const saved = new Map<string, string | undefined>()

    beforeEach(() => {
      for (const name of envNames) {
        saved.set(name, process.env[name])
        delete process.env[name]
      }
      process.env.DB_HOST = 'db.example'
      process.env.DB_PORT = '5432'
      process.env.DB_USER = 'relay'
      process.env.DB_PASSWORD = 'secret'
      process.env.DB_NAME = 'nostream'

      sinon
        .stub(cacheClient, 'getCacheClient')
        .returns({ isOpen: true, ping: async () => 'PONG' } as ReturnType<typeof cacheClient.getCacheClient>)
    })

    afterEach(() => {
      sinon.restore()
      for (const name of envNames) {
        const value = saved.get(name)
        if (value === undefined) {
          delete process.env[name]
        } else {
          process.env[name] = value
        }
      }
      saved.clear()
    })

    it('opens its own bounded client instead of taking a pool slot', async () => {
      const constructed: unknown[] = []
      const probe = {
        connect: sinon.stub().resolves(),
        query: sinon.stub().resolves(),
        end: sinon.stub().resolves(),
        connection: {},
      }
      // The namespace import is a frozen copy of the module, so the stub goes on the module
      // object the source under test resolves `Client` from.
      const pgModule = require('pg') as typeof PgModule
      sinon.stub(pgModule, 'Client').callsFake((config: unknown) => {
        constructed.push(config)
        return probe as unknown as InstanceType<typeof pgModule.Client>
      })
      const pooledClient = sinon.stub(databaseClient, 'getMasterDbClient')

      const snapshot = await collectAdminHealthSnapshot()

      expect(snapshot.database).to.deep.equal({ ok: true })
      expect(constructed).to.have.length(1)
      // Every wait the probe can have is bounded by the ping timeout: a connect that
      // hangs, a query that hangs, or a statement the server never finishes.
      expect(constructed[0]).to.include({
        host: 'db.example',
        port: 5432,
        user: 'relay',
        database: 'nostream',
        connectionTimeoutMillis: 3000,
        query_timeout: 3000,
        statement_timeout: 3000,
        application_name: 'nostream-readyz',
      })
      expect(probe.query.calledWith('SELECT 1')).to.equal(true)
      expect(probe.end.calledOnce).to.equal(true)
      // The application pool is what made readiness lie; the probe must not take a slot from it.
      expect(pooledClient.called).to.equal(false)
    })
  })
})
