import { expect } from 'chai'
import Sinon from 'sinon'
import { CanonicalEvent, Event } from '../../../src/@types/event'
import { ALL_RELAYS, EventKinds, EventTags } from '../../../src/constants/base'
import {
  createSubscriptionMatcher,
  EventTagIndex,
  getEventExpiration,
  isContactListEvent,
  isDeleteEvent,
  isDirectMessageEvent,
  isDvmJobRequestEvent,
  isEphemeralEvent,
  isEventIdValid,
  isEventMatchingFilter,
  isEventSignatureValid,
  isExpiredEvent,
  isFileMessageEvent,
  isGiftWrapEvent,
  isMarmotGroupEvent,
  isParameterizedReplaceableEvent,
  isProtectedEvent,
  isReplaceableEvent,
  isRequestToVanishEvent,
  isSealEvent,
  isWelcomeRumorEvent,
  lowerBound,
  serializeEvent,
} from '../../../src/utils/event'

describe('NIP-01', () => {
  describe('serializeEvent', () => {
    it('returns serialized event given a Nostr event', () => {
      const event: Event = {
        pubkey: 'pubkey',
        created_at: 1000,
        kind: EventKinds.TEXT_NOTE,
        tags: [['tag name', 'tag content']],
        content: 'content',
      } as any

      const expected: CanonicalEvent = [
        0,
        'pubkey',
        1000,
        EventKinds.TEXT_NOTE,
        [['tag name', 'tag content']],
        'content',
      ]

      expect(serializeEvent(event)).to.eqls(expected)
    })
  })

  describe('isEventMatchingFilter', () => {
    let event: Event

    beforeEach(() => {
      event = {
        id: '6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648351380,
        kind: 1,
        tags: [
          ['p', '8355095016fddbe31fcf1453b26f613553e9758cf2263e190eac8fd96a3d3de9', 'wss://nostr-pub.wellorder.net'],
          ['e', '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96', 'wss://nostr-relay.untethr.me'],
        ],
        content: "I've set up mirroring between relays: https://i.imgur.com/HxCDipB.png",
        sig: 'b37adfed0e6398546d623536f9ddc92b95b7dc71927e1123266332659253ecd0ffa91ddf2c0a82a8426c5b363139d28534d6cac893b8a810149557a3f6d36768',
      }
    })

    it('returns true if filter is empty', () => {
      expect(isEventMatchingFilter({})(event)).to.be.true
    })

    describe('ids filter', () => {
      it('returns false if ids filter is empty', () => {
        expect(isEventMatchingFilter({ ids: [] })(event)).to.be.false
      })

      it('returns true if ids filter contains event id', () => {
        expect(isEventMatchingFilter({ ids: [event.id] })(event)).to.be.true
      })

      it('returns false if ids filter does not contains event id', () => {
        expect(isEventMatchingFilter({ ids: ['something else'] })(event)).to.be.false
      })

      it('returns true if ids with prefix matches event', () => {
        const event: Event = {
          id: '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96',
          tags: [],
        } as any
        const prefix = '7377fa81fc6c'

        expect(isEventMatchingFilter({ ids: [prefix] })(event)).to.be.true
      })

      it('returns false if ids with prefix does not matches event', () => {
        const event: Event = {
          id: '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96',
          tags: [],
        } as any
        const prefix = '001122'

        expect(isEventMatchingFilter({ ids: [prefix] })(event)).to.be.false
      })
    })

    describe('authors filter', () => {
      it('returns false if authors filter is empty', () => {
        expect(isEventMatchingFilter({ authors: [] })(event)).to.be.false
      })

      it('returns true if authors filter contains event id', () => {
        expect(isEventMatchingFilter({ authors: [event.pubkey] })(event)).to.be.true
      })

      it('returns false if authors filter does not contains event id', () => {
        expect(isEventMatchingFilter({ authors: ['something else'] })(event)).to.be.false
      })

      it('returns true if authors with prefix matches event', () => {
        const event: Event = {
          pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
          tags: [],
        } as any
        const prefix = '22e804d'

        expect(isEventMatchingFilter({ authors: [prefix] })(event)).to.be.true
      })

      it('returns false if authors with prefix does not matches event', () => {
        const event: Event = {
          pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
          tags: [],
        } as any
        const prefix = '001122'

        expect(isEventMatchingFilter({ authors: [prefix] })(event)).to.be.false
      })
    })

    describe('kinds filter', () => {
      it('returns false if kinds filter is empty', () => {
        expect(isEventMatchingFilter({ kinds: [] })(event)).to.be.false
      })

      it('returns true if kinds filter contains event id', () => {
        expect(isEventMatchingFilter({ kinds: [event.kind] })(event)).to.be.true
      })

      it('returns false if kinds filter does not contains event id', () => {
        expect(isEventMatchingFilter({ kinds: [666] })(event)).to.be.false
      })
    })

    describe('since filter', () => {
      it('returns true if since < event created at', () => {
        expect(isEventMatchingFilter({ since: event.created_at - 1 })(event)).to.be.true
      })

      it('returns true if since = event created at', () => {
        expect(isEventMatchingFilter({ since: event.created_at })(event)).to.be.true
      })

      it('returns false if since > event created at', () => {
        expect(isEventMatchingFilter({ since: event.created_at + 1 })(event)).to.be.false
      })
    })

    describe('until filter', () => {
      it('returns false if until < event created at', () => {
        expect(isEventMatchingFilter({ until: event.created_at - 1 })(event)).to.be.false
      })

      it('returns true if until = event created at', () => {
        expect(isEventMatchingFilter({ until: event.created_at })(event)).to.be.true
      })

      it('returns true if until > event created at', () => {
        expect(isEventMatchingFilter({ until: event.created_at + 1 })(event)).to.be.true
      })
    })

    describe('#e filter', () => {
      it('returns false if #e filter is empty', () => {
        expect(isEventMatchingFilter({ '#e': [] })(event)).to.be.false
      })

      it('returns true if #e filter contains e tag in event', () => {
        expect(isEventMatchingFilter({ '#e': [event.tags[1][1]] })(event)).to.be.true
      })

      it('returns false if #e filter does not contain tag in event', () => {
        expect(isEventMatchingFilter({ '#e': ['something else'] })(event)).to.be.false
      })
    })

    describe('#p filter', () => {
      it('returns false if #p filter is empty', () => {
        expect(isEventMatchingFilter({ '#p': [] })(event)).to.be.false
      })

      it('returns true if #p filter contains p tag in event', () => {
        expect(isEventMatchingFilter({ '#p': [event.tags[0][1]] })(event)).to.be.true
      })

      it('returns false if #p filter does not contain tag in event', () => {
        expect(isEventMatchingFilter({ '#p': ['something else'] })(event)).to.be.false
      })
    })
  })

  describe('NIP-50: search filter', () => {
    let event: Event

    beforeEach(() => {
      event = {
        id: '6b3cdd0302ded8068ad3f0269c74423ca4fee460f800f3d90103b63f14400407',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648351380,
        kind: 1,
        tags: [],
        content: 'Bitcoin and Lightning Network are revolutionizing payments',
        sig: 'b37adfed0e6398546d623536f9ddc92b95b7dc71927e1123266332659253ecd0ffa91ddf2c0a82a8426c5b363139d28534d6cac893b8a810149557a3f6d36768',
      }
    })

    it('returns true if search matches single term in content', () => {
      expect(isEventMatchingFilter({ search: 'bitcoin' })(event)).to.be.true
    })

    it('returns true if search matches multiple terms in content', () => {
      expect(isEventMatchingFilter({ search: 'bitcoin lightning' })(event)).to.be.true
    })

    it('returns false if search term is not in content', () => {
      expect(isEventMatchingFilter({ search: 'ethereum' })(event)).to.be.false
    })

    it('returns false if one of multiple search terms is missing', () => {
      expect(isEventMatchingFilter({ search: 'bitcoin ethereum' })(event)).to.be.false
    })

    it('is case-insensitive', () => {
      expect(isEventMatchingFilter({ search: 'BITCOIN' })(event)).to.be.true
    })

    it('returns true if search is undefined', () => {
      expect(isEventMatchingFilter({})(event)).to.be.true
    })

    it('returns true if search is an empty string', () => {
      expect(isEventMatchingFilter({ search: '' })(event)).to.be.true
    })

    it('returns false if search is whitespace-only', () => {
      expect(isEventMatchingFilter({ search: '   ' })(event)).to.be.false
    })

    it('combines with other filters', () => {
      expect(isEventMatchingFilter({ search: 'bitcoin', kinds: [1] })(event)).to.be.true
      expect(isEventMatchingFilter({ search: 'bitcoin', kinds: [2] })(event)).to.be.false
    })
  })

  describe('isEventSignatureValid', () => {
    let event: Event

    beforeEach(() => {
      event = {
        id: 'b1601d26958e6508b7b9df0af609c652346c09392b6534d93aead9819a51b4ef',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648339664,
        kind: 1,
        tags: [],
        content: 'learning terraform rn!',
        sig: 'ec8b2bc640c8c7e92fbc0e0a6f539da2635068a99809186f15106174d727456132977c78f3371d0ab01c108173df75750f33d8e04c4d7980bbb3fb70ba1e3848',
      }
    })

    it('resolves with true if event has a valid signature', async () => {
      expect(await isEventSignatureValid(event)).to.be.true
    })

    it('resolves with false if event has a valid signature', async () => {
      event.id = '1234567890123456789012345678901234567890123456789012345678901234'

      expect(await isEventSignatureValid(event)).to.be.false
    })
  })

  describe('isEventIdValid', () => {
    let event: Event

    beforeEach(() => {
      event = {
        id: 'b1601d26958e6508b7b9df0af609c652346c09392b6534d93aead9819a51b4ef',
        pubkey: '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793',
        created_at: 1648339664,
        kind: 1,
        tags: [],
        content: 'learning terraform rn!',
        sig: 'ec8b2bc640c8c7e92fbc0e0a6f539da2635068a99809186f15106174d727456132977c78f3371d0ab01c108173df75750f33d8e04c4d7980bbb3fb70ba1e3848',
      }
    })

    it('resolves with true if event id is valid', async () => {
      expect(await isEventIdValid(event)).to.be.true
    })

    it('resolves with false if event id is not valid', async () => {
      event.content = 'changed'
      expect(await isEventIdValid(event)).to.be.false
    })
  })
})

