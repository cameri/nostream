import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

chai.use(sinonChai)
chai.use(chaiAsPromised)

const { expect } = chai

import { RedisAdapter } from '../../../src/adapters/redis-adapter'

describe('RedisAdapter', () => {
  let sandbox: Sinon.SinonSandbox
  let client: any
  let adapter: RedisAdapter

  let originalConsoleError: typeof console.error
  let originalKeyPrefix: string | undefined

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    originalKeyPrefix = process.env.REDIS_KEY_PREFIX
    delete process.env.REDIS_KEY_PREFIX
    originalConsoleError = console.error
    console.error = () => undefined

    client = {
      connect: sandbox.stub().resolves(),
      on: sandbox.stub().returnsThis(),
      exists: sandbox.stub(),
      get: sandbox.stub(),
      set: sandbox.stub(),
      zRemRangeByScore: sandbox.stub(),
      zRemRangeByRank: sandbox.stub(),
      zCard: sandbox.stub(),
      zRange: sandbox.stub(),
      expire: sandbox.stub(),
      zAdd: sandbox.stub(),
      removeListener: sandbox.stub(),
      once: sandbox.stub(),
      del: sandbox.stub(),
      hGet: sandbox.stub(),
      hSet: sandbox.stub(),
      sAdd: sandbox.stub(),
      sMembers: sandbox.stub(),
      scriptLoad: sandbox.stub(),
      evalSha: sandbox.stub(),
      isOpen: false,
    }

    adapter = new RedisAdapter(client)
  })

  afterEach(() => {
    console.error = originalConsoleError
    if (originalKeyPrefix === undefined) {
      delete process.env.REDIS_KEY_PREFIX
    } else {
      process.env.REDIS_KEY_PREFIX = originalKeyPrefix
    }
    sandbox.restore()
  })

  describe('constructor', () => {
    it('calls client.connect()', () => {
      expect(client.connect).to.have.been.calledOnce
    })

    it('registers event listeners for connect, ready, error, and reconnecting', () => {
      expect(client.on).to.have.been.calledWith('connect')
      expect(client.on).to.have.been.calledWith('ready')
      expect(client.on).to.have.been.calledWith('error')
      expect(client.on).to.have.been.calledWith('reconnecting')
    })
  })

  describe('constructor error handling', () => {
    it('handles connection rejection without throwing', () => {
      const failingClient = {
        connect: sandbox.stub().rejects(new Error('connection refused')),
        on: sandbox.stub().returnsThis(),
      }

      expect(() => new RedisAdapter(failingClient as any)).not.to.throw()
    })
  })

  describe('hasKey', () => {
    it('awaits connection and calls client.exists with the key', async () => {
      client.exists.resolves(1)

      const result = await adapter.hasKey('test-key')

      expect(client.exists).to.have.been.calledOnceWithExactly('test-key')
      expect(result).to.be.true
    })

    it('returns false when key does not exist', async () => {
      client.exists.resolves(0)

      const result = await adapter.hasKey('missing-key')

      expect(result).to.be.false
    })
  })

  describe('getKey', () => {
    it('awaits connection and calls client.get with the key', async () => {
      client.get.resolves('test-value')

      const result = await adapter.getKey('test-key')

      expect(client.get).to.have.been.calledOnceWithExactly('test-key')
      expect(result).to.equal('test-value')
    })

    it('returns null when key does not exist', async () => {
      client.get.resolves(null)

      const result = await adapter.getKey('missing-key')

      expect(result).to.be.null
    })
  })

  describe('setKey', () => {
    it('returns true when client.set returns OK', async () => {
      client.set.resolves('OK')

      const result = await adapter.setKey('key', 'value')

      expect(client.set).to.have.been.calledOnceWithExactly('key', 'value')
      expect(result).to.be.true
    })

    it('returns false when client.set does not return OK', async () => {
      client.set.resolves(null)

      const result = await adapter.setKey('key', 'value')

      expect(result).to.be.false
    })
  })

  describe('setKeyIfNotExists', () => {
    it('returns true when NX set creates the key', async () => {
      client.set.resolves('OK')

      const result = await adapter.setKeyIfNotExists('key', 'value', 60)

      expect(client.set).to.have.been.calledOnceWithExactly('key', 'value', { EX: 60, NX: true })
      expect(result).to.be.true
    })

    it('returns false when the key already exists', async () => {
      client.set.resolves(null)

      const result = await adapter.setKeyIfNotExists('key', 'value', 60)

      expect(result).to.be.false
    })
  })

  describe('removeRangeByScoreFromSortedSet', () => {
    it('calls client.zRemRangeByScore with correct arguments', async () => {
      client.zRemRangeByScore.resolves(3)

      const result = await adapter.removeRangeByScoreFromSortedSet('sorted-key', 10, 20)

      expect(client.zRemRangeByScore).to.have.been.calledOnceWithExactly('sorted-key', 10, 20)
      expect(result).to.equal(3)
    })
  })

  describe('removeRangeByRankFromSortedSet', () => {
    it('calls client.zRemRangeByRank with correct arguments', async () => {
      client.zRemRangeByRank.resolves(2)

      const result = await adapter.removeRangeByRankFromSortedSet('sorted-key', 0, 5)

      expect(client.zRemRangeByRank).to.have.been.calledOnceWithExactly('sorted-key', 0, 5)
      expect(result).to.equal(2)
    })
  })

  describe('getRangeFromSortedSet', () => {
    it('calls client.zRange with correct arguments', async () => {
      client.zRange.resolves(['a', 'b', 'c'])

      const result = await adapter.getRangeFromSortedSet('sorted-key', 0, 10)

      expect(client.zRange).to.have.been.calledOnceWithExactly('sorted-key', 0, 10)
      expect(result).to.deep.equal(['a', 'b', 'c'])
    })

    it('returns empty array when set is empty', async () => {
      client.zRange.resolves([])

      const result = await adapter.getRangeFromSortedSet('empty-key', 0, 10)

      expect(result).to.deep.equal([])
    })
  })

  describe('setKeyExpiry', () => {
    it('calls client.expire with correct arguments', async () => {
      client.expire.resolves(true)

      await adapter.setKeyExpiry('key', 3600)

      expect(client.expire).to.have.been.calledOnceWithExactly('key', 3600)
    })
  })

  describe('addToSortedSet', () => {
    it('transforms record entries to score/value members and calls client.zAdd', async () => {
      client.zAdd.resolves(2)

      const set = { member1: '100', member2: '200' }
      const result = await adapter.addToSortedSet('sorted-key', set)

      expect(client.zAdd).to.have.been.calledOnce
      const callArgs = client.zAdd.firstCall.args
      expect(callArgs[0]).to.equal('sorted-key')
      expect(callArgs[1]).to.deep.include.members([
        { score: 100, value: 'member1' },
        { score: 200, value: 'member2' },
      ])
      expect(result).to.equal(2)
    })

    it('handles a single entry', async () => {
      client.zAdd.resolves(1)

      const set = { 'only-member': '50' }
      const result = await adapter.addToSortedSet('sorted-key', set)

      const callArgs = client.zAdd.firstCall.args
      expect(callArgs[1]).to.deep.equal([{ score: 50, value: 'only-member' }])
      expect(result).to.equal(1)
    })
  })

  describe('deleteKey', () => {
    it('calls client.del with the key and returns the result', async () => {
      client.del.resolves(1)

      const result = await adapter.deleteKey('test-key')

      expect(client.del).to.have.been.calledOnceWithExactly('test-key')
      expect(result).to.equal(1)
    })
  })

  describe('getHKey', () => {
    it('calls client.hGet with key and field and returns the value', async () => {
      client.hGet.resolves('test-value')

      const result = await adapter.getHKey('test-key', 'test-field')

      expect(client.hGet).to.have.been.calledOnceWithExactly('test-key', 'test-field')
      expect(result).to.equal('test-value')
    })

    it('returns empty string when field does not exist', async () => {
      client.hGet.resolves(undefined)

      const result = await adapter.getHKey('test-key', 'missing-field')

      expect(result).to.equal('')
    })
  })

  describe('setHKey', () => {
    it('calls client.hSet with key and fields and returns true', async () => {
      client.hSet.resolves(1)

      const result = await adapter.setHKey('test-key', { field1: 'value1', field2: 'value2' })

      expect(client.hSet).to.have.been.calledOnceWithExactly('test-key', { field1: 'value1', field2: 'value2' })
      expect(result).to.be.true
    })
  })

  describe('addToSet', () => {
    it('calls client.sAdd with key and members and returns the count added', async () => {
      client.sAdd.resolves(2)

      const result = await adapter.addToSet('test-key', ['member1', 'member2'])

      expect(client.sAdd).to.have.been.calledOnceWithExactly('test-key', ['member1', 'member2'])
      expect(result).to.equal(2)
    })
  })

  describe('getSetMembers', () => {
    it('calls client.sMembers with the key and returns the members', async () => {
      client.sMembers.resolves(['member1', 'member2'])

      const result = await adapter.getSetMembers('test-key')

      expect(client.sMembers).to.have.been.calledOnceWithExactly('test-key')
      expect(result).to.deep.equal(['member1', 'member2'])
    })
  })

  describe('eval', () => {
    it('loads script on first call and uses evalSha', async () => {
      client.scriptLoad.resolves('abc123sha')
      client.evalSha.resolves(1)

      const result = await adapter.eval('local x = 1', ['key1'], ['arg1'])

      expect(client.scriptLoad).to.have.been.calledOnce
      expect(client.evalSha).to.have.been.calledOnceWithExactly('abc123sha', { keys: ['key1'], arguments: ['arg1'] })
      expect(result).to.equal(1)
    })

    it('reuses cached SHA on subsequent calls', async () => {
      client.scriptLoad.resolves('abc123sha')
      client.evalSha.resolves(0)

      await adapter.eval('local x = 1', ['key1'], ['arg1'])
      await adapter.eval('local x = 1', ['key1'], ['arg1'])

      expect(client.scriptLoad).to.have.been.calledOnce
      expect(client.evalSha).to.have.been.calledTwice
    })

    it('reloads script and retries after NOSCRIPT', async () => {
      client.scriptLoad.onFirstCall().resolves('stale-sha')
      client.scriptLoad.onSecondCall().resolves('fresh-sha')
      client.evalSha.onFirstCall().rejects(Object.assign(new Error('NOSCRIPT No matching script'), { code: 'NOSCRIPT' }))
      client.evalSha.onSecondCall().resolves('recovered')

      const result = await adapter.eval('local x = 1', ['key1'], ['arg1'])

      expect(client.scriptLoad).to.have.been.calledTwice
      expect(client.evalSha).to.have.been.calledTwice
      expect(result).to.equal('recovered')
    })
  })

  describe('key prefix', () => {
    let prefixed: RedisAdapter

    beforeEach(() => {
      prefixed = new RedisAdapter(client, 'relay-a:')
    })

    it('prefixes the key of every command', async () => {
      client.exists.resolves(1)
      client.get.resolves('v')
      client.set.resolves('OK')
      client.zRemRangeByScore.resolves(0)
      client.zRemRangeByRank.resolves(0)
      client.zRange.resolves([])
      client.expire.resolves(1)
      client.zAdd.resolves(1)
      client.del.resolves(1)
      client.hGet.resolves('f')
      client.hSet.resolves(1)
      client.sAdd.resolves(1)
      client.sMembers.resolves([])

      await prefixed.hasKey('k')
      await prefixed.getKey('k')
      await prefixed.setKey('k', 'v', 10)
      await prefixed.setKeyIfNotExists('k', 'v')
      await prefixed.removeRangeByScoreFromSortedSet('k', 0, 1)
      await prefixed.removeRangeByRankFromSortedSet('k', 0, 1)
      await prefixed.getRangeFromSortedSet('k', 0, 1)
      await prefixed.setKeyExpiry('k', 5)
      await prefixed.addToSortedSet('k', { member: '1' })
      await prefixed.deleteKey('k')
      await prefixed.getHKey('k', 'field')
      await prefixed.setHKey('k', { field: 'value' })
      await prefixed.addToSet('k', ['m'])
      await prefixed.getSetMembers('k')

      for (const stub of [
        client.exists,
        client.get,
        client.zRemRangeByScore,
        client.zRemRangeByRank,
        client.zRange,
        client.expire,
        client.zAdd,
        client.del,
        client.hGet,
        client.hSet,
        client.sAdd,
        client.sMembers,
      ]) {
        expect(stub.firstCall.args[0]).to.equal('relay-a:k')
      }
      expect(client.set.firstCall.args[0]).to.equal('relay-a:k')
      expect(client.set.secondCall.args[0]).to.equal('relay-a:k')
    })

    it('prefixes every key passed to a script, and leaves its arguments alone', async () => {
      client.scriptLoad.resolves('sha')
      client.evalSha.resolves(1)

      await prefixed.eval('return 1', ['a', 'b'], ['a'])

      expect(client.evalSha).to.have.been.calledOnceWithExactly('sha', {
        keys: ['relay-a:a', 'relay-a:b'],
        arguments: ['a'],
      })
    })

    it('reads the prefix from REDIS_KEY_PREFIX when none is passed', async () => {
      process.env.REDIS_KEY_PREFIX = 'relay-b:'
      client.get.resolves('v')

      await new RedisAdapter(client).getKey('k')

      expect(client.get).to.have.been.calledOnceWithExactly('relay-b:k')
    })

    it('preserves whitespace in REDIS_KEY_PREFIX', async () => {
      process.env.REDIS_KEY_PREFIX = 'relay-b: '
      client.get.resolves('v')

      await new RedisAdapter(client).getKey('k')

      expect(client.get).to.have.been.calledOnceWithExactly('relay-b: k')
    })

    it('leaves keys unchanged when REDIS_KEY_PREFIX is unset or empty', async () => {
      process.env.REDIS_KEY_PREFIX = ''
      client.get.resolves('v')

      await new RedisAdapter(client).getKey('k')
      await adapter.getKey('k')

      expect(client.get.firstCall.args[0]).to.equal('k')
      expect(client.get.secondCall.args[0]).to.equal('k')
    })
  })
})
