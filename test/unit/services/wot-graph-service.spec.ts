import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

chai.use(sinonChai)
chai.use(chaiAsPromised)

const { expect } = chai

import pino from 'pino'

import { ICacheAdapter } from '../../../src/@types/adapters'
import { Tag } from '../../../src/@types/base'
import { DBEvent } from '../../../src/@types/event'
import { IEventRepository } from '../../../src/@types/repositories'
import { Settings } from '../../../src/@types/settings'
import { logger as baseLogger } from '../../../src/logger'
import {
  WOT_FOLLOW_LIST_BATCH_SIZE,
  WOT_INVALIDATION_KEY,
  WotGraphService,
} from '../../../src/services/wot-graph-service'

describe('WotGraphService', () => {
  const seedPubkey = 'a'.repeat(64)

  let cache: ICacheAdapter
  let eventRepository: IEventRepository
  let settings: Settings

  let getSetMembersStub: Sinon.SinonStub
  let addToSetStub: Sinon.SinonStub
  let deleteKeyStub: Sinon.SinonStub
  let findByFiltersStub: Sinon.SinonStub

  let sandbox: Sinon.SinonSandbox

  let originalConsoleError: typeof console.error

  const dbEventWithFollows = (tags: Tag[], author = seedPubkey): DBEvent =>
    ({
      id: 'row-id',
      event_id: Buffer.from('00', 'hex'),
      event_pubkey: Buffer.from(author, 'hex'),
      event_kind: 3,
      event_created_at: 0,
      event_content: '',
      event_tags: tags,
      event_signature: Buffer.from('00', 'hex'),
      first_seen: new Date(),
    }) as any

  const followsOf: Record<string, string[]> = {}
  const plainKeys: Record<string, string> = {}

  const service = () => new WotGraphService(cache, eventRepository, () => settings)

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    originalConsoleError = console.error
    console.error = () => undefined

    for (const key of Object.keys(followsOf)) {
      delete followsOf[key]
    }

    getSetMembersStub = sandbox.stub().callsFake(async (key: string) => {
      const pubkey = key.replace('wot:follows:', '')
      return followsOf[pubkey] ?? []
    })
    addToSetStub = sandbox.stub().callsFake(async (key: string, members: string[]) => {
      const pubkey = key.replace('wot:follows:', '')
      followsOf[pubkey] = [...(followsOf[pubkey] ?? []), ...members]
      return members.length
    })
    deleteKeyStub = sandbox.stub().callsFake(async (key: string) => {
      const pubkey = key.replace('wot:follows:', '')
      delete followsOf[pubkey]
      return 1
    })
    for (const key of Object.keys(plainKeys)) {
      delete plainKeys[key]
    }
    cache = {
      getKey: sandbox.stub().callsFake(async (key: string) => plainKeys[key] ?? ''),
      setKey: sandbox.stub().callsFake(async (key: string, value: string) => {
        plainKeys[key] = value
        return true
      }),
      getSetMembers: getSetMembersStub,
      addToSet: addToSetStub,
      deleteKey: deleteKeyStub,
    } as any

    findByFiltersStub = sandbox.stub().resolves([])
    eventRepository = {
      findByFilters: findByFiltersStub,
    } as any

    settings = {
      wot: {
        enabled: true,
        seedPubkey,
        minimumFollowers: 1,
        maxDepth: 2,
        minRebuildIntervalSeconds: 0,
        refreshIntervalHours: 24,
      },
    } as any
  })

  afterEach(() => {
    console.error = originalConsoleError
    sandbox.restore()
  })

  describe('isReady', () => {
    it('is false before any distance has been resolved', () => {
      expect(service().isReady()).to.equal(false)
    })

    it('is true after a distance lookup triggers a build', async () => {
      const wot = service()
      await wot.getDistance('someone')
      expect(wot.isReady()).to.equal(true)
    })
  })

  describe('warmUp', () => {
    it('does not block the caller', () => {
      const wot = service()
      expect(() => wot.warmUp()).to.not.throw()
      expect(wot.isReady()).to.equal(false)
    })

    it('eventually completes a build without a getDistance call', async () => {
      const wot = service()
      wot.warmUp()
      await new Promise((resolve) => setImmediate(resolve))
      expect(wot.isReady()).to.equal(true)
    })

    it('does nothing when wot is disabled, so a later hot-enable still triggers a real build', async () => {
      settings.wot!.enabled = false
      const wot = service()

      wot.warmUp()
      await new Promise((resolve) => setImmediate(resolve))
      expect(wot.isReady()).to.equal(false)

      settings.wot!.enabled = true
      await wot.getDistance('someone')
      expect(wot.isReady()).to.equal(true)
    })
  })

  describe('getDistance', () => {
    it('returns undefined when wot is disabled', async () => {
      settings.wot!.enabled = false
      const distance = await service().getDistance('someone')
      expect(distance).to.be.undefined
      expect(getSetMembersStub).not.to.have.been.called
    })

    it('returns 0 for the seed pubkey without building the graph', async () => {
      const distance = await service().getDistance(seedPubkey)
      expect(distance).to.equal(0)
      expect(getSetMembersStub).not.to.have.been.called
    })

    it('returns 1 for a direct follow of the seed', async () => {
      followsOf[seedPubkey] = ['direct-follow']
      const distance = await service().getDistance('direct-follow')
      expect(distance).to.equal(1)
    })

    it('returns undefined for a pubkey outside the trust graph', async () => {
      followsOf[seedPubkey] = ['direct-follow']
      const distance = await service().getDistance('stranger')
      expect(distance).to.be.undefined
    })

    it('includes a 2-hop pubkey once it meets minimumFollowers', async () => {
      settings.wot!.minimumFollowers = 2
      followsOf[seedPubkey] = ['a', 'b']
      followsOf.a = ['c']
      followsOf.b = ['c']

      const distance = await service().getDistance('c')
      expect(distance).to.equal(2)
    })

    it('excludes a 2-hop pubkey that does not meet minimumFollowers', async () => {
      settings.wot!.minimumFollowers = 2
      followsOf[seedPubkey] = ['a', 'b']
      followsOf.a = ['d']
      // only followed by 'a', not 'b' -- below the threshold of 2

      const distance = await service().getDistance('d')
      expect(distance).to.be.undefined
    })

    it('does not look beyond the configured maxDepth', async () => {
      settings.wot!.maxDepth = 1
      followsOf[seedPubkey] = ['a']
      followsOf.a = ['c']

      const distance = await service().getDistance('c')
      expect(distance).to.be.undefined
    })

    it('falls back to the event repository when a follow list is not cached, and primes the cache', async () => {
      settings.wot!.maxDepth = 1
      findByFiltersStub.resolves([dbEventWithFollows([['p', 'direct-follow']])])

      const distance = await service().getDistance('direct-follow')

      expect(distance).to.equal(1)
      expect(findByFiltersStub).to.have.been.calledOnceWithExactly([{ kinds: [3], authors: [seedPubkey], limit: 1 }])
      expect(addToSetStub).to.have.been.calledOnceWithExactly(`wot:follows:${seedPubkey}`, ['direct-follow'])
    })

    it('promotes a candidate once its cumulative followers across depths meet minimumFollowers, even if no single depth layer alone does', async () => {
      settings.wot!.minimumFollowers = 2
      settings.wot!.maxDepth = 3
      followsOf[seedPubkey] = ['a', 'p', 'q']
      followsOf.a = ['x'] // x gets 1 follower from the depth-1 layer -- not enough alone
      followsOf.p = ['b']
      followsOf.q = ['b'] // b gets 2 depth-1 followers -- promoted to depth 2
      followsOf.b = ['x'] // x gets a 2nd follower from the depth-2 layer -- 1 + 1 = 2 total

      expect(await service().getDistance('x')).to.equal(3)
    })

    it('keeps the shortest distance of an account followed again deeper in the graph', async () => {
      followsOf[seedPubkey] = ['a', 'b']
      followsOf.a = ['b', seedPubkey]

      expect(await service().getDistance('b')).to.equal(1)
    })

    it('counts a follow list that repeats a p tag as one vote', async () => {
      settings.wot!.minimumFollowers = 2
      followsOf[seedPubkey] = ['a']
      followsOf.a = ['x', 'x', 'x'] // one account naming x three times is still one follower

      expect(await service().getDistance('x')).to.be.undefined
    })

    it('counts a repeated p tag once when the follow list comes from the database', async () => {
      settings.wot!.minimumFollowers = 2
      const follower = 'b'.repeat(64)
      followsOf[seedPubkey] = [follower]
      findByFiltersStub.callsFake(async (filters: any[]) =>
        filters[0].authors[0] === follower
          ? [
              dbEventWithFollows(
                [
                  ['p', 'x'],
                  ['p', 'x'],
                ],
                follower,
              ),
            ]
          : [],
      )

      expect(await service().getDistance('x')).to.be.undefined
    })

    it('withholds a distance built for other settings until the graph is rebuilt for the new ones', async () => {
      followsOf[seedPubkey] = ['a', 'b']
      followsOf.a = ['x']
      const wot = service()
      expect(await wot.getDistance('x')).to.equal(2) // minimumFollowers 1

      settings.wot!.minimumFollowers = 2
      expect(await wot.getDistance('x')).to.be.undefined // only one follower of x

      followsOf.b = ['x']
      await wot.updateFollowList('b', ['x'])
      await (wot as any).building
      expect(await wot.getDistance('x')).to.equal(2)
    })

    it('waits for a rebuild under the new settings when a lookup joins one started under the old', async () => {
      settings.wot!.maxDepth = 1 // x is two hops away, so the first build leaves it out
      followsOf[seedPubkey] = ['a']
      followsOf.a = ['x']
      const gates: Array<{ promise: Promise<void>; release: () => void }> = [0, 1].map(() => {
        let release!: () => void
        const promise = new Promise<void>((resolve) => {
          release = resolve
        })
        return { promise, release }
      })
      let builds = 0
      getSetMembersStub.callsFake(async (key: string) => {
        if (key === `wot:follows:${seedPubkey}`) {
          await gates[builds++]?.promise // each build stops on its first read, the seed's follows
        }
        return followsOf[key.replace('wot:follows:', '')] ?? []
      })
      const tick = () => new Promise((resolve) => setImmediate(resolve))

      const wot = service()
      const first = wot.getDistance('x') // starts a build under maxDepth 1 and pauses in it
      await tick()
      settings.wot!.maxDepth = 2
      let secondSettled = false
      const second = wot.getDistance('x').then((distance) => {
        secondSettled = true
        return distance
      }) // joins the build in flight, built for the old settings

      gates[0].release()
      await tick()
      expect(secondSettled).to.equal(false) // it waits for the build under the new settings

      gates[1].release()
      expect(await second).to.equal(2)
      expect(await first).to.equal(2)
    })

    it('does not answer from a graph built for other settings when the rebuild fails', async () => {
      followsOf[seedPubkey] = ['a']
      const wot = service()
      expect(await wot.getDistance('a')).to.equal(1)

      settings.wot!.maxDepth = 3
      getSetMembersStub.rejects(new Error('cache unavailable'))

      expect(await wot.getDistance('a')).to.be.undefined
    })

    it('reads an uppercase p tag from the database as the lowercase pubkey', async () => {
      settings.wot!.maxDepth = 1
      const followed = 'ab'.repeat(32)
      findByFiltersStub.resolves([dbEventWithFollows([['p', followed.toUpperCase()]])])

      const wot = service()

      expect(await wot.getDistance(followed)).to.equal(1)
      expect(addToSetStub).to.have.been.calledOnceWithExactly(`wot:follows:${seedPubkey}`, [followed])
    })

    it('reads an uppercase pubkey left in the cache by an earlier version as the lowercase pubkey', async () => {
      const followed = 'cd'.repeat(32)
      followsOf[seedPubkey] = [followed.toUpperCase()]

      expect(await service().getDistance(followed)).to.equal(1)
    })

    it('follows an account whose pubkey was written in uppercase in the contact list that named it', async () => {
      const first = 'ab'.repeat(32)
      const second = 'cd'.repeat(32)
      followsOf[seedPubkey] = [first.toUpperCase()]
      followsOf[first] = [second]

      expect(await service().getDistance(second)).to.equal(2)
    })

    describe('a seedPubkey the operator wrote in uppercase', () => {
      const lowercaseSeed = 'a'.repeat(64)
      const uppercaseSeed = lowercaseSeed.toUpperCase()

      beforeEach(() => {
        settings.wot!.seedPubkey = uppercaseSeed
      })

      it('is the seed under its lowercase form, at distance 0', async () => {
        followsOf[lowercaseSeed] = ['b'.repeat(64)]

        const wot = service()

        expect(await wot.getDistance(lowercaseSeed)).to.equal(0)
        expect(await wot.getDistance('b'.repeat(64))).to.equal(1)
      })

      it('does not enter the graph at distance 1 by following itself in uppercase', async () => {
        followsOf[lowercaseSeed] = [uppercaseSeed, 'b'.repeat(64)]

        const wot = service()
        await wot.getDistance('b'.repeat(64))

        expect((wot as any).distances.has(lowercaseSeed)).to.equal(false)
        expect((wot as any).distances.get('b'.repeat(64))).to.equal(1)
      })

      it('rebuilds when the seed publishes a new contact list', async () => {
        const wot = service()
        await wot.getDistance('b'.repeat(64))
        getSetMembersStub.resetHistory()

        await wot.updateFollowList(lowercaseSeed, ['c'.repeat(64)])
        await (wot as any).building

        expect(await wot.getDistance('c'.repeat(64))).to.equal(1)
      })
    })

    it('treats an invalid seedPubkey as an empty graph instead of throwing', async () => {
      settings.wot!.seedPubkey = 'not-a-valid-hex-pubkey'

      const distance = await service().getDistance('anyone')

      expect(distance).to.be.undefined
    })
  })

  describe('isTrusted', () => {
    it('is true for a pubkey within the trust graph', async () => {
      followsOf[seedPubkey] = ['direct-follow']
      expect(await service().isTrusted('direct-follow')).to.equal(true)
    })

    it('is false for a pubkey outside the trust graph', async () => {
      expect(await service().isTrusted('stranger')).to.equal(false)
    })
  })

  describe('updateFollowList', () => {
    it('does nothing when wot is disabled', async () => {
      settings.wot!.enabled = false
      await service().updateFollowList(seedPubkey, ['a'])
      expect(deleteKeyStub).not.to.have.been.called
    })

    it('clears and repopulates the pubkey follow set', async () => {
      await service().updateFollowList(seedPubkey, ['a', 'b'])
      expect(deleteKeyStub).to.have.been.calledOnceWithExactly(`wot:follows:${seedPubkey}`)
      expect(addToSetStub).to.have.been.calledOnceWithExactly(`wot:follows:${seedPubkey}`, ['a', 'b'])
    })

    it('stores the follows in lowercase and skips a p tag without a value', async () => {
      const followed = 'ab'.repeat(32)

      await service().updateFollowList(seedPubkey, [followed.toUpperCase(), undefined as any, ''])

      expect(addToSetStub).to.have.been.calledOnceWithExactly(`wot:follows:${seedPubkey}`, [followed])
    })

    it('keys the follow set of an uppercase pubkey by its lowercase form', async () => {
      const owner = 'ef'.repeat(32)

      await service().updateFollowList(owner.toUpperCase(), ['ab'.repeat(32)])

      expect(deleteKeyStub).to.have.been.calledOnceWithExactly(`wot:follows:${owner}`)
      expect(addToSetStub.firstCall.args[0]).to.equal(`wot:follows:${owner}`)
    })

    it('rebuilds when a contact list changes for an account the graph reached through an uppercase tag', async () => {
      const owner = 'ab'.repeat(32)
      followsOf[seedPubkey] = [owner.toUpperCase()]
      const wot = service()
      expect(await wot.getDistance(owner)).to.equal(1)
      getSetMembersStub.resetHistory()

      await wot.updateFollowList(owner, ['cd'.repeat(32)])
      await (wot as any).building

      expect(getSetMembersStub).to.have.been.called // the graph was rebuilt
      expect(await wot.getDistance('cd'.repeat(32))).to.equal(2)
    })

    it('does not call addToSet for an empty follow list', async () => {
      await service().updateFollowList(seedPubkey, [])
      expect(deleteKeyStub).to.have.been.calledOnce
      expect(addToSetStub).not.to.have.been.called
    })

    it('rebuilds the graph when the seed pubkey changes', async () => {
      const wot = service()
      await wot.getDistance('anyone') // triggers the first build, marks ready
      getSetMembersStub.resetHistory()

      await wot.updateFollowList(seedPubkey, ['a'])
      await (wot as any).building // the triggered rebuild is fire-and-forget; wait for it here

      expect(getSetMembersStub).to.have.been.called // rebuild re-read the graph
      expect(await wot.getDistance('a')).to.equal(1)
    })

    it('does not rebuild when an untracked pubkey changes', async () => {
      const wot = service()
      await wot.getDistance('anyone') // triggers the first build, marks ready
      getSetMembersStub.resetHistory()

      await wot.updateFollowList('unrelated-pubkey', ['x'])

      expect(getSetMembersStub).not.to.have.been.called
    })

    it('does not block on the triggered rebuild (fire-and-forget)', async () => {
      const wot = service()
      await wot.getDistance('anyone') // first build completes, ready=true

      let releaseRebuild: () => void = () => undefined
      getSetMembersStub.callsFake(async (key: string) => {
        const pubkey = key.replace('wot:follows:', '')
        if (pubkey === seedPubkey) {
          await new Promise<void>((resolve) => {
            releaseRebuild = resolve
          })
        }
        return followsOf[pubkey] ?? []
      })

      let updateFollowListResolved = false
      const updatePromise = wot.updateFollowList(seedPubkey, ['a']).then(() => {
        updateFollowListResolved = true
      })

      await updatePromise // only awaits the Redis writes, not the stuck rebuild
      expect(updateFollowListResolved).to.equal(true)

      releaseRebuild()
      await (wot as any).building
    })

    it('recovers after a rebuild failure instead of staying stuck on a rejected promise', async () => {
      findByFiltersStub.rejects(new Error('db unavailable'))

      const wot = service()
      await wot.getDistance('anyone') // build fails internally; caught, not thrown
      expect(wot.isReady()).to.equal(false)

      findByFiltersStub.resolves([]) // "recovery"
      await wot.getDistance('anyone') // must retry, not hang on the earlier failure
      expect(wot.isReady()).to.equal(true)
    })
  })

  describe('rebuild limits', () => {
    let logLines: Sinon.SinonStub

    const warnings = (): string[] =>
      logLines.args
        .map(([line]) => JSON.parse(String(line)))
        .filter((entry) => entry.level === pino.levels.values.warn && entry.scope?.endsWith(':wot-graph-service'))
        .map((entry) => entry.msg)

    // Every account follows three new ones, so the graph only ends where a limit or maxDepth ends it.
    const endlessGraph = () => {
      getSetMembersStub.callsFake(async (key: string) => {
        const pubkey = key.replace('wot:follows:', '')
        const name = pubkey === seedPubkey ? 'seed' : pubkey
        return [0, 1, 2].map((index) => `${name}/${index}`)
      })
    }

    beforeEach(() => {
      logLines = sandbox.stub((baseLogger as any)[pino.symbols.streamSym], 'write')
      settings.wot!.maxDepth = 8
    })

    it('stops at wot.maxFollowListReads, keeping the graph read up to it, and reports the limit', async () => {
      endlessGraph()
      settings.wot!.maxFollowListReads = 3
      const wot = service()

      expect(await wot.getDistance('seed/2')).to.equal(1)
      expect(await wot.getDistance('seed/1/2')).to.equal(2)
      expect(await wot.getDistance('seed/2/0')).to.be.undefined
      expect(await wot.getDistance('seed/0/0/0')).to.be.undefined
      expect(getSetMembersStub).to.have.callCount(3)
      expect(warnings()).to.have.lengthOf(1)
      expect(warnings()[0]).to.match(/^wot graph rebuild stopped at wot\.maxFollowListReads after 3 follow list reads/)
    })

    it('reports a list left unread in the last layer', async () => {
      endlessGraph()
      settings.wot!.maxDepth = 2
      settings.wot!.maxFollowListReads = 3

      expect(await service().getDistance('seed/2/0')).to.be.undefined
      expect(warnings()).to.have.lengthOf(1)
      expect(warnings()[0]).to.match(/stopped at wot\.maxFollowListReads/)
    })

    it('does not report a limit the rebuild did not need to pass', async () => {
      endlessGraph()
      settings.wot!.maxDepth = 2
      settings.wot!.maxFollowListReads = 4

      expect(await service().getDistance('seed/2/0')).to.equal(2)
      expect(warnings()).to.deep.equal([])
    })

    it('stops at wot.maxEdges', async () => {
      endlessGraph()
      settings.wot!.maxEdges = 5
      const wot = service()

      expect(await wot.getDistance('seed/0/1')).to.equal(2)
      expect(await wot.getDistance('seed/0/2')).to.be.undefined
      expect(await wot.getDistance('seed/1/0')).to.be.undefined
      expect(warnings()).to.have.lengthOf(1)
      // Three reads, not four: the batch is capped by the edge budget, so the
      // last layer of this walk asks for one list instead of a full window.
      expect(warnings()[0]).to.match(/stopped at wot\.maxEdges after 3 follow list reads and 5 follows/)
    })

    it('stops at wot.maxPubkeys', async () => {
      endlessGraph()
      settings.wot!.maxPubkeys = 4
      const wot = service()

      expect(await wot.getDistance('seed/0/0')).to.equal(2)
      expect(await wot.getDistance('seed/0/1')).to.be.undefined
      expect(warnings()).to.have.lengthOf(1)
      expect(warnings()[0]).to.match(/stopped at wot\.maxPubkeys after 4 follow list reads and 4 follows/)
    })

    it('only ever trusts fewer accounts when it stops early: votes it did not read are missing', async () => {
      settings.wot!.maxDepth = 2
      settings.wot!.minimumFollowers = 2
      settings.wot!.maxFollowListReads = 2
      followsOf[seedPubkey] = ['a', 'b']
      followsOf.a = ['x']
      followsOf.b = ['x']

      expect(await service().getDistance('x')).to.be.undefined
    })

    it('rebuilds when a limit changes', async () => {
      endlessGraph()
      settings.wot!.maxDepth = 2
      settings.wot!.maxFollowListReads = 1
      const wot = service()
      expect(await wot.getDistance('seed/0/0')).to.be.undefined

      settings.wot!.maxFollowListReads = 10
      expect(await wot.getDistance('seed/0/0')).to.equal(2)
    })

    it('uses the default for a limit that is not a positive integer', async () => {
      endlessGraph()
      settings.wot!.maxDepth = 2
      settings.wot!.maxEdges = 0
      settings.wot!.maxPubkeys = -1
      settings.wot!.maxFollowListReads = 1.5

      expect(await service().getDistance('seed/2/2')).to.equal(2)
      expect(warnings()).to.deep.equal([])
    })
  })

  describe('reading follow lists', () => {
    const hexKey = (index: number) => index.toString(16).padStart(64, '0')

    it('reads a layer in batches, with one database query per batch for the lists Redis does not have', async () => {
      const follows = Array.from({ length: WOT_FOLLOW_LIST_BATCH_SIZE + 50 }, (_, index) => hexKey(index))
      followsOf[seedPubkey] = follows
      let inFlight = 0
      let mostInFlight = 0
      getSetMembersStub.callsFake(async (key: string) => {
        inFlight++
        mostInFlight = Math.max(mostInFlight, inFlight)
        await new Promise((resolve) => setImmediate(resolve))
        inFlight--
        return followsOf[key.replace('wot:follows:', '')] ?? []
      })

      await service().getDistance('someone')

      expect(mostInFlight).to.equal(WOT_FOLLOW_LIST_BATCH_SIZE)
      expect(findByFiltersStub.args.map(([filters]) => filters)).to.deep.equal([
        [{ kinds: [3], authors: follows.slice(0, WOT_FOLLOW_LIST_BATCH_SIZE), limit: WOT_FOLLOW_LIST_BATCH_SIZE }],
        [{ kinds: [3], authors: follows.slice(WOT_FOLLOW_LIST_BATCH_SIZE), limit: 50 }],
      ])
    })

    it('caps a batch at the edge budget still available, rather than reading a full window', async () => {
      // A list is materialised whole, so a batch is read only as far as the
      // edge budget can still count: with two edges left of a twenty-edge
      // budget, layer two reads two lists, not the hundred a full window would
      // load before the walk stopped.
      const layer = Array.from({ length: 20 }, (_, index) => hexKey(index))
      followsOf[seedPubkey] = layer
      for (const [index, pubkey] of layer.entries()) {
        followsOf[pubkey] = Array.from({ length: 5 }, (_, offset) => hexKey(1000 + index * 5 + offset))
      }
      settings.wot!.maxEdges = 22

      await service().getDistance('someone')

      expect(getSetMembersStub.args.map(([key]) => key)).to.deep.equal([
        `wot:follows:${seedPubkey}`,
        `wot:follows:${hexKey(0)}`,
        `wot:follows:${hexKey(1)}`,
      ])
    })

    it('gives each author its own stored contact list, the newest one, and caches it under that author', async () => {
      const [alice, bob] = [hexKey(1), hexKey(2)]
      followsOf[seedPubkey] = [alice, bob]
      findByFiltersStub.resolves([
        dbEventWithFollows([['p', 'x']], bob),
        dbEventWithFollows([['p', 'y']], alice),
        dbEventWithFollows([['p', 'z']], alice),
      ])
      const wot = service()

      expect(await wot.getDistance('x')).to.equal(2)
      expect(await wot.getDistance('y')).to.equal(2)
      expect(await wot.getDistance('z')).to.be.undefined
      expect(addToSetStub).to.have.been.calledWithExactly(`wot:follows:${alice}`, ['y'])
      expect(addToSetStub).to.have.been.calledWithExactly(`wot:follows:${bob}`, ['x'])
    })

    it('asks the database only for 64-character hex keys, so a short p value is never read as a prefix', async () => {
      const upper = 'B'.repeat(64)
      followsOf[seedPubkey] = ['b', 'not-a-pubkey', upper]
      findByFiltersStub.resolves([dbEventWithFollows([['p', 'x']], upper.toLowerCase())])

      expect(await service().getDistance('x')).to.equal(2)
      expect(findByFiltersStub).to.have.been.calledOnceWithExactly([
        { kinds: [3], authors: [upper.toLowerCase()], limit: 1 },
      ])
    })
  })

  describe('invalidation across workers', () => {
    let clock: Sinon.SinonFakeTimers

    beforeEach(() => {
      clock = sandbox.useFakeTimers()
      followsOf[seedPubkey] = ['a']
      followsOf.a = ['x']
    })

    it('stops a worker that did not handle the contact list from granting a removed relationship', async () => {
      const handler = service()
      const peer = service() // another worker: its own graph, the same cache and database
      expect(await handler.getDistance('x')).to.equal(2)
      expect(await peer.getDistance('x')).to.equal(2)

      await handler.updateFollowList('a', ['y']) // a no longer follows x
      await clock.tickAsync(2000)
      await peer.getDistance('x') // sees the new token and starts its rebuild
      await clock.tickAsync(0)

      expect(await peer.getDistance('x')).to.be.undefined
      expect(await peer.getDistance('y')).to.equal(2)
    })

    it('publishes a token for every accepted contact list, whether or not this worker holds the pubkey', async () => {
      const wot = service()
      await wot.getDistance('x')
      expect(plainKeys[WOT_INVALIDATION_KEY]).to.equal(undefined)

      await wot.updateFollowList('stranger', ['x'])
      const first = plainKeys[WOT_INVALIDATION_KEY]
      expect(first).to.be.a('string').and.not.equal('')

      await wot.updateFollowList('a', ['y'])
      expect(plainKeys[WOT_INVALIDATION_KEY]).to.be.a('string').and.not.equal(first)
    })

    it('tells a built peer of a change received by a worker that has not built its graph', async () => {
      const peer = service()
      expect(await peer.getDistance('x')).to.equal(2)
      const handler = service() // has not built anything, so it does not hold `a`

      await handler.updateFollowList('a', ['y']) // a no longer follows x
      await clock.tickAsync(2000)
      await peer.getDistance('x') // sees the token and starts its rebuild
      await clock.tickAsync(0)

      expect(await peer.getDistance('x')).to.be.undefined
      expect(await peer.getDistance('y')).to.equal(2)
    })

    it("is not kept from a peer's change by an unrelated contact list it handles first", async () => {
      const worker = service()
      const peer = service()
      expect(await worker.getDistance('x')).to.equal(2)
      await peer.getDistance('x')

      await peer.updateFollowList('a', ['y']) // a no longer follows x
      await worker.updateFollowList('stranger', ['x']) // outside worker's graph, before it has checked the token
      await clock.tickAsync(2000)
      await worker.getDistance('x') // the token is still newer than its graph
      await clock.tickAsync(0)

      expect(await worker.getDistance('x')).to.be.undefined
      expect(await worker.getDistance('y')).to.equal(2)
    })

    it('asks again after a rebuild fails, without another contact list', async () => {
      const handler = service()
      const peer = service()
      await handler.getDistance('x')
      await peer.getDistance('x')
      await handler.updateFollowList('a', ['y'])
      await clock.tickAsync(2000)

      getSetMembersStub.rejects(new Error('cache unavailable'))
      await peer.getDistance('x') // sees the token; the rebuild it starts fails
      await clock.tickAsync(0)
      expect(await peer.getDistance('x')).to.equal(2) // still the old graph

      getSetMembersStub.callsFake(async (key: string) => followsOf[key.replace('wot:follows:', '')] ?? [])
      await clock.tickAsync(2000)
      await peer.getDistance('x') // the token is still newer than the graph, so it asks again
      await clock.tickAsync(0)

      expect(await peer.getDistance('x')).to.be.undefined
      expect(await peer.getDistance('y')).to.equal(2)
    })

    it('does not rebuild a worker again for a token it already acted on', async () => {
      const handler = service()
      const peer = service()
      await handler.getDistance('x')
      await peer.getDistance('x')
      await handler.updateFollowList('a', ['y'])
      await clock.tickAsync(2000)
      await peer.getDistance('x')
      await clock.tickAsync(0)
      getSetMembersStub.resetHistory()

      for (let second = 0; second < 10; second++) {
        await clock.tickAsync(1000)
        await peer.getDistance('y')
      }

      expect(getSetMembersStub).not.to.have.been.called
    })

    it('reads the token at most once per interval however many lookups arrive', async () => {
      const wot = service()
      await wot.getDistance('x')
      ;(cache.getKey as Sinon.SinonStub).resetHistory()

      for (let lookup = 0; lookup < 50; lookup++) {
        await wot.getDistance('x')
      }
      expect(cache.getKey).not.to.have.been.called

      await clock.tickAsync(1000)
      await wot.getDistance('x')
      expect(cache.getKey).to.have.been.calledOnce
    })

    it('keeps granting from its graph when the token cannot be read', async () => {
      const wot = service()
      expect(await wot.getDistance('x')).to.equal(2)
      ;(cache.getKey as Sinon.SinonStub).rejects(new Error('cache unavailable'))
      await clock.tickAsync(2000)

      expect(await wot.getDistance('x')).to.equal(2)
    })

    it('still answers when the token cannot be published', async () => {
      const wot = service()
      await wot.getDistance('x')
      ;(cache.setKey as Sinon.SinonStub).rejects(new Error('cache unavailable'))

      await expect(wot.updateFollowList('a', ['y'])).to.eventually.be.fulfilled
    })
  })

  describe('rebuilds triggered by contact lists', () => {
    const day = 24 * 60 * 60 * 1000
    let clock: Sinon.SinonFakeTimers

    const seedReads = () =>
      getSetMembersStub.getCalls().filter((call) => call.args[0] === `wot:follows:${seedPubkey}`).length

    beforeEach(() => {
      clock = sandbox.useFakeTimers()
      settings.wot!.minRebuildIntervalSeconds = 60
      followsOf[seedPubkey] = ['a']
    })

    it('starts at most one rebuild per interval however many contact lists arrive', async () => {
      const wot = service()
      await wot.getDistance('a')

      for (let second = 0; second < 300; second++) {
        await wot.updateFollowList('a', [`f${second}`])
        await clock.tickAsync(1000)
      }

      expect(seedReads()).to.equal(1 + 300 / 60)
      expect(await wot.getDistance('f299')).to.equal(2)
    })

    it('applies a contact list that lands during a rebuild one interval after that rebuild ends', async () => {
      followsOf[seedPubkey] = ['a', 'd']
      const wot = service()
      await wot.getDistance('a')
      await clock.tickAsync(60_000)

      let release!: () => void
      const gate = new Promise<void>((resolve) => {
        release = resolve
      })
      getSetMembersStub.callsFake(async (key: string) => {
        const pubkey = key.replace('wot:follows:', '')
        if (pubkey === 'd') {
          await gate
        }
        return followsOf[pubkey] ?? []
      })

      await wot.updateFollowList('a', ['b'])
      await clock.tickAsync(0)
      await wot.updateFollowList('a', ['c'])
      release()
      await clock.tickAsync(0)

      expect(await wot.getDistance('b')).to.equal(2)
      expect(await wot.getDistance('c')).to.be.undefined

      await clock.tickAsync(59_999)
      expect(await wot.getDistance('c')).to.be.undefined
      await clock.tickAsync(1)
      expect(await wot.getDistance('c')).to.equal(2)
    })

    it('lets a rebuild started for another reason serve a contact list that was waiting', async () => {
      const wot = service()
      await wot.getDistance('a')
      await wot.updateFollowList('a', ['b'])

      settings.wot!.maxDepth = 3
      expect(await wot.getDistance('b')).to.equal(2)
      expect(seedReads()).to.equal(2)

      await clock.tickAsync(60_000)
      expect(seedReads()).to.equal(2)
    })

    it('applies a changed interval from the next contact list', async () => {
      settings.wot!.minRebuildIntervalSeconds = 3600
      const wot = service()
      await wot.getDistance('a')
      await wot.updateFollowList('a', ['b'])

      settings.wot!.minRebuildIntervalSeconds = 60
      await clock.tickAsync(30_000)
      await wot.updateFollowList('a', ['c'])
      await clock.tickAsync(29_999)
      expect(seedReads()).to.equal(1)
      await clock.tickAsync(1)
      expect(seedReads()).to.equal(2)
    })

    it('waits out an interval longer than one timer can', async () => {
      settings.wot!.minRebuildIntervalSeconds = (30 * day) / 1000
      const wot = service()
      await wot.getDistance('a')
      await wot.updateFollowList('a', ['b'])

      await clock.tickAsync(30 * day - 1)
      expect(seedReads()).to.equal(1)
      await clock.tickAsync(1)
      expect(seedReads()).to.equal(2)
    })

    it('uses the default interval for a value that is not a non-negative integer', async () => {
      settings.wot!.minRebuildIntervalSeconds = -1
      const wot = service()
      await wot.getDistance('a')
      await wot.updateFollowList('a', ['b'])

      await clock.tickAsync(59_999)
      expect(seedReads()).to.equal(1)
      await clock.tickAsync(1)
      expect(seedReads()).to.equal(2)
    })
  })
})