describe('NIP-12', () => {
  let event: Event

  describe('#d filter', () => {
    beforeEach(() => {
      event = {
        id: 'cf8de9db67a1d7203512d1d81e6190f5e53abfdc0ac90275f67172b65a5b09a0',
        pubkey: 'e8b487c079b0f67c695ae6c4c2552a47f38adfa2533cc5926bd2c102942fdcb7',
        created_at: 1645030752,
        kind: EventKinds.PARAMETERIZED_REPLACEABLE_FIRST,
        tags: [['d', '']],
        content: 'empty d tag',
        sig: '53d12018d036092794366283eca36df4e0cabd014b6e91bbf684c8bb9bbbe9dedafa77b6b928587e11e05e036227598dded8713e8da17d55076e12242b361542',
      }
    })

    it('returns true if #d filter contains an empty tag value in the event', () => {
      expect(isEventMatchingFilter({ '#d': [''] })(event)).to.be.true
    })
  })

  describe('#r filter', () => {
    beforeEach(() => {
      event = {
        id: 'cf8de9db67a1d7203512d1d81e6190f5e53abfdc0ac90275f67172b65a5b09a0',
        pubkey: 'e8b487c079b0f67c695ae6c4c2552a47f38adfa2533cc5926bd2c102942fdcb7',
        created_at: 1645030752,
        kind: 1,
        tags: [['r', 'https://fiatjaf.com']],
        content: 'r',
        sig: '53d12018d036092794366283eca36df4e0cabd014b6e91bbf684c8bb9bbbe9dedafa77b6b928587e11e05e036227598dded8713e8da17d55076e12242b361542',
      }
    })

    it('returns false if #r filter is empty', () => {
      expect(isEventMatchingFilter({ '#r': [] })(event)).to.be.false
    })

    it('returns true if #r filter contains p tag in event', () => {
      expect(isEventMatchingFilter({ '#r': [event.tags[0][1]] })(event)).to.be.true
    })

    it('returns false if #r filter does not contain tag in event', () => {
      expect(isEventMatchingFilter({ '#r': ['something else'] })(event)).to.be.false
    })
  })

  describe('#g filter', () => {
    beforeEach(() => {
      event = {
        id: 'cf8de9db67a1d7203512d1d81e6190f5e53abfdc0ac90275f67172b65a5b09a0',
        pubkey: 'e8b487c079b0f67c695ae6c4c2552a47f38adfa2533cc5926bd2c102942fdcb7',
        created_at: 1645030752,
        kind: 1,
        tags: [['g', 'u4pruydqqvj']],
        content: 'g',
        sig: '53d12018d036092794366283eca36df4e0cabd014b6e91bbf684c8bb9bbbe9dedafa77b6b928587e11e05e036227598dded8713e8da17d55076e12242b361542',
      }
    })

    it('returns true if #g filter contains a matching geohash prefix wildcard', () => {
      expect(isEventMatchingFilter({ '#g': ['u4pruyd*'] })(event)).to.be.true
    })

    it('returns false if #g filter contains a non-matching geohash prefix wildcard', () => {
      expect(isEventMatchingFilter({ '#g': ['u4pruz*'] })(event)).to.be.false
    })

    it('keeps #g filter exact when criterion has no wildcard', () => {
      expect(isEventMatchingFilter({ '#g': ['u4pruyd'] })(event)).to.be.false
      expect(isEventMatchingFilter({ '#g': ['u4pruydqqvj'] })(event)).to.be.true
    })
  })

  describe('generic tag criteria', () => {
    const hex = (value: number) => value.toString(16).padStart(64, '0')
    const withTags = (tags: string[][]): Event =>
      ({
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        created_at: 1,
        kind: 1,
        tags,
        content: '',
        sig: 'c'.repeat(128),
      }) as Event
    const range = (from: number, count: number) => Array.from({ length: count }, (_, index) => hex(from + index))

    const countProbes = (match: () => boolean) => {
      const sort = Sinon.spy(Array.prototype, 'sort')
      const has = Sinon.spy(Set.prototype, 'has')
      const startsWith = Sinon.spy(String.prototype, 'startsWith')
      sort.resetHistory()
      try {
        const matched = match()
        return { matched, has: has.callCount, startsWith: startsWith.callCount, sort: sort.callCount }
      } finally {
        sort.restore()
        has.restore()
        startsWith.restore()
      }
    }

    const countReads = (tag: string[], onRead: () => void): string[] =>
      new Proxy(tag, {
        get(target, property, receiver) {
          if (property === '0' || property === '1') {
            onRead()
          }
          return Reflect.get(target, property, receiver)
        },
      })

    it('probes the smaller of the event values and the filter values', () => {
      const fewerCriteria = withTags(range(0, 300).map((value) => ['p', value]))
      expect(countProbes(() => isEventMatchingFilter({ '#p': range(1_000, 100) })(fewerCriteria))).to.deep.equal({
        matched: false,
        has: 100,
        startsWith: 0,
        sort: 0,
      })

      const fewerTags = withTags(range(0, 100).map((value) => ['p', value]))
      expect(countProbes(() => isEventMatchingFilter({ '#p': range(1_000, 300) })(fewerTags))).to.deep.equal({
        matched: false,
        has: 100,
        startsWith: 0,
        sort: 0,
      })
    })

    it('rejects an event against 10,000 criteria with at most 10,000 probes', () => {
      const event = withTags(range(0, 10_000).map((value) => ['p', value]))

      expect(countProbes(() => isEventMatchingFilter({ '#p': range(20_000, 10_000) })(event))).to.deep.equal({
        matched: false,
        has: 10_000,
        startsWith: 0,
        sort: 0,
      })
    })

    it('sorts the #g values once and compares each prefix once', () => {
      // Each odd prefix sorts right before an even geohash it does not start.
      const event = withTags(Array.from({ length: 300 }, (_, index) => ['g', `${100_000 + 2 * index}`]))
      const tagIndex = new EventTagIndex(event.tags)
      const prefixes = Array.from({ length: 100 }, (_, index) => `${100_001 + 2 * index}*`)
      const matches = createSubscriptionMatcher([{ '#g': prefixes }])

      expect(countProbes(() => matches(event, tagIndex))).to.deep.include({ matched: false, startsWith: 100, sort: 1 })
      expect(countProbes(() => matches(event, tagIndex))).to.deep.include({ matched: false, startsWith: 100, sort: 0 })
    })

    it('finds the first value not below a target in a logarithmic number of reads', () => {
      const values = Array.from({ length: 1_024 }, (_, index) => `${100_000 + index}`)
      let reads = 0
      const sorted = new Proxy(values, {
        get(target, property, receiver) {
          if (typeof property === 'string' && /^\d+$/.test(property)) {
            reads++
          }
          return Reflect.get(target, property, receiver)
        },
      })

      expect(lowerBound(sorted, '100500')).to.equal(500)
      expect(reads).to.be.at.most(11)
      expect(lowerBound(values, '0')).to.equal(0)
      expect(lowerBound(values, '100500x')).to.equal(501)
      expect(lowerBound(values, 'z')).to.equal(1_024)
    })

    it('reads the tags once for every filter sharing the index', () => {
      let reads = 0
      const event = withTags(range(0, 100).map((value) => countReads(['p', value], () => reads++)))
      const matches = createSubscriptionMatcher(range(1_000, 50).map((value) => ({ '#p': [value] })))

      expect(matches(event)).to.be.false
      expect(reads).to.equal(200)
    })

    it('reads changed tags on the next call', () => {
      const event = withTags([['p', hex(1)]])
      const isMatch = isEventMatchingFilter({ '#p': [hex(2)] })
      const matches = createSubscriptionMatcher([{ '#p': [hex(2)] }])

      expect(isMatch(event)).to.be.false
      expect(matches(event)).to.be.false
      event.tags[0][1] = hex(2)
      expect(isMatch(event)).to.be.true
      expect(matches(event)).to.be.true
    })

    it('skips a tag without a value', () => {
      expect(isEventMatchingFilter({ '#g': ['u4*'] })(withTags([['g']]))).to.be.false
      expect(isEventMatchingFilter({ '#g': ['u4*'] })(withTags([['g'], ['g', 'u4pruydqqvj']]))).to.be.true
      expect(isEventMatchingFilter({ '#t': ['nostr'] })(withTags([['t'], ['t', 'nostr']]))).to.be.true
    })

    it('skips malformed tag entries', () => {
      const event = withTags([{}, 5, null, [{ toString: null }, hex(1)], ['p', hex(1)]] as unknown as string[][])

      expect(isEventMatchingFilter({ '#p': [hex(1)] })(event)).to.be.true
      expect(isEventMatchingFilter({ '#p': [hex(1)] })({ ...event, tags: null as unknown as Event['tags'] })).to.be
        .false
    })

    it('indexes only single-letter tags that have a value', () => {
      const isMatch = isEventMatchingFilter({ '#p': [hex(1)] })
      const event = withTags([['p', hex(1)], ['pp', hex(1)], ['client', 'nostream'], ['t']])
      const set = Sinon.spy(Map.prototype, 'set')
      let buckets: number
      try {
        expect(isMatch(event)).to.be.true
        buckets = set.callCount
      } finally {
        set.restore()
      }

      expect(buckets).to.equal(1)
    })

    it('needs a value in common for every tag name in the filter', () => {
      const isMatch = isEventMatchingFilter({ '#e': [hex(1), hex(2)], '#p': [hex(3)] })

      expect(
        isMatch(
          withTags([
            ['e', hex(2)],
            ['p', hex(3)],
          ]),
        ),
      ).to.be.true
      expect(isMatch(withTags([['e', hex(2)]]))).to.be.false
      expect(
        isMatch(
          withTags([
            ['e', hex(4)],
            ['p', hex(3)],
          ]),
        ),
      ).to.be.false
    })

    it('matches only the first value of a tag, under its own case-sensitive name', () => {
      const event = withTags([
        ['p', hex(1), hex(2)],
        ['e', hex(3)],
        ['P', hex(4)],
        ['pp', hex(5)],
      ])

      expect(isEventMatchingFilter({ '#p': [hex(1)] })(event)).to.be.true
      expect(isEventMatchingFilter({ '#p': [hex(2)] })(event)).to.be.false
      expect(isEventMatchingFilter({ '#p': [hex(3)] })(event)).to.be.false
      expect(isEventMatchingFilter({ '#p': [hex(4)] })(event)).to.be.false
      expect(isEventMatchingFilter({ '#P': [hex(4)] })(event)).to.be.true
      expect(isEventMatchingFilter({ '#p': [hex(5)] })(event)).to.be.false
    })

    it('treats a trailing * as a prefix only in #g', () => {
      expect(isEventMatchingFilter({ '#t': ['bit*'] })(withTags([['t', 'bitcoin']]))).to.be.false
      expect(isEventMatchingFilter({ '#t': ['bit*'] })(withTags([['t', 'bit*']]))).to.be.true
    })

    it('matches #g prefixes against every geohash of the event', () => {
      const event = withTags([
        ['g', 'u4pruydqqvj'],
        ['g', 'ezs42'],
        ['g', 'u4b'],
      ])
      const matches = (criteria: string[]) => isEventMatchingFilter({ '#g': criteria })(event)

      expect(matches(['u4pruydqqvj*'])).to.be.true
      expect(matches(['u4p*'])).to.be.true
      expect(matches(['e*', 'ez*'])).to.be.true
      expect(matches(['ezs42', 'zzz*'])).to.be.true
      expect(matches(['ezs42x*'])).to.be.false
      expect(matches(['u4c*', 'ezs43*', 'u4pruydqqvk'])).to.be.false
      expect(matches(['0*'])).to.be.false
      expect(matches(['zzz*'])).to.be.false
    })
  })
})

