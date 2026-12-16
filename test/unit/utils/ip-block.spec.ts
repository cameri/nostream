import { expect } from 'chai'

import { Settings } from '../../../src/@types/settings'
import { isIpBlocked } from '../../../src/utils/ip-block'

const withConnection = (connection: Record<string, unknown>): Settings =>
  ({ limits: { connection: { rateLimits: [], ...connection } } }) as unknown as Settings

describe('isIpBlocked', () => {
  it('blocks an address on the list and lets others through', () => {
    const settings = withConnection({ ipBlacklist: ['203.0.113.7'] })

    expect(isIpBlocked('203.0.113.7', settings)).to.equal(true)
    expect(isIpBlocked('203.0.113.8', settings)).to.equal(false)
  })

  it('blocks nothing when there is no list', () => {
    expect(isIpBlocked('203.0.113.7', withConnection({}))).to.equal(false)
    expect(isIpBlocked('203.0.113.7', {} as Settings)).to.equal(false)
  })

  it('treats an IPv4 client reported as an IPv4-mapped IPv6 address as the same client', () => {
    expect(isIpBlocked('::ffff:203.0.113.7', withConnection({ ipBlacklist: ['203.0.113.7'] }))).to.equal(true)
    expect(isIpBlocked('203.0.113.7', withConnection({ ipBlacklist: ['::ffff:203.0.113.7'] }))).to.equal(true)
  })

  it('compares IPv6 addresses by value, not by spelling', () => {
    const settings = withConnection({ ipBlacklist: ['2001:db8::1'] })

    expect(isIpBlocked('2001:0db8:0000:0000:0000:0000:0000:0001', settings)).to.equal(true)
    expect(isIpBlocked('2001:db8::2', settings)).to.equal(false)
  })

  it('never blocks an address on the whitelist', () => {
    const settings = withConnection({ ipBlacklist: ['203.0.113.7'], ipWhitelist: ['203.0.113.7'] })

    expect(isIpBlocked('203.0.113.7', settings)).to.equal(false)
  })

  it('lets a whitelisted address through however the client or the list spells it', () => {
    const mapped = withConnection({ ipBlacklist: ['203.0.113.7'], ipWhitelist: ['203.0.113.7'] })
    const expanded = withConnection({
      ipBlacklist: ['2001:db8::1'],
      ipWhitelist: ['2001:0db8:0000:0000:0000:0000:0000:0001'],
    })

    expect(isIpBlocked('::ffff:203.0.113.7', mapped)).to.equal(false)
    expect(isIpBlocked('2001:db8::1', expanded)).to.equal(false)
  })

  it('leaves an address that is not an IP address to the other checks', () => {
    expect(isIpBlocked('not-an-ip', withConnection({ ipBlacklist: ['203.0.113.7'] }))).to.equal(false)
    expect(isIpBlocked('', withConnection({ ipBlacklist: ['203.0.113.7'] }))).to.equal(false)
  })

  it('ignores an entry that is not an IP address instead of failing', () => {
    expect(isIpBlocked('203.0.113.7', withConnection({ ipBlacklist: ['garbage', '203.0.113.7'] }))).to.equal(true)
  })
})
