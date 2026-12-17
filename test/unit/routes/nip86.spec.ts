import axios from 'axios'
import * as chai from 'chai'
import express from 'express'
import fs from 'fs'
import os from 'os'
import path from 'path'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { EventKinds, EventTags } from '../../../src/constants/base'
import { getPublicKey, identifyEvent, signEvent } from '../../../src/utils/event'
import { hashNip98Payload } from '../../../src/utils/nip98'
import * as adminRateLimitMiddleware from '../../../src/handlers/request-handlers/admin-rate-limit-middleware'
import * as nip98Replay from '../../../src/utils/nip98-replay'
import * as rateLimiterMiddleware from '../../../src/handlers/request-handlers/rate-limiter-middleware'
import * as settingsFactory from '../../../src/factories/settings-factory'
import { readAdminModerationLimits } from '../../../src/utils/admin-moderation'
import { getSettingsFilePath, loadDefaults, loadMergedSettings, saveSettings } from '../../../src/utils/settings-config'
import { PostNip86Controller } from '../../../src/controllers/nip86/post-nip86-controller'
import { Tag } from '../../../src/@types/base'

chai.use(sinonChai)
const { expect } = chai

const NIP86 = 'application/nostr+json+rpc'
const PRIVKEY = 'a'.repeat(64)
const PUBKEY = getPublicKey(PRIVKEY)
const ALICE = '1'.repeat(64)
const BOB = '2'.repeat(64)