describe('NIP-02', () => {
  describe('isContactListEvent', () => {
    it('returns true if event is a contact list', () => {
      expect(isContactListEvent({ kind: EventKinds.CONTACT_LIST } as any)).to.be.true
    })

    it('returns false if event is not a contact list', () => {
      expect(isContactListEvent({ kind: EventKinds.SET_METADATA } as any)).to.be.false
    })
  })
})

describe('NIP-16', () => {
  describe('isReplaceableEvent', () => {
    it('returns true if event is replaceable', () => {
      expect(isReplaceableEvent({ kind: EventKinds.REPLACEABLE_FIRST } as any)).to.be.true
    })

    it('returns true if event is set_metadata', () => {
      expect(isReplaceableEvent({ kind: EventKinds.SET_METADATA } as any)).to.be.true
    })

    it('returns true if event is contact_list', () => {
      expect(isReplaceableEvent({ kind: EventKinds.CONTACT_LIST } as any)).to.be.true
    })

    it('returns false if event is not replaceable', () => {
      expect(isReplaceableEvent({ kind: EventKinds.REPLACEABLE_LAST + 1 } as any)).to.be.false
    })
  })

  describe('isEphemeralEvent', () => {
    it('returns true if event is replaceable', () => {
      expect(isEphemeralEvent({ kind: 20000 } as any)).to.be.true
    })

    it('returns false if event is not replaceable', () => {
      expect(isEphemeralEvent({ kind: 30000 } as any)).to.be.false
    })
  })

  describe('isDvmJobRequestEvent', () => {
    it('returns true for the first kind in the DVM job request range (5000)', () => {
      expect(isDvmJobRequestEvent({ kind: 5000 } as any)).to.be.true
    })

    it('returns true for the last kind in the DVM job request range (5999)', () => {
      expect(isDvmJobRequestEvent({ kind: 5999 } as any)).to.be.true
    })

    it('returns false for a kind below the DVM job request range', () => {
      expect(isDvmJobRequestEvent({ kind: 4999 } as any)).to.be.false
    })

    it('returns false for a kind above the DVM job request range', () => {
      expect(isDvmJobRequestEvent({ kind: 6000 } as any)).to.be.false
    })
  })
})

