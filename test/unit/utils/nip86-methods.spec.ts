import { expect } from 'chai'

import { AdminModerationLimits } from '../../../src/utils/admin-moderation'
import {
  EVENT_METHODS,
  InvalidParams,
  IP_METHODS,
  KIND_CHANGES,
  KIND_LISTS,
  NIP86_SUPPORTED_METHODS,
  PUBKEY_CHANGES,
  PUBKEY_LISTS,
  readIp,
  readKind,
  readEventId,
  readPubkey,
  readRelayInformation,
  RELAY_INFORMATION_FIELDS,
} from '../../../src/utils/nip86-methods'

const A = 'a'.repeat(64)
const B = 'b'.repeat(64)

describe('NIP-86 methods', () => {
  describe('PUBKEY_CHANGES', () => {
    it('bans a pubkey and takes it off the allow list', () => {
      expect(PUBKEY_CHANGES.banpubkey({ blacklist: [B], whitelist: [A, B] }, A)).to.deep.equal({
        blacklist: [B, A],
        whitelist: [B],
      })
    })

    it('allows a pubkey and takes it off the ban list', () => {
      expect(PUBKEY_CHANGES.allowpubkey({ blacklist: [A, B], whitelist: [] }, A)).to.deep.equal({
        blacklist: [B],
        whitelist: [A],
      })
    })

    it('does not put an unbanned or an unallowed pubkey on the other list', () => {
      expect(PUBKEY_CHANGES.unbanpubkey({ blacklist: [A], whitelist: [] }, A)).to.deep.equal({
        blacklist: [],
        whitelist: [],
      })
      expect(PUBKEY_CHANGES.unallowpubkey({ blacklist: [], whitelist: [A] }, A)).to.deep.equal({
        blacklist: [],
        whitelist: [],
      })
    })

    it('lists a pubkey once however often it is banned, ignoring the case of what is stored', () => {
      const once = PUBKEY_CHANGES.banpubkey({ blacklist: [A.toUpperCase()], whitelist: [] }, A)

      expect(once.blacklist).to.deep.equal([A])
    })
  })

  describe('readPubkey', () => {
    it('returns the pubkey in lower case, with or without a reason', () => {
      expect(readPubkey([A.toUpperCase()])).to.equal(A)
      expect(readPubkey([A, 'spam'])).to.equal(A)
    })

    it('refuses a missing, malformed or extra parameter', () => {
      for (const params of [[], ['abc'], [5], [A, 5], [A, 'why', 'extra']]) {
        expect(() => readPubkey(params), JSON.stringify(params)).to.throw(InvalidParams)
      }
    })
  })

  it('lists the methods it serves', () => {
    expect(NIP86_SUPPORTED_METHODS).to.deep.equal([
      'supportedmethods',
      ...EVENT_METHODS,
      ...IP_METHODS,
      ...Object.keys(PUBKEY_CHANGES),
      ...Object.keys(PUBKEY_LISTS),
      ...Object.keys(KIND_CHANGES),
      ...Object.keys(KIND_LISTS),
      ...Object.keys(RELAY_INFORMATION_FIELDS),
    ])
  })

  describe('KIND_CHANGES', () => {
    it('disallows a kind and takes it off the allow list, and the other way round', () => {
      expect(KIND_CHANGES.disallowkind({ blacklist: [], whitelist: [1, 7] }, 1)).to.deep.equal({
        blacklist: [1],
        whitelist: [7],
      })
      expect(KIND_CHANGES.allowkind({ blacklist: [1, 7], whitelist: [] }, 1)).to.deep.equal({
        blacklist: [7],
        whitelist: [1],
      })
    })

    it('leaves a [min, max] range alone', () => {
      const current = { blacklist: [[10, 20]], whitelist: [[30, 40]] } as unknown as AdminModerationLimits['kind']

      expect(KIND_CHANGES.disallowkind(current, 4)).to.deep.equal({ blacklist: [[10, 20], 4], whitelist: [[30, 40]] })
    })
  })

  describe('readKind', () => {
    it('accepts a whole number from 0 to 65535', () => {
      expect(readKind([0])).to.equal(0)
      expect(readKind([65535])).to.equal(65535)
    })

    it('refuses anything else', () => {
      for (const params of [[], ['4'], [4.5], [-1], [65536], [null], [4, 5]]) {
        expect(() => readKind(params), JSON.stringify(params)).to.throw(InvalidParams)
      }
    })
  })

  describe('readRelayInformation', () => {
    it('trims the value', () => {
      expect(readRelayInformation('name', ['  My relay  '])).to.equal('My relay')
    })

    it('refuses an empty name but takes an empty description or icon', () => {
      expect(() => readRelayInformation('name', [' '])).to.throw(InvalidParams)
      expect(readRelayInformation('description', [''])).to.equal('')
      expect(readRelayInformation('icon', [''])).to.equal('')
    })

    it('refuses an icon that is not an http or https URL, and a value that is too long', () => {
      expect(() => readRelayInformation('icon', ['javascript:alert(1)'])).to.throw(InvalidParams)
      expect(() => readRelayInformation('icon', ['not a url'])).to.throw(InvalidParams)
      expect(readRelayInformation('icon', ['https://example.com/a.png'])).to.equal('https://example.com/a.png')
      expect(() => readRelayInformation('name', ['x'.repeat(257)])).to.throw(InvalidParams)
    })
  })

  describe('readEventId', () => {
    const ID = 'cd'.repeat(32)

    it('reads an id and an optional reason, lowercasing the id', () => {
      expect(readEventId([ID.toUpperCase(), 'spam'])).to.deep.equal({ id: ID, reason: 'spam' })
      expect(readEventId([ID])).to.deep.equal({ id: ID, reason: undefined })
    })

    it('refuses what is not a 64 character hex id', () => {
      for (const params of [[], ['abc'], ['z'.repeat(64)], [1], [ID, 'a', 'b']]) {
        expect(() => readEventId(params)).to.throw(InvalidParams)
      }
    })

    it('refuses a reason that is not a string', () => {
      expect(() => readEventId([ID, 5])).to.throw(InvalidParams, 'the reason must be a string')
    })
  })

  describe('readIp', () => {
    it('reads an address and an optional reason, in its normal spelling', () => {
      expect(readIp(['203.0.113.7', 'spam'])).to.equal('203.0.113.7')
      expect(readIp(['2001:0DB8:0000:0000:0000:0000:0000:0001'])).to.equal('2001:db8::1')
    })

    it('refuses what is not an IP address, such as a name or a range', () => {
      for (const params of [[], ['example.com'], ['203.0.113.0/24'], ['999.1.1.1'], [5], ['203.0.113.7', 'a', 'b']]) {
        expect(() => readIp(params)).to.throw(InvalidParams)
      }
    })

    it('refuses a reason that is not a string', () => {
      expect(() => readIp(['203.0.113.7', 5])).to.throw(InvalidParams, 'the reason must be a string')
    })
  })
})
