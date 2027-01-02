import { After, Given, Then, When } from '@cucumber/cucumber'
import axios from 'axios'
import chai from 'chai'
import { lookup } from 'dns/promises'
import Sinon from 'sinon'
import { Settings } from '../../../../src/@types/settings'
import { GetAdminOpsNip05VerificationsController } from '../../../../src/controllers/admin/get-ops-nip05-verifications-controller'
import { PostAdminOpsNip05ReverifyController } from '../../../../src/controllers/admin/post-ops-nip05-reverify-controller'
import { getMasterDbClient } from '../../../../src/database/client'
import { Nip05VerificationRepository } from '../../../../src/repositories/nip05-verification-repository'
import { Nip05VerificationOutcome, verifyNip05Identifier } from '../../../../src/utils/nip05'
import { SettingsStatic } from '../../../../src/utils/settings'
import { ConnectProxy, ConnectProxyBehaviour } from '../support/connect-proxy'

const { expect } = chai

// The pubkeys `test/integration/wiremock/mappings` answers with.
const POINTED_AT: Record<string, string> = {
  alice: 'a'.repeat(64),
  bob: 'b'.repeat(64),
  redirect: 'd'.repeat(64),
}

// WireMock lists here every request that reached one of the NIP-05 hosts.
const JOURNAL_URL = 'http://wiremock:8080/__admin/requests'

let outcome: Nip05VerificationOutcome
let proxy: ConnectProxy | undefined
let storedPubkey: string | undefined

// What a scenario changed, put back by the `After` hook below. `verifyNip05Identifier` reads `nip05.proxy` and
// `HTTPS_PROXY` on every call, so a step can change them between scenarios.
const proxyVariables = ['HTTPS_PROXY', 'https_proxy'] as const
let savedSettings: Settings | undefined
let savedVariables: Partial<Record<(typeof proxyVariables)[number], string | undefined>> | undefined

const rememberProxyConfiguration = () => {
  savedSettings ??= SettingsStatic.createSettings()
  savedVariables ??= Object.fromEntries(proxyVariables.map((name) => [name, process.env[name]]))
}

const setProxySetting = (proxySetting: 'disabled' | 'pin' | undefined) => {
  rememberProxyConfiguration()
  const { proxy: _previous, ...nip05 } = savedSettings?.nip05 ?? ({} as NonNullable<Settings['nip05']>)
  SettingsStatic._settings = {
    ...(savedSettings as Settings),
    nip05: proxySetting ? { ...nip05, proxy: proxySetting } : nip05,
  }
}

const clearProxyVariables = () => {
  rememberProxyConfiguration()
  for (const name of proxyVariables) {
    delete process.env[name]
  }
}

const clearJournal = () => axios.delete(JOURNAL_URL, { proxy: false })

const journalHosts = async (): Promise<string[]> => {
  const { data } = await axios.get(JOURNAL_URL, { proxy: false })
  return data.requests.map(({ request }: { request: { headers: Record<string, string> } }) => request.headers.Host)
}

const adminSettings = () => ({ nip05: { mode: 'enabled' } }) as Settings

const adminResponse = () => ({
  status: Sinon.stub().returnsThis(),
  setHeader: Sinon.stub().returnsThis(),
  send: Sinon.stub().returnsThis(),
})

After(async () => {
  await proxy?.stop()
  proxy = undefined
  if (storedPubkey) {
    const pubkey = storedPubkey
    storedPubkey = undefined
    await new Nip05VerificationRepository(getMasterDbClient()).deleteByPubkey(pubkey)
  }
  if (savedSettings) {
    SettingsStatic._settings = savedSettings
    savedSettings = undefined
  }
  if (savedVariables) {
    for (const name of proxyVariables) {
      const value = savedVariables[name]
      if (value === undefined) {
        delete process.env[name]
      } else {
        process.env[name] = value
      }
    }
    savedVariables = undefined
  }
})

Given('nip05.proxy is not set', () => {
  setProxySetting(undefined)
})

Given('nip05.proxy is {string}', (value: string) => {
  expect(value).to.be.oneOf(['disabled', 'pin'])
  setProxySetting(value as 'disabled' | 'pin')
})

Given('HTTPS_PROXY is not set', () => {
  clearProxyVariables()
})

const BEHAVIOURS: Record<string, ConnectProxyBehaviour> = {
  'accepts every tunnel': 'accept',
  'answers 403 Forbidden': 'forbidden',
  'answers 502 Bad Gateway': 'bad-gateway',
  'closes the connection': 'close',
}

