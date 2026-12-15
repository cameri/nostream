import chai from 'chai'
import sinon from 'sinon'
import sinonChai from 'sinon-chai'

chai.use(sinonChai)
const { expect } = chai

import * as settingsFactory from '../../../../src/factories/settings-factory'
import * as templateCache from '../../../../src/utils/template-cache'
import {
  hasExplicitNostrJsonAcceptHeader,
  rootRequestHandler,
} from '../../../../src/handlers/request-handlers/root-request-handler'
import { DEFAULT_FILTER_LIMIT } from '../../../../src/constants/base'
import * as eventStoreUtils from '../../../../src/utils/event-store'
import * as eventUtils from '../../../../src/utils/event'
import { toBech32 } from '../../../../src/utils/transform'

const baseSettings = {
  info: {
    name: 'Test Relay',
    description: 'A test relay',
    pubkey: 'abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234abcd1234',
    contact: 'test@example.com',
    relay_url: 'wss://relay.example.com',
  },
  network: { maxPayloadSize: 65536 },
  limits: {
    client: { subscription: {} },
    event: { content: { maxLength: 8196 }, eventId: {} },
  },
  payments: {
    enabled: false,
    processor: 'lnbits',
    feeSchedules: { admission: [] },
  },
}

const settingsWithFee = {
  ...baseSettings,
  payments: {
    enabled: true,
    processor: 'lnbits',
    feeSchedules: {
      admission: [{ enabled: true, amount: 21000 }],
    },
  },
}

describe('hasExplicitNostrJsonAcceptHeader', () => {
  it('returns true for explicit application/nostr+json', () => {
    expect(hasExplicitNostrJsonAcceptHeader({ headers: { accept: 'application/nostr+json' } } as any)).to.equal(true)
  })

  it('returns false for typical browser Accept header', () => {
    const browserAcceptHeader = 'text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8'

    expect(hasExplicitNostrJsonAcceptHeader({ headers: { accept: browserAcceptHeader } } as any)).to.equal(false)
  })

  it('returns false when q=0 for application/nostr+json', () => {
    expect(hasExplicitNostrJsonAcceptHeader({ headers: { accept: 'application/nostr+json;q=0' } } as any)).to.equal(
      false,
    )
  })
})

