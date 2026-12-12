import { expect } from 'chai'

import {
  EVENT_METHODS,
  InvalidParams,
  NIP86_SUPPORTED_METHODS,
  PUBKEY_CHANGES,
  PUBKEY_LISTS,
  readEventId,
  readPubkey,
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
      ...Object.keys(PUBKEY_CHANGES),
      ...Object.keys(PUBKEY_LISTS),
    ])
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
})