describe('NIP-17', () => {
  describe('isGiftWrapEvent', () => {
    it('returns true for kind 1059', () => {
      expect(isGiftWrapEvent({ kind: EventKinds.GIFT_WRAP } as any)).to.be.true
    })

    it('returns false for any other kind', () => {
      expect(isGiftWrapEvent({ kind: EventKinds.TEXT_NOTE } as any)).to.be.false
      expect(isGiftWrapEvent({ kind: EventKinds.SEAL } as any)).to.be.false
      expect(isGiftWrapEvent({ kind: EventKinds.DIRECT_MESSAGE } as any)).to.be.false
    })
  })

  describe('isSealEvent', () => {
    it('returns true for kind 13', () => {
      expect(isSealEvent({ kind: EventKinds.SEAL } as any)).to.be.true
    })

    it('returns false for any other kind', () => {
      expect(isSealEvent({ kind: EventKinds.TEXT_NOTE } as any)).to.be.false
      expect(isSealEvent({ kind: EventKinds.GIFT_WRAP } as any)).to.be.false
      expect(isSealEvent({ kind: EventKinds.DIRECT_MESSAGE } as any)).to.be.false
    })
  })

  describe('isDirectMessageEvent', () => {
    it('returns true for kind 14', () => {
      expect(isDirectMessageEvent({ kind: EventKinds.DIRECT_MESSAGE } as any)).to.be.true
    })

    it('returns false for kind 4 (legacy NIP-04 DM)', () => {
      expect(isDirectMessageEvent({ kind: EventKinds.ENCRYPTED_DIRECT_MESSAGE } as any)).to.be.false
    })

    it('returns false for any other kind', () => {
      expect(isDirectMessageEvent({ kind: EventKinds.TEXT_NOTE } as any)).to.be.false
      expect(isDirectMessageEvent({ kind: EventKinds.GIFT_WRAP } as any)).to.be.false
      expect(isDirectMessageEvent({ kind: EventKinds.SEAL } as any)).to.be.false
    })
  })

  describe('isFileMessageEvent', () => {
    it('returns true for kind 15', () => {
      expect(isFileMessageEvent({ kind: EventKinds.FILE_MESSAGE } as any)).to.be.true
    })

    it('returns false for any other kind', () => {
      expect(isFileMessageEvent({ kind: EventKinds.TEXT_NOTE } as any)).to.be.false
      expect(isFileMessageEvent({ kind: EventKinds.DIRECT_MESSAGE } as any)).to.be.false
      expect(isFileMessageEvent({ kind: EventKinds.GIFT_WRAP } as any)).to.be.false
    })
  })
})

