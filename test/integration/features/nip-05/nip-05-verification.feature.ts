import { After, Given, Then, When } from '@cucumber/cucumber'
import chai from 'chai'
import { lookup } from 'dns/promises'
import { Settings } from '../../../../src/@types/settings'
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

let outcome: Nip05VerificationOutcome
let proxy: ConnectProxy | undefined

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

After(async () => {
  await proxy?.stop()
  proxy = undefined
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

Given('HTTPS_PROXY points at a port nothing listens on', async () => {
  clearProxyVariables()
  process.env.HTTPS_PROXY = await ConnectProxy.unreachableUrl()
})

When('the relay verifies {string} for the pubkey the name points at', async (identifier: string) => {
  outcome = await verifyNip05Identifier(identifier, POINTED_AT[identifier.split('@')[0]])
})

When('the relay verifies {string} for a pubkey the name does not point at', async (identifier: string) => {
  outcome = await verifyNip05Identifier(identifier, 'c'.repeat(64))
})

Then('the NIP-05 outcome is {string}', (status: string) => {
  expect(outcome.status, JSON.stringify(outcome)).to.equal(status)
})

Then('the NIP-05 error is about the certificate not matching the name', () => {
  expect(outcome.status).to.equal('error')
  expect((outcome as { reason: string }).reason, JSON.stringify(outcome)).to.match(/altnames|does not match/i)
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