describe('NIP-86 relay management', () => {
  const originalConfigDir = process.env.NOSTR_CONFIG_DIR
  let configDir: string
  let stubs: Sinon.SinonStub[]
  let server: any
  let baseUrl: string
  let settings: Record<string, any>
  let claimStub: Sinon.SinonStub
  let eventRepository: { banEvent: Sinon.SinonStub; unbanEvent: Sinon.SinonStub; findBannedEvents: Sinon.SinonStub }

  const startServer = async () => {
    eventRepository = {
      banEvent: Sinon.stub().resolves(),
      unbanEvent: Sinon.stub().resolves(true),
      findBannedEvents: Sinon.stub().resolves([]),
    }
    const passthrough = async (_request: any, _response: any, next: any) => next()
    claimStub = Sinon.stub(nip98Replay, 'claimNip98AuthEventId').resolves('claimed')
    stubs = [
      Sinon.stub(settingsFactory, 'createSettings').returns(settings as any),
      Sinon.stub(rateLimiterMiddleware, 'rateLimiterMiddleware').callsFake(passthrough),
      Sinon.stub(adminRateLimitMiddleware, 'adminRateLimitMiddleware').callsFake(passthrough),
      Sinon.stub(adminRateLimitMiddleware, 'adminLoginRateLimitMiddleware').callsFake(passthrough),
      claimStub,
    ]

    const factoryPath = require.resolve('../../../src/factories/controllers/post-nip86-controller-factory')
    delete require.cache[factoryPath]
    // eslint-disable-next-line @typescript-eslint/no-var-requires
    stubs.push(
      Sinon.stub(require(factoryPath), 'createPostNip86Controller').callsFake(
        () => new PostNip86Controller({ enqueue: Sinon.stub().resolves() } as any, eventRepository as any),
      ),
    )

    delete require.cache[require.resolve('../../../src/routes/index')]
    delete require.cache[require.resolve('../../../src/factories/web-app-factory')]
    // eslint-disable-next-line @typescript-eslint/no-var-requires
    const app = require('../../../src/factories/web-app-factory').createWebApp()

    server = await new Promise((resolve) => {
      const listeningServer = app.listen(0, () => resolve(listeningServer))
    })
    baseUrl = `http://127.0.0.1:${server.address().port}`
    settings.info.relay_url = baseUrl
  }

  // The event is signed for the exact body and URL it goes with, as a NIP-86 client does.
  const authorization = async (body: string, overrides: { payload?: string; privkey?: string } = {}) => {
    const privkey = overrides.privkey ?? PRIVKEY
    const tags: Tag[] = [
      [EventTags.Url, `${baseUrl}/`],
      [EventTags.Method, 'POST'],
      [EventTags.Payload, overrides.payload ?? hashNip98Payload(body)],
    ]
    const identified = await identifyEvent({
      pubkey: getPublicKey(privkey),
      created_at: Math.floor(Date.now() / 1000),
      kind: EventKinds.HTTP_AUTH,
      tags,
      content: '',
    })
    const signed = await signEvent(privkey)(identified)

    return `Nostr ${Buffer.from(JSON.stringify(signed), 'utf8').toString('base64')}`
  }

  const call = async (method: string, params: unknown[] = [], headers: Record<string, string> = {}) => {
    const body = JSON.stringify({ method, params })

    return axios.post(baseUrl + '/', body, {
      headers: { 'content-type': NIP86, authorization: await authorization(body), ...headers },
      validateStatus: () => true,
    })
  }

  before(function () {
    // Loading the whole route tree takes a while the first time.
    this.timeout(30_000)
    // eslint-disable-next-line @typescript-eslint/no-var-requires
    require('../../../src/routes/index')
    configDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-nip86-'))
    process.env.NOSTR_CONFIG_DIR = configDir
  })

  after(() => {
    if (originalConfigDir === undefined) {
      delete process.env.NOSTR_CONFIG_DIR
    } else {
      process.env.NOSTR_CONFIG_DIR = originalConfigDir
    }
    fs.rmSync(configDir, { recursive: true, force: true })
  })

  beforeEach(async () => {
    settings = {
      info: { relay_url: 'http://placeholder.invalid' },
      network: {},
      admin: { enabled: true, nip98: { enabled: true, allowedPubkeys: [PUBKEY], maxSkewSeconds: 60 } },
    }
    await startServer()
  })

  afterEach(async () => {
    stubs.forEach((stub) => stub.restore())
    fs.rmSync(getSettingsFilePath(), { force: true })
    await new Promise<void>((resolve) => server.close(() => resolve()))
  })

  describe('authentication', () => {
    it('answers 401 without an Authorization header', async () => {
      const response = await axios.post(baseUrl + '/', JSON.stringify({ method: 'supportedmethods', params: [] }), {
        headers: { 'content-type': NIP86 },
        validateStatus: () => true,
      })

      expect(response.status).to.equal(401)
    })

    it('answers 401 when the payload tag is not the hash of the body', async () => {
      const response = await call('supportedmethods', [], {
        authorization: await authorization(JSON.stringify({ method: 'supportedmethods', params: [] }), {
          payload: 'f'.repeat(64),
        }),
      })

      expect(response.status).to.equal(401)
    })

    it('answers 401 when the event was signed for another body', async () => {
      const response = await call('banpubkey', [ALICE], {
        authorization: await authorization(JSON.stringify({ method: 'banpubkey', params: [BOB] })),
      })

      expect(response.status).to.equal(401)
    })

    it('answers 401 for a pubkey that is not allowlisted', async () => {
      const body = JSON.stringify({ method: 'supportedmethods', params: [] })
      const response = await call('supportedmethods', [], {
        authorization: await authorization(body, { privkey: 'b'.repeat(64) }),
      })

      expect(response.status).to.equal(401)
    })

    it('answers 401 for an event that was used before', async () => {
      claimStub.resolves('exists')

      expect((await call('supportedmethods')).status).to.equal(401)
    })

    it('answers 401 while NIP-98 is not enabled for the admin API', async () => {
      settings.admin.nip98.enabled = false

      expect((await call('supportedmethods')).status).to.equal(401)
    })

    it('is not served while the admin API is disabled', async () => {
      settings.admin.enabled = false

      expect((await call('supportedmethods')).status).to.equal(404)
    })

    it('does not serve a POST to the relay URL with another content type', async () => {
      const response = await axios.post(baseUrl + '/', '{}', {
        headers: { 'content-type': 'application/json' },
        validateStatus: () => true,
      })

      expect(response.status).to.equal(404)
    })
  })

  describe('requests', () => {
    it('lists the methods it supports', async () => {
      const response = await call('supportedmethods')

      expect(response.status).to.equal(200)
      expect(response.data.result).to.deep.equal([
        'supportedmethods',
        'banevent',
        'allowevent',
        'listbannedevents',
        'blockip',
        'unblockip',
        'listblockedips',
        'banpubkey',
        'unbanpubkey',
        'allowpubkey',
        'unallowpubkey',
        'listbannedpubkeys',
        'listallowedpubkeys',
        'allowkind',
        'disallowkind',
        'listallowedkinds',
        'listdisallowedkinds',
        'changerelayname',
        'changerelaydescription',
        'changerelayicon',
      ])
    })

    it('blocks an address, lists it once however it is spelled, and unblocks it', async () => {
      expect((await call('blockip', ['203.0.113.7', 'scraper'])).data).to.deep.equal({ result: true })
      expect((await call('blockip', ['203.0.113.7'])).data).to.deep.equal({ result: true })
      expect((await call('blockip', ['2001:0DB8::1'])).data).to.deep.equal({ result: true })

      expect((await call('listblockedips')).data).to.deep.equal({
        result: [{ ip: '203.0.113.7' }, { ip: '2001:db8::1' }],
      })

      expect((await call('unblockip', ['203.0.113.7'])).data).to.deep.equal({ result: true })
      expect((await call('listblockedips')).data).to.deep.equal({ result: [{ ip: '2001:db8::1' }] })
    })

    it('unblocks an address whichever way the entry and the request spell it', async () => {
      expect((await call('blockip', ['::ffff:203.0.113.7'])).data).to.deep.equal({ result: true })
      expect((await call('blockip', ['2001:db8::1'])).data).to.deep.equal({ result: true })

      expect((await call('unblockip', ['203.0.113.7'])).data).to.deep.equal({ result: true })
      expect((await call('unblockip', ['2001:0DB8:0:0:0:0:0:1'])).data).to.deep.equal({ result: true })
      expect((await call('listblockedips')).data).to.deep.equal({ result: [] })
    })

    it('refuses every request of a blocked address, static files and the NIP-86 endpoint included', async () => {
      settings.limits = { connection: { ipBlacklist: ['127.0.0.1', '::1'] } }

      // Only a connection that is destroyed counts: an HTTP error response, a 500 included, is a request that got through.
      const refused = async (request: () => Promise<unknown>) => {
        try {
          await request()
          return false
        } catch (error: any) {
          return error.response === undefined
        }
      }
      const options = { validateStatus: () => true }

      const postFailed = await refused(() => call('listblockedips'))
      const getFailed = await refused(() =>
        axios.get(baseUrl + '/', { ...options, headers: { accept: 'application/nostr+json' } }),
      )
      const staticFailed = await refused(() => axios.get(baseUrl + '/favicon.ico', options))

      expect(postFailed).to.equal(true)
      expect(getFailed).to.equal(true)
      expect(staticFailed).to.equal(true)
    })

    it('refuses an address that is not valid, and a range', async () => {
      const message = 'the address must be a valid IPv4 or IPv6 address'

      expect((await call('blockip', ['example.com'])).data).to.deep.equal({ error: message })
      expect((await call('blockip', ['203.0.113.0/24'])).data).to.deep.equal({ error: message })
      expect((await call('listblockedips')).data).to.deep.equal({ result: [] })
    })

    it('bans an event with its reason and lowercases the id', async () => {
      const id = 'ab'.repeat(32)

      expect((await call('banevent', [id.toUpperCase(), 'spam'])).data).to.deep.equal({ result: true })

      expect(eventRepository.banEvent).to.have.been.calledOnceWithExactly(id, 'spam')
    })

    it('allows an event again', async () => {
      const id = 'ab'.repeat(32)

      expect((await call('allowevent', [id])).data).to.deep.equal({ result: true })

      expect(eventRepository.unbanEvent).to.have.been.calledOnceWithExactly(id)
    })

    it('lists the banned events', async () => {
      eventRepository.findBannedEvents.resolves([{ id: 'ab'.repeat(32), reason: 'spam' }])

      expect((await call('listbannedevents')).data).to.deep.equal({
        result: [{ id: 'ab'.repeat(32), reason: 'spam' }],
      })
    })

    it('refuses an event id that is not 64 hex characters, without touching the store', async () => {
      const response = await call('banevent', ['not-an-id'])

      expect(response.data).to.deep.equal({ error: 'params must be ["<32-byte-hex-event-id>", "<optional-reason>"]' })
      expect(eventRepository.banEvent).not.to.have.been.called
    })

    it('bans a pubkey and lists it', async () => {
      expect((await call('banpubkey', [ALICE, 'spam'])).data).to.deep.equal({ result: true })

      expect((await call('listbannedpubkeys')).data).to.deep.equal({ result: [{ pubkey: ALICE }] })
    })

    it('takes a pubkey off the allow list when it is banned, and off the ban list when it is allowed', async () => {
      await call('allowpubkey', [ALICE])
      await call('banpubkey', [ALICE])

      expect((await call('listallowedpubkeys')).data.result).to.deep.equal([])
      expect((await call('listbannedpubkeys')).data.result).to.deep.equal([{ pubkey: ALICE }])

      await call('allowpubkey', [ALICE])

      expect((await call('listbannedpubkeys')).data.result).to.deep.equal([])
      expect((await call('listallowedpubkeys')).data.result).to.deep.equal([{ pubkey: ALICE }])
    })

    it('does not put a pubkey on the other list when it is taken off one', async () => {
      await call('banpubkey', [ALICE])
      await call('unbanpubkey', [ALICE])
      await call('allowpubkey', [BOB])
      await call('unallowpubkey', [BOB])

      expect((await call('listbannedpubkeys')).data.result).to.deep.equal([])
      expect((await call('listallowedpubkeys')).data.result).to.deep.equal([])
    })

    it('keeps the other pubkeys of a list when one is taken off', async () => {
      await call('banpubkey', [ALICE])
      await call('banpubkey', [BOB])
      await call('unbanpubkey', [ALICE])

      expect((await call('listbannedpubkeys')).data.result).to.deep.equal([{ pubkey: BOB }])
    })

    it('stores an uppercase pubkey in lowercase, once', async () => {
      await call('banpubkey', ['AB'.repeat(32)])
      await call('banpubkey', ['ab'.repeat(32)])

      expect((await call('listbannedpubkeys')).data.result).to.deep.equal([{ pubkey: 'ab'.repeat(32) }])
    })

    it('answers an error, not a change, for a pubkey that is not 32 bytes of hex', async () => {
      for (const params of [[], ['abc'], [ALICE, 5], [ALICE, 'why', 'extra'], [{}]]) {
        const response = await call('banpubkey', params)

        expect(response.status).to.equal(200)
        expect(response.data.error, JSON.stringify(params)).to.be.a('string')
      }

      expect((await call('listbannedpubkeys')).data.result).to.deep.equal([])
    })

    describe('event kinds', () => {
      it('disallows a kind and lists it, and allows another and lists it', async () => {
        expect((await call('disallowkind', [4])).data).to.deep.equal({ result: true })
        expect((await call('allowkind', [1])).data).to.deep.equal({ result: true })

        expect((await call('listdisallowedkinds')).data).to.deep.equal({ result: [4] })
        expect((await call('listallowedkinds')).data).to.deep.equal({ result: [1] })
      })

      it('takes a kind off the allow list when it is disallowed, and off the disallow list when it is allowed', async () => {
        await call('allowkind', [7])
        await call('disallowkind', [7])

        expect((await call('listallowedkinds')).data.result).to.deep.equal([])
        expect((await call('listdisallowedkinds')).data.result).to.deep.equal([7])

        await call('allowkind', [7])

        expect((await call('listdisallowedkinds')).data.result).to.deep.equal([])
        expect((await call('listallowedkinds')).data.result).to.deep.equal([7])
      })

      it('lists a kind once, however often it is added, and keeps the others', async () => {
        await call('disallowkind', [4])
        await call('disallowkind', [5])
        await call('disallowkind', [4])

        expect((await call('listdisallowedkinds')).data.result)
          .to.have.members([4, 5])
          .and.have.length(2)
      })

      it('lists no kind range, and leaves one in the settings alone', async () => {
        saveSettings({
          ...loadDefaults(),
          limits: { event: { kind: { whitelist: [[100, 200], 1], blacklist: [[300, 400]] } } },
        } as any)

        await call('disallowkind', [4])

        expect((await call('listallowedkinds')).data.result).to.deep.equal([1])
        expect((await call('listdisallowedkinds')).data.result).to.deep.equal([4])
        expect(readAdminModerationLimits().kind).to.deep.equal({
          whitelist: [[100, 200], 1],
          blacklist: [[300, 400], 4],
        })
      })

      it('answers an error, not a change, for a kind that is not a whole number from 0 to 65535', async () => {
        for (const params of [[], ['4'], [4.5], [-1], [65536], [null], [4, 5], [{}]]) {
          const response = await call('disallowkind', params)

          expect(response.status).to.equal(200)
          expect(response.data.error, JSON.stringify(params)).to.be.a('string')
        }

        expect((await call('listdisallowedkinds')).data.result).to.deep.equal([])
      })
    })

    describe('relay information', () => {
      const saved = () => readAdminModerationLimits() && loadMergedSettings().info

      it('changes the name, description and icon', async () => {
        expect((await call('changerelayname', ['My relay'])).data).to.deep.equal({ result: true })
        expect((await call('changerelaydescription', ['Notes for friends'])).data).to.deep.equal({ result: true })
        expect((await call('changerelayicon', ['https://example.com/icon.png'])).data).to.deep.equal({ result: true })

        expect(saved()).to.include({
          name: 'My relay',
          description: 'Notes for friends',
          icon: 'https://example.com/icon.png',
        })
      })

      it('keeps the other settings of the section, and trims the value', async () => {
        await call('changerelayname', ['  Padded  '])

        expect(saved()).to.include({ name: 'Padded' })
        expect(saved().relay_url).to.equal(loadDefaults().info.relay_url)
      })

      it('takes the description and the icon off with an empty string', async () => {
        await call('changerelaydescription', ['text'])
        await call('changerelayicon', ['https://example.com/icon.png'])
        await call('changerelaydescription', [''])
        await call('changerelayicon', ['  '])

        expect(saved()).to.include({ description: '', icon: '' })
      })

      it('answers an error, and changes nothing, for a bad value', async () => {
        const before = saved()
        const cases: Array<[string, unknown[]]> = [
          ['changerelayname', ['']],
          ['changerelayname', ['x'.repeat(257)]],
          ['changerelayname', [5]],
          ['changerelayname', []],
          ['changerelayname', ['a', 'b']],
          ['changerelaydescription', ['x'.repeat(4097)]],
          ['changerelayicon', ['javascript:alert(1)']],
          ['changerelayicon', ['data:image/png;base64,AAAA']],
          ['changerelayicon', ['not a url']],
          ['changerelayicon', ['https://example.com/' + 'x'.repeat(2048)]],
        ]

        for (const [method, params] of cases) {
          const response = await call(method, params)

          expect(response.status).to.equal(200)
          expect(response.data.error, `${method} ${JSON.stringify(params)}`).to.be.a('string')
        }

        expect(saved()).to.deep.equal(before)
      })
    })

    it('answers an error for a method it does not support', async () => {
      const response = await call('listeventsneedingmoderation', [])

      expect(response.status).to.equal(200)
      expect(response.data.error).to.equal('unsupported method: listeventsneedingmoderation')
    })

    it('does not run a method named after an Object property', async () => {
      for (const method of ['constructor', '__proto__', 'toString', 'hasOwnProperty']) {
        expect((await call(method)).data.error).to.equal(`unsupported method: ${method}`)
      }
    })

    it('answers 400 for a body that is not an RPC request', async () => {
      for (const body of ['{', '[]', '{"method":"supportedmethods"}', '{"method":5,"params":[]}']) {
        const response = await axios.post(baseUrl + '/', body, {
          headers: { 'content-type': NIP86, authorization: await authorization(body) },
          validateStatus: () => true,
        })

        expect(response.status, body).to.equal(400)
        expect(response.data.error).to.be.a('string')
      }
    })

    it('answers 413 for a body over 64 KB', async () => {
      const body = JSON.stringify({ method: 'banpubkey', params: [ALICE, 'x'.repeat(70_000)] })
      const response = await axios.post(baseUrl + '/', body, {
        headers: { 'content-type': NIP86, authorization: await authorization(body) },
        validateStatus: () => true,
      })

      expect(response.status).to.equal(413)
    })
  })
})