describe('rootRequestHandler', () => {
  let createSettingsStub: sinon.SinonStub
  let getTemplateStub: sinon.SinonStub
  let res: any
  let next: sinon.SinonStub

  beforeEach(() => {
    createSettingsStub = sinon.stub(settingsFactory, 'createSettings')
    getTemplateStub = sinon.stub(templateCache, 'getTemplate')

    res = {
      status: sinon.stub().returnsThis(),
      setHeader: sinon.stub().returnsThis(),
      send: sinon.stub().returnsThis(),
      redirect: sinon.stub(),
      locals: { nonce: 'test-nonce' },
    }
    next = sinon.stub()
  })

  afterEach(() => {
    createSettingsStub.restore()
    getTemplateStub.restore()
  })

  describe('when Accept: application/nostr+json', () => {
    let req: any

    beforeEach(() => {
      createSettingsStub.returns(baseSettings)
      req = {
        header: (name: string) => (name === 'accept' ? 'application/nostr+json' : undefined),
        headers: { accept: 'application/nostr+json' },
      }
    })

    it('responds with 200 and application/nostr+json content-type', () => {
      rootRequestHandler(req, res, next)

      expect(res.setHeader).to.have.been.calledWith('content-type', 'application/nostr+json')
      expect(res.status).to.have.been.calledWith(200)
    })

    it('sets required NIP-11 CORS headers', () => {
      rootRequestHandler(req, res, next)

      expect(res.setHeader).to.have.been.calledWith('access-control-allow-origin', '*')
      expect(res.setHeader).to.have.been.calledWith('access-control-allow-headers', '*')
      expect(res.setHeader).to.have.been.calledWith('access-control-allow-methods', 'GET, OPTIONS')
    })

    it('includes the relay name in the response', () => {
      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.name).to.equal('Test Relay')
    })

    it('advertises the configured filter value limit', () => {
      createSettingsStub.returns({
        ...baseSettings,
        limits: {
          ...baseSettings.limits,
          client: { subscription: { maxFilterValues: 500 } },
        },
      })

      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.limitation.max_filter_values).to.equal(500)
    })

    it('does not render the HTML template', () => {
      rootRequestHandler(req, res, next)

      expect(getTemplateStub).to.not.have.been.called
    })

    it('includes relay_url path prefix in payments_url', () => {
      createSettingsStub.returns({
        ...baseSettings,
        info: { ...baseSettings.info, relay_url: 'wss://relay.example.com/nostream' },
      })

      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.payments_url).to.equal('https://relay.example.com/nostream/invoices')
    })

    it('includes optional NIP-11 fields when configured', () => {
      createSettingsStub.returns({
        ...baseSettings,
        info: {
          ...baseSettings.info,
          banner: 'https://relay.example.com/banner.png',
          icon: 'https://relay.example.com/icon.png',
          terms_of_service: 'https://relay.example.com/terms',
        },
      })

      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.banner).to.equal('https://relay.example.com/banner.png')
      expect(doc.icon).to.equal('https://relay.example.com/icon.png')
      expect(doc.terms_of_service).to.equal('https://relay.example.com/terms')
    })

    it('does not include optional NIP-11 fields when not configured', () => {
      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc).to.not.have.property('banner')
      expect(doc).to.not.have.property('icon')
      expect(doc).to.not.have.property('terms_of_service')
    })

    describe('peering advertisement', () => {
      const settlementFreePeering = {
        enabled: true,
        contact: 'mailto:peering@relay.example.com',
        endpoint: 'wss://relay.example.com',
        scopes: [
          { kinds: [1, 6, [10000, 19999]], windowSeconds: 3600 },
          { kinds: [3], since: 1700000000, until: 1800000000 },
        ],
      }

      const sendWithPeering = (peering?: Record<string, unknown>) => {
        createSettingsStub.returns({
          ...baseSettings,
          ...(peering !== undefined ? { peering } : {}),
        })

        rootRequestHandler(req, res, next)

        return res.send.firstCall.args[0]
      }

      it('advertises only enabled: false when peering is not configured', () => {
        expect(sendWithPeering()).to.have.property('peering').deep.equal({ enabled: false })
      })

      it('does not expose terms, scopes or contact while peering is disabled', () => {
        const doc = sendWithPeering({ ...settlementFreePeering, enabled: false })

        expect(doc.peering).to.deep.equal({ enabled: false })
      })

      it('advertises settlement-free scopes with no fee entry', () => {
        const doc = sendWithPeering(settlementFreePeering)

        expect(doc.peering).to.deep.equal({
          enabled: true,
          contact: 'mailto:peering@relay.example.com',
          endpoint: 'wss://relay.example.com',
          min_pow_difficulty: 0,
          scopes: [
            { kinds: [1, 6, [10000, 19999]], window_seconds: 3600 },
            { kinds: [3], since: 1700000000, until: 1800000000 },
          ],
          terms: [],
        })
      })

      it('advertises paid terms and a minimum request proof-of-work', () => {
        const doc = sendWithPeering({
          ...settlementFreePeering,
          contact: 'mailto:peering@relay.example.com',
          minRequestPowDifficulty: 20,
          terms: [{ amount: 21000, unit: 'msats', period: 2592000 }],
        })

        expect(doc.peering.min_pow_difficulty).to.equal(20)
        expect(doc.peering.terms).to.deep.equal([{ amount: 21000, unit: 'msats', period: 2592000 }])
      })

      it('omits an unset contact or endpoint from the advertisement', () => {
        const doc = sendWithPeering({
          enabled: true,
          endpoint: 'wss://relay.example.com',
          scopes: [{ kinds: [1] }],
        })

        expect(doc.peering).to.not.have.property('contact')
        expect(doc.peering.endpoint).to.equal('wss://relay.example.com')
      })

      it('trims addresses and omits whitespace-only ones', () => {
        const doc = sendWithPeering({
          enabled: true,
          contact: '  mailto:peering@relay.example.com  ',
          endpoint: '   ',
          scopes: [{ kinds: [1] }],
        })

        expect(doc.peering.contact).to.equal('mailto:peering@relay.example.com')
        expect(doc.peering).to.not.have.property('endpoint')
      })
    })

    // NIP-43 clients verify relay-signed events against `self`, so the document
    // must advertise the key the relay actually signs with, not a stale or
    // placeholder string.
    describe('self pubkey', () => {
      const derivedPubkey = '22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793'
      const configuredPubkey = '1e0d0c0b0a09080706050403020100ff0e0d0c0b0a09080706050403020100ff'

      let getRelayPrivateKeyStub: sinon.SinonStub
      let getPublicKeyStub: sinon.SinonStub

      const sendWithSelf = (self?: string) => {
        createSettingsStub.returns({
          ...baseSettings,
          info: { ...baseSettings.info, ...(self !== undefined ? { self } : {}) },
        })

        rootRequestHandler(req, res, next)

        return res.send.firstCall.args[0]
      }

      beforeEach(() => {
        getRelayPrivateKeyStub = sinon.stub(eventUtils, 'getRelayPrivateKey').returns('deadbeef')
        getPublicKeyStub = sinon.stub(eventUtils, 'getPublicKey').returns(derivedPubkey)
      })

      afterEach(() => {
        getRelayPrivateKeyStub.restore()
        getPublicKeyStub.restore()
      })

      it('advertises the derived signing pubkey when info.self is unset', () => {
        expect(sendWithSelf().self).to.equal(derivedPubkey)
      })

      it('advertises the derived signing pubkey when info.self is the placeholder default', () => {
        expect(sendWithSelf('replace-with-your-relay-pubkey-in-hex').self).to.equal(derivedPubkey)
      })

      it('advertises a configured hex info.self verbatim', () => {
        expect(sendWithSelf(configuredPubkey).self).to.equal(configuredPubkey)
      })

      it('decodes a configured npub info.self', () => {
        expect(sendWithSelf(toBech32('npub')(configuredPubkey)).self).to.equal(configuredPubkey)
      })

      it('does not throw on a malformed npub info.self', () => {
        expect(sendWithSelf('npub1notavalidbech32string').self).to.equal(derivedPubkey)
        expect(next).to.not.have.been.called
      })

      it('omits self when it cannot be derived and none is configured', () => {
        getRelayPrivateKeyStub.throws(new Error('SECRET environment variable not set'))

        expect(sendWithSelf()).to.not.have.property('self')
      })
    })

    it('includes NIP-11 limitation created_at and default_limit fields', () => {
      createSettingsStub.returns({
        ...baseSettings,
        limits: {
          ...baseSettings.limits,
          event: {
            ...baseSettings.limits.event,
            createdAt: {
              maxNegativeDelta: 86400,
              maxPositiveDelta: 300,
            },
          },
        },
      })

      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.limitation.created_at_lower_limit).to.equal(86400)
      expect(doc.limitation.created_at_upper_limit).to.equal(300)
      expect(doc.limitation.default_limit).to.equal(DEFAULT_FILTER_LIMIT)
    })

    describe('supported_nips and NIP-77', () => {
      const advertised = (settings: any) => {
        createSettingsStub.returns(settings)
        rootRequestHandler(req, res, next)
        return res.send.lastCall.args[0].supported_nips
      }

      it('advertises 77 when NIP-77 is enabled on the PostgreSQL backend', () => {
        expect(advertised({ ...baseSettings, nip77: { enabled: true } })).to.include(77)
        expect(
          advertised({ ...baseSettings, nip77: { enabled: true }, eventStore: { backend: 'postgres' } }),
        ).to.include(77)
      })

      it('does not advertise 77 when NIP-77 is disabled or unset', () => {
        expect(advertised(baseSettings)).to.not.include(77)
        expect(advertised({ ...baseSettings, nip77: { enabled: false } })).to.not.include(77)
      })

      it('does not advertise 77 when another event store backend is used', () => {
        // postgres is the only backend the settings accept today; simulate the strfry backend
        // that will bring its own negentropy implementation.
        const backendStub = sinon.stub(eventStoreUtils, 'getEventStoreBackend').returns('strfry' as any)
        try {
          expect(advertised({ ...baseSettings, nip77: { enabled: true } })).to.not.include(77)
        } finally {
          backendStub.restore()
        }
      })

      it('still gates 43 on NIP-43 independently of 77', () => {
        const both = advertised({ ...baseSettings, nip43: { enabled: true }, nip77: { enabled: true } })
        expect(both).to.include(43)
        expect(both).to.include(77)

        const onlyNip77 = advertised({ ...baseSettings, nip77: { enabled: true } })
        expect(onlyNip77).to.not.include(43)
        expect(onlyNip77).to.include(77)
      })
    })

    describe('supported_nips and NIP-86', () => {
      const advertised = (settings: any) => {
        createSettingsStub.returns(settings)
        rootRequestHandler(req, res, next)
        return res.send.lastCall.args[0].supported_nips
      }
      const admin = (nip98: Record<string, unknown>, enabled = true) => ({
        ...baseSettings,
        admin: { enabled, nip98 },
      })

      it('advertises 86 when the admin API and NIP-98 are on and a pubkey may use them', () => {
        expect(advertised(admin({ enabled: true, allowedPubkeys: ['a'.repeat(64)] }))).to.include(86)
      })

      it('does not advertise 86 by default', () => {
        expect(advertised(baseSettings)).to.not.include(86)
      })

      it('does not advertise 86 while the admin API is off', () => {
        expect(advertised(admin({ enabled: true, allowedPubkeys: ['a'.repeat(64)] }, false))).to.not.include(86)
      })

      it('does not advertise 86 while NIP-98 is off', () => {
        expect(advertised(admin({ enabled: false, allowedPubkeys: ['a'.repeat(64)] }))).to.not.include(86)
      })

      it('does not advertise 86 when no pubkey may use it', () => {
        expect(advertised(admin({ enabled: true, allowedPubkeys: [] }))).to.not.include(86)
        expect(advertised(admin({ enabled: true }))).to.not.include(86)
      })
    })

    it('sets limitation.search_supported to false when NIP-50 is disabled', () => {
      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.limitation.search_supported).to.equal(false)
    })

    it('sets limitation.search_supported to true when NIP-50 is enabled', () => {
      createSettingsStub.returns({
        ...baseSettings,
        nip50: { enabled: true, language: 'simple', maxQueryLength: 256 },
      })

      rootRequestHandler(req, res, next)

      const doc = res.send.firstCall.args[0]
      expect(doc.limitation.search_supported).to.equal(true)
    })

    it('keeps limitation.auth_required false for publish-only nip42.authRequired', () => {
      createSettingsStub.returns(baseSettings)
      rootRequestHandler(req, res, next)
      expect(res.send.firstCall.args[0].limitation.auth_required).to.equal(false)

      createSettingsStub.returns({
        ...baseSettings,
        nip42: { authRequired: true },
      })
      rootRequestHandler(req, res, next)
      // NIP-11 auth_required means AUTH before any action; publish-only stays false.
      expect(res.send.secondCall.args[0].limitation.auth_required).to.equal(false)
      expect(res.send.secondCall.args[0].limitation.restricted_writes).to.equal(true)
    })

    it('sets limitation.restricted_writes based on active write restrictions', () => {
      rootRequestHandler(req, res, next)
      const defaultDoc = res.send.firstCall.args[0]
      expect(defaultDoc.limitation.restricted_writes).to.equal(false)

      res.send.resetHistory()
      createSettingsStub.returns(settingsWithFee)

      rootRequestHandler(req, res, next)

      const restrictedDoc = res.send.firstCall.args[0]
      expect(restrictedDoc.limitation.restricted_writes).to.equal(true)
    })

    it('sets limitation.restricted_writes when nip42.authRequired is enabled', () => {
      createSettingsStub.returns({
        ...baseSettings,
        nip42: { authRequired: true },
      })
      rootRequestHandler(req, res, next)
      expect(res.send.firstCall.args[0].limitation.restricted_writes).to.equal(true)
    })

    it('advertises the static minLeadingZeroBits as min_pow_difficulty when adaptive pow is disabled', () => {
      createSettingsStub.returns({
        ...baseSettings,
        limits: {
          ...baseSettings.limits,
          event: { ...baseSettings.limits.event, eventId: { minLeadingZeroBits: 12 } },
        },
      })
      rootRequestHandler(req, res, next)
      expect(res.send.firstCall.args[0].limitation.min_pow_difficulty).to.equal(12)
    })

    it('advertises the adaptive pow floor as min_pow_difficulty when adaptive pow is enabled', () => {
      createSettingsStub.returns({
        ...baseSettings,
        limits: {
          ...baseSettings.limits,
          event: {
            ...baseSettings.limits.event,
            eventId: { minLeadingZeroBits: 12 },
            pow: { enabled: true, floorBits: 8, ceilingBits: 24, targetEventsPerSecond: 10, periodMs: 60000 },
          },
        },
      })
      rootRequestHandler(req, res, next)
      // The live requirement can be higher than floorBits under load, but floorBits
      // is the only number the relay can promise as a static minimum.
      expect(res.send.firstCall.args[0].limitation.min_pow_difficulty).to.equal(8)
    })

    it('sets limitation.restricted_writes when adaptive pow is enabled', () => {
      createSettingsStub.returns({
        ...baseSettings,
        limits: {
          ...baseSettings.limits,
          event: {
            ...baseSettings.limits.event,
            pow: { enabled: true, floorBits: 8, ceilingBits: 24, targetEventsPerSecond: 10, periodMs: 60000 },
          },
        },
      })
      rootRequestHandler(req, res, next)
      expect(res.send.firstCall.args[0].limitation.restricted_writes).to.equal(true)
    })

    describe('subscription plans', () => {
      const plans = [
        { id: 'basic', amount: 1000000n, intervalSeconds: 2592000, graceSeconds: 259200 },
        {
          id: 'vip',
          amount: 25000000n,
          intervalSeconds: 31536000,
          graceSeconds: 0,
          description: 'Everything, for a year',
        },
      ]
      const withPlans = (payments: Record<string, unknown> = {}) => ({
        ...baseSettings,
        payments: {
          enabled: true,
          processor: 'lnbits',
          feeSchedules: { admission: [] },
          subscriptionPlans: plans,
          ...payments,
        },
      })

      it('lists the plans under fees.subscription with the price in msats and the period in seconds', () => {
        createSettingsStub.returns(withPlans())

        rootRequestHandler(req, res, next)

        expect(res.send.firstCall.args[0].fees.subscription).to.deep.equal([
          { id: 'basic', amount: 1000000, unit: 'msats', period: 2592000 },
          { id: 'vip', amount: 25000000, unit: 'msats', period: 31536000, description: 'Everything, for a year' },
        ])
      })

      it('sends a document that can be serialized, although plan prices are bigints', () => {
        createSettingsStub.returns(withPlans())

        rootRequestHandler(req, res, next)

        expect(() => JSON.stringify(res.send.firstCall.args[0])).to.not.throw()
      })

      it('keeps the admission fees next to the plans', () => {
        createSettingsStub.returns(withPlans({ feeSchedules: { admission: [{ enabled: true, amount: 21000 }] } }))

        rootRequestHandler(req, res, next)

        const { fees } = res.send.firstCall.args[0]
        expect(fees.admission).to.deep.equal([{ amount: 21000, unit: 'msats' }])
        expect(fees.subscription).to.have.length(2)
      })

      it('does not advertise plans when none is configured', () => {
        createSettingsStub.returns(withPlans({ subscriptionPlans: [] }))

        rootRequestHandler(req, res, next)

        expect(res.send.firstCall.args[0].fees).to.not.have.property('subscription')
      })

      it('does not advertise plans while payments are off', () => {
        createSettingsStub.returns(withPlans({ enabled: false }))

        rootRequestHandler(req, res, next)

        expect(res.send.firstCall.args[0].fees).to.not.have.property('subscription')
      })

      it('does not advertise plans when the settings have no payments block', () => {
        const { payments: _payments, ...settingsWithoutPayments } = baseSettings
        createSettingsStub.returns(settingsWithoutPayments)

        rootRequestHandler(req, res, next)

        expect(res.send.firstCall.args[0].fees).to.deep.equal({})
      })

      it('sets limitation.restricted_writes when plans are what admits a user', () => {
        createSettingsStub.returns(withPlans())

        rootRequestHandler(req, res, next)

        expect(res.send.firstCall.args[0].limitation.restricted_writes).to.equal(true)
      })

      it('leaves limitation.restricted_writes off when plans are not in use', () => {
        createSettingsStub.returns(withPlans({ subscriptionPlans: [] }))

        rootRequestHandler(req, res, next)

        expect(res.send.firstCall.args[0].limitation.restricted_writes).to.equal(false)
      })
    })

    it('returns empty fees instead of crashing when the payments block is absent', () => {
      const { payments: _payments, ...settingsWithoutPayments } = baseSettings
      createSettingsStub.returns(settingsWithoutPayments)

      expect(() => rootRequestHandler(req, res, next)).to.not.throw()

      const doc = res.send.firstCall.args[0]
      expect(doc.fees).to.deep.equal({})
    })
  })

  describe('when serving HTML', () => {
    let req: any

    beforeEach(() => {
      req = {
        header: (name: string) => (name === 'accept' ? 'text/html' : undefined),
        headers: { accept: 'text/html' },
      }
    })

    it('loads the index.html template', () => {
      createSettingsStub.returns(baseSettings)
      getTemplateStub.returns('')

      rootRequestHandler(req, res, next)

      expect(getTemplateStub).to.have.been.calledWith('./resources/index.html')
    })

    it('responds with 200 and text/html content-type', () => {
      createSettingsStub.returns(baseSettings)
      getTemplateStub.returns('')

      rootRequestHandler(req, res, next)

      expect(res.status).to.have.been.calledWith(200)
      expect(res.setHeader).to.have.been.calledWith('content-type', 'text/html; charset=utf8')
    })

    it('HTML-escapes the relay name', () => {
      createSettingsStub.returns({
        ...baseSettings,
        info: { ...baseSettings.info, name: '<b>Relay</b>' },
      })
      getTemplateStub.returns('{{name}}')

      rootRequestHandler(req, res, next)

      const sent = res.send.firstCall.args[0]
      expect(sent).to.not.include('<b>')
      expect(sent).to.include('&lt;b&gt;')
    })

    it('HTML-escapes the relay URL', () => {
      createSettingsStub.returns({
        ...baseSettings,
        info: { ...baseSettings.info, relay_url: 'wss://relay.example.com?a=1&b=2' },
      })
      getTemplateStub.returns('{{relay_url}}')

      rootRequestHandler(req, res, next)

      const sent = res.send.firstCall.args[0]
      expect(sent).to.include('&amp;')
    })

    it('injects the CSP nonce', () => {
      createSettingsStub.returns(baseSettings)
      getTemplateStub.returns('{{nonce}}')

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('test-nonce')
    })

    it('injects relay_url path prefix into links', () => {
      createSettingsStub.returns({
        ...baseSettings,
        info: { ...baseSettings.info, relay_url: 'wss://relay.example.com/nostream' },
      })
      getTemplateStub.returns('{{path_prefix}}/invoices|{{path_prefix}}/terms')

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('/nostream/invoices|/nostream/terms')
    })

    it('uses trusted forwarded path prefix over relay_url path', () => {
      createSettingsStub.returns({
        ...baseSettings,
        info: { ...baseSettings.info, relay_url: 'wss://relay.example.com/nostream' },
        network: { ...baseSettings.network, trustedProxies: ['127.0.0.1'] },
      })
      getTemplateStub.returns('{{path_prefix}}/invoices')
      req.headers['x-forwarded-prefix'] = '/proxy'
      req.socket = { remoteAddress: '127.0.0.1' }

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('/proxy/invoices')
    })

    it('ignores forwarded path prefix when proxy is not trusted', () => {
      createSettingsStub.returns(baseSettings)
      getTemplateStub.returns('{{path_prefix}}/invoices')
      req.headers['x-forwarded-prefix'] = '/nostream'
      req.socket = { remoteAddress: '127.0.0.1' }

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('/invoices')
    })

    it('shows amount in sats when admission fee is enabled', () => {
      createSettingsStub.returns(settingsWithFee)
      getTemplateStub.returns('{{amount}}')

      rootRequestHandler(req, res, next)

      // 21000 msats → 21 sats
      expect(res.send.firstCall.args[0]).to.equal('21')
    })

    it('shows 0 amount when payments are disabled', () => {
      createSettingsStub.returns(baseSettings)
      getTemplateStub.returns('{{amount}}')

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('0')
    })

    it('sets payments_section_class to d-none when fee is disabled', () => {
      createSettingsStub.returns(baseSettings)
      getTemplateStub.returns('{{payments_section_class}}')

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('d-none')
    })

    it('sets payments_section_class to empty string when fee is enabled', () => {
      createSettingsStub.returns(settingsWithFee)
      getTemplateStub.returns('{{payments_section_class}}')

      rootRequestHandler(req, res, next)

      expect(res.send.firstCall.args[0]).to.equal('')
    })

    it('calls next with error when template read fails', () => {
      createSettingsStub.returns(baseSettings)
      const err = new Error('file not found')
      getTemplateStub.throws(err)

      rootRequestHandler(req, res, next)

      expect(next).to.have.been.calledWith(err)
      expect(res.send).to.not.have.been.called
    })
  })
})