describe('Marmot Protocol', () => {
  describe('isWelcomeRumorEvent', () => {
    it('returns true for kind 444', () => {
      expect(isWelcomeRumorEvent({ kind: EventKinds.MARMOT_WELCOME_RUMOR } as any)).to.be.true
    })

    it('returns false for kind 445 (group event)', () => {
      expect(isWelcomeRumorEvent({ kind: EventKinds.MARMOT_GROUP_EVENT } as any)).to.be.false
    })

    it('returns false for kind 1059 (gift wrap)', () => {
      expect(isWelcomeRumorEvent({ kind: EventKinds.GIFT_WRAP } as any)).to.be.false
    })

    it('returns false for any unrelated kind', () => {
      expect(isWelcomeRumorEvent({ kind: EventKinds.TEXT_NOTE } as any)).to.be.false
    })
  })

  describe('isMarmotGroupEvent', () => {
    it('returns true for kind 445', () => {
      expect(isMarmotGroupEvent({ kind: EventKinds.MARMOT_GROUP_EVENT } as any)).to.be.true
    })

    it('returns false for kind 444 (welcome rumor)', () => {
      expect(isMarmotGroupEvent({ kind: EventKinds.MARMOT_WELCOME_RUMOR } as any)).to.be.false
    })

    it('returns false for kind 443 (legacy key package)', () => {
      expect(isMarmotGroupEvent({ kind: EventKinds.MARMOT_KEY_PACKAGE_LEGACY } as any)).to.be.false
    })

    it('returns false for any unrelated kind', () => {
      expect(isMarmotGroupEvent({ kind: EventKinds.TEXT_NOTE } as any)).to.be.false
      expect(isMarmotGroupEvent({ kind: EventKinds.GIFT_WRAP } as any)).to.be.false
    })
  })
})