Given('a CONNECT proxy that {} is set as HTTPS_PROXY', async (behaviour: string) => {
  expect(BEHAVIOURS, behaviour).to.have.property(behaviour)
  clearProxyVariables()
  proxy = await ConnectProxy.start(BEHAVIOURS[behaviour])
  process.env.HTTPS_PROXY = proxy.url
})

Given(
  'an unverified record for {string} with {int} failure(s) is stored',
  async (identifier: string, failureCount: number) => {
    const [name, domain] = identifier.split('@')
    const now = new Date()
    storedPubkey = POINTED_AT[name]
    await new Nip05VerificationRepository(getMasterDbClient()).upsert({
      pubkey: storedPubkey,
      nip05: identifier,
      domain,
      isVerified: false,
      lastVerifiedAt: null,
      lastCheckedAt: now,
      failureCount,
      createdAt: now,
      updatedAt: now,
    })
  },
)

Given('HTTPS_PROXY points at a port nothing listens on', async () => {
  clearProxyVariables()
  process.env.HTTPS_PROXY = await ConnectProxy.unreachableUrl()
})

When('the relay verifies {string} for the pubkey the name points at', async (identifier: string) => {
  await clearJournal()
  outcome = await verifyNip05Identifier(identifier, POINTED_AT[identifier.split('@')[0]])
})

When('the relay verifies {string} for a pubkey the name does not point at', async (identifier: string) => {
  await clearJournal()
  outcome = await verifyNip05Identifier(identifier, 'c'.repeat(64))
})

When('the admin asks for a new check of that record', async () => {
  await clearJournal()
  const response = adminResponse()
  const controller = new PostAdminOpsNip05ReverifyController(
    new Nip05VerificationRepository(getMasterDbClient()),
    adminSettings,
  )
  await controller.handleRequest({ params: { pubkey: storedPubkey } } as any, response as any)
  Sinon.assert.calledOnceWithExactly(response.status, 200)
})

Then('the NIP-05 outcome is {string}', (status: string) => {
  expect(outcome.status, JSON.stringify(outcome)).to.equal(status)
})

Then('the NIP-05 error is about the certificate not matching the name', () => {
  expect(outcome.status).to.equal('error')
  expect((outcome as { reason: string }).reason, JSON.stringify(outcome)).to.match(/altnames|does not match/i)
})

Then('the NIP-05 error names the proxy', () => {
  expect(outcome.status).to.equal('error')
  expect((outcome as { reason: string }).reason).to.include(new URL(process.env.HTTPS_PROXY as string).host)
})

Then('{string} received {int} request(s)', async (host: string, count: number) => {
  expect(await journalHosts()).to.deep.equal(Array(count).fill(host))
})

// A relay that went around the failed proxy would leave its request here.
Then('no request reached a NIP-05 host', async () => {
  expect(await journalHosts()).to.deep.equal([])
})

Then('the proxy was not asked for any tunnel', () => {
  expect(proxy?.targets).to.deep.equal([])
})

// The address Docker gave the host, read here so the scenarios do not depend on the subnet's numbering.
Then('the proxy was asked for a tunnel to {string} by its address only', async (host: string) => {
  const { address } = await lookup(host, { family: 4 })
  expect(proxy?.targets).to.deep.equal([`${address}:443`])
})

Then(
  'the proxy was asked for tunnels to {string} and {string} by their addresses only',
  async (first: string, second: string) => {
    const targets = await Promise.all(
      [first, second].map(async (host) => `${(await lookup(host, { family: 4 })).address}:443`),
    )
    expect(proxy?.targets).to.deep.equal(targets)
  },
)

Then(
  /^the admin list shows that record as (verified|not verified) with (\d+) failures?$/,
  async (verified: string, failureCount: string) => {
    const response = adminResponse()
    const controller = new GetAdminOpsNip05VerificationsController(
      new Nip05VerificationRepository(getMasterDbClient()),
      adminSettings,
    )
    await controller.handleRequest({ query: { domain: 'nip05.test' } } as any, response as any)

    const { verifications } = response.send.firstCall.args[0]
    const record = verifications.find(({ pubkey }: { pubkey: string }) => pubkey === storedPubkey)
    expect(record).to.include({ isVerified: verified === 'verified', failureCount: Number(failureCount) })
  },
)
