import { expect } from 'chai'

import { getAdminDependencyPingTimeoutMs, ReadinessDbClient, pingDatabaseWith } from '../../../src/utils/admin-health'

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
  })
})