// describe('NIP-27', () => {
//   describe('isEventMatchingFilter', () => {
//     describe('#m filter', () => {
//       let event: Event
//       beforeEach(() => {
//         event = {
//           tags: [
//             [
//               'm',
//               'group',
//             ],
//           ],
//         } as any
//       })

//       it('returns true given non-multicast event and there is no #m filter', () => {
//         event.tags = []
//         expect(isEventMatchingFilter({})(event)).to.be.true
//       })

//       it('returns true given multicast event and contained in #m filter', () => {
//         expect(isEventMatchingFilter({ '#m': ['group'] })(event)).to.be.true
//       })

//       it('returns true given multicast event and contained second in #m filter', () => {
//         expect(isEventMatchingFilter({ '#m': ['some group', 'group'] })(event)).to.be.true
//       })

//       it('returns false given multicast event and not contained in #m filter', () => {
//         expect(isEventMatchingFilter({ '#m': ['other group'] })(event)).to.be.false
//       })

//       it('returns false if given multicast event and there is no #m filter', () => {
//         expect(isEventMatchingFilter({})(event)).to.be.false
//       })

//       it('returns false if given multicast event and #m filter is empty', () => {
//         expect(isEventMatchingFilter({ '#m': [] })(event)).to.be.false
//       })

//       it('returns false given non-multicast event and filter contains some group', () => {
//         event.tags = []
//         expect(isEventMatchingFilter({ '#m': ['group'] })(event)).to.be.false
//       })

//       it('returns false given non-multicast event and filter is empty', () => {
//         event.tags = []
//         expect(isEventMatchingFilter({ '#m': [] })(event)).to.be.false
//       })
//     })
//   })
// })

describe('NIP-09', () => {
  describe('isDeleteEvent', () => {
    it('returns true if event is kind 5', () => {
      const event: Event = {
        kind: 5,
      } as any
      expect(isDeleteEvent(event)).to.be.true
    })

    it('returns false if event is not kind 5', () => {
      const event: Event = {
        kind: 5 * 100000,
      } as any
      expect(isDeleteEvent(event)).to.be.false
    })
  })
})

describe('NIP-62', () => {
  describe('isRequestToVanishEvent', () => {
    it('returns true if event is kind 62', () => {
      const event: Event = {
        kind: 62,
      } as any
      expect(isRequestToVanishEvent(event)).to.be.true
    })

    it('returns false if event is not kind 62', () => {
      const event: Event = {
        kind: 1,
      } as any
      expect(isRequestToVanishEvent(event)).to.be.false
    })

    it('returns true when event contains the relay URL', () => {
      const event: Event = {
        kind: 62,
        tags: [[EventTags.Relay, 'relay_url']],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.true
    })

    it('returns true when event contains ALL_RELAYS', () => {
      const event: Event = {
        kind: 62,
        tags: [[EventTags.Relay, ALL_RELAYS]],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.true
    })

    it('returns false when relay tag does not match', () => {
      const event: Event = {
        kind: 62,
        tags: [[EventTags.Relay, 'other_relay_url']],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.false
    })

    it('returns false when there are no relay tags', () => {
      const event: Event = {
        kind: 62,
        tags: [],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.false
    })

    it('returns true when any of several relay tags targets this relay', () => {
      const event: Event = {
        kind: 62,
        tags: [
          [EventTags.Relay, 'other_relay_url'],
          [EventTags.Relay, 'relay_url'],
        ],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.true
    })

    it('returns true when any of several relay tags is ALL_RELAYS', () => {
      const event: Event = {
        kind: 62,
        tags: [
          [EventTags.Relay, 'other_relay_url'],
          [EventTags.Relay, ALL_RELAYS],
        ],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.true
    })

    it('returns false when relay URL is provided for non-kind-62 event', () => {
      const event: Event = {
        kind: 1,
        tags: [[EventTags.Relay, 'relay_url']],
      } as any
      expect(isRequestToVanishEvent(event, 'relay_url')).to.be.false
    })
  })
})

describe('NIP-33', () => {
  describe('isParameterizedReplaceableEvent', () => {
    it('returns true if event is a parameterized replaceable event', () => {
      expect(isParameterizedReplaceableEvent({ kind: 30000 } as any)).to.be.true
    })

    it('returns false if event is a parameterized replaceable event', () => {
      expect(isParameterizedReplaceableEvent({ kind: 40000 } as any)).to.be.false
    })
  })
})
describe('NIP-40', () => {
  let event: Event
  beforeEach(() => {
    event = {
      id: 'a080fd288b60ac2225ff2e2d815291bd730911e583e177302cc949a15dc2b2dc',
      pubkey: '62903b1ff41559daf9ee98ef1ae67cc52f301bb5ce26d14baba3052f649c3f49',
      created_at: 1660896109,
      kind: 1,
      tags: [
        [
          'delegation',
          '86f0689bd48dcd19c67a19d994f938ee34f251d8c39976290955ff585f2db42e',
          'kind=1&created_at>1640995200',
          'c33c88ba78ec3c760e49db591ac5f7b129e3887c8af7729795e85a0588007e5ac89b46549232d8f918eefd73e726cb450135314bfda419c030d0b6affe401ec1',
        ],
      ],
      content: 'Hello world',
      sig: 'cd4a3cd20dc61dcbc98324de561a07fd23b3d9702115920c0814b5fb822cc5b7c5bcdaf3fa326d24ed50c5b9c8214d66c75bae34e3a84c25e4d122afccb66eb6',
    }
  })

  describe('getEventExpiration', () => {
    it('returns true if expiration is a safe integer', () => {
      event.tags = [['expiration', '160000000']]
      expect(getEventExpiration(event)).to.equal(160000000)
    })

    it('returns false if event does not have expiration tag', () => {
      event.tags = []
      expect(getEventExpiration(event)).to.be.undefined
    })

    it('returns false if expiration is unsafe integer', () => {
      event.tags = [['expiration', '160000000000000000000']]
      expect(getEventExpiration(event)).to.be.undefined
    })

    it('returns false if expiration is malformed data', () => {
      event.tags = [['expiration', 'a']]
      expect(getEventExpiration(event)).to.be.undefined
    })

    it('returns false if expiration is 0', () => {
      event.tags = [['expiration', '0']]
      expect(getEventExpiration(event)).to.be.undefined
    })

    it('returns false if expiration exceeds the Postgres int4 column max', () => {
      event.tags = [['expiration', '10000000000']]
      expect(getEventExpiration(event)).to.be.undefined
    })

    it('returns false if expiration is the maximum representable Unix seconds timestamp', () => {
      event.tags = [['expiration', '253402300799']]
      expect(getEventExpiration(event)).to.be.undefined
    })

    it('returns true if expiration is the maximum value the expires_at column can store', () => {
      event.tags = [['expiration', '2147483647']]
      expect(getEventExpiration(event)).to.equal(2147483647)
    })

    it('returns false if expiration looks like a millisecond-scale timestamp', () => {
      event.tags = [['expiration', '1700000000000']]
      expect(getEventExpiration(event)).to.be.undefined
    })
  })

  describe('isExpiredEvent', () => {
    it('returns false if event does not have tags', () => {
      event.tags = []
      expect(isExpiredEvent(event)).to.equal(false)
    })

    it('returns false if event does not have expiration tags', () => {
      expect(isExpiredEvent(event)).to.equal(false)
    })

    it('returns true if event is expired', () => {
      event.tags = [['expiration', '100000']]
      expect(isExpiredEvent(event)).to.equal(true)
    })
  })
})

describe('NIP-70', () => {
  describe('isProtectedEvent', () => {
    it('returns true if event has a ["-"] tag', () => {
      const event: Event = {
        tags: [['-']],
      } as any
      expect(isProtectedEvent(event)).to.be.true
    })

    it('returns true if protected tag has extra values', () => {
      const event: Event = {
        tags: [['-', 'some-reason']],
      } as any
      expect(isProtectedEvent(event)).to.be.true
    })

    it('returns false if event has no tags', () => {
      const event: Event = {
        tags: [],
      } as any
      expect(isProtectedEvent(event)).to.be.false
    })

    it('returns false if event has unrelated tags', () => {
      const event: Event = {
        tags: [
          ['e', '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96'],
          ['p', '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793'],
        ],
      } as any
      expect(isProtectedEvent(event)).to.be.false
    })

    it('returns false if "-" appears as a tag value, not a tag name', () => {
      const event: Event = {
        tags: [['e', '-']],
      } as any
      expect(isProtectedEvent(event)).to.be.false
    })

    it('returns true when protected tag is among other tags', () => {
      const event: Event = {
        tags: [
          ['e', '7377fa81fc6c7ae7f7f4ef8938d4a603f7bf98183b35ab128235cc92d4bebf96'],
          ['-'],
          ['p', '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793'],
        ],
      } as any
      expect(isProtectedEvent(event)).to.be.true
    })
  })
})
