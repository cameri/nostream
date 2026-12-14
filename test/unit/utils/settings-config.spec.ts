import { expect } from 'chai'
import fs from 'fs'
import os from 'os'
import path from 'path'
import { mergeDeepRight } from 'ramda'
import Sinon from 'sinon'
import yaml from 'js-yaml'

import {
  ensureSettingsExists,
  getSettingsBackupDir,
  loadUserSettings,
  restoreSettingsBackup,
  saveSettings,
  toCategoryLabel,
  getByPath,
  getTopLevelSettingCategories,
  loadDefaults,
  MAX_SETTINGS_PATH_INDEX,
  parseTypedValue,
  parseValue,
  SettingsPathError,
  setByPath,
  validatePathAgainstDefaults,
  validateSettings,
  withSettingsWriteLock,
} from '../../../src/utils/settings-config'
import { getSettingsFilePath, getSettingsWriteLockPath } from '../../../src/utils/settings-paths'
import {
  DEFAULT_WOT_MAX_EDGES,
  DEFAULT_WOT_MAX_FOLLOW_LIST_READS,
  DEFAULT_WOT_MAX_PUBKEYS,
  DEFAULT_WOT_MIN_REBUILD_INTERVAL_SECONDS,
} from '../../../src/services/wot-graph-service'
import { toBech32 } from '../../../src/utils/transform'
import {
  getGuidedSettingCategory,
  getGuidedSettingField,
  guidedSettingCategories,
  requireNonEmptySettingValue,
  requireSafeNonNegativeIntegerSettingValue,
  requireSafePositiveIntegerSettingValue,
} from '../../../src/utils/settings-guided-schema'

describe('settings-config', () => {
  it('parses primitive values', () => {
    expect(parseValue('true')).to.equal(true)
    expect(parseValue('false')).to.equal(false)
    expect(parseValue('42')).to.equal(42)
    expect(parseValue('42n')).to.equal(42n)
    expect(parseValue('null')).to.equal(null)
    expect(parseValue('hello')).to.equal('hello')
  })

  it('parses typed json values', () => {
    expect(parseTypedValue('{"enabled":true}', 'json')).to.deep.equal({ enabled: true })
    expect(parseTypedValue('[1,2,3]', 'json')).to.deep.equal([1, 2, 3])
    expect(() => parseTypedValue('{', 'json')).to.throw('Invalid JSON value')
  })

  it('sets and gets dot-path values', () => {
    const input = {
      payments: {
        enabled: false,
      },
    }

    const updated = setByPath(input as any, 'payments.enabled', true)

    expect(getByPath(updated, 'payments.enabled')).to.equal(true)
    expect(getByPath(updated, 'payments')).to.deep.equal({ enabled: true })
    expect(getByPath(updated, 'payments.processor')).to.equal(undefined)
  })

  it('supports indexed path syntax', () => {
    const input = {
      limits: {
        event: {
          content: [
            {
              maxLength: 100,
            },
          ],
        },
      },
    }

    const updated = setByPath(input as any, 'limits.event.content[0].maxLength', 500)

    expect(getByPath(updated, 'limits.event.content[0].maxLength')).to.equal(500)
  })

  it('rejects malformed path syntax', () => {
    expect(() => setByPath({} as any, 'payments[]', true)).to.throw('Invalid path segment')
  })

  it('rejects reserved prototype-pollution path keys', () => {
    for (const path of ['__proto__.enabled', 'constructor.enabled', 'prototype.enabled']) {
      expect(() => setByPath({ payments: { enabled: false } } as any, path, true)).to.throw('Invalid path segment')
      expect(() => getByPath({ payments: { enabled: false } }, path)).to.throw('Invalid path segment')
    }
  })

  it('validates known paths against defaults', () => {
    expect(validatePathAgainstDefaults('payments.enabled')).to.deep.equal([])
    expect(validatePathAgainstDefaults('limits.event.content[0].maxLength')).to.deep.equal([])

    const issues = validatePathAgainstDefaults('payments.fakeField')
    expect(issues[0].message).to.include('does not exist')
  })

  it('updates an existing array index and appends at the end of an array', () => {
    const input = { limits: { event: { content: [{ maxLength: 100 }] } } }

    const updated = setByPath(input as any, 'limits.event.content[0].maxLength', 500)
    const appended = setByPath(updated, 'limits.event.content[1].maxLength', 200)
    const created = setByPath({} as any, 'dvm.workers[0].enabled', true)

    expect(getByPath(appended, 'limits.event.content')).to.deep.equal([{ maxLength: 500 }, { maxLength: 200 }])
    expect(getByPath(created, 'dvm.workers')).to.deep.equal([{ enabled: true }])
  })

  it('refuses an array index past the end of an array without growing it', () => {
    const input = { limits: { event: { content: [{ maxLength: 100 }] } } }

    for (const path of ['limits.event.content[2].maxLength', 'limits.event.content[2000000000]']) {
      let error: unknown
      try {
        setByPath(input as any, path, 1)
      } catch (caught) {
        error = caught
      }

      expect(error).to.be.instanceOf(SettingsPathError)
      expect((error as SettingsPathError).path).to.equal(path)
      expect((error as SettingsPathError).message).to.include('append at index 1')
    }

    expect(() => setByPath({} as any, 'dvm.workers[2000000000].enabled', true)).to.throw(SettingsPathError)
    expect(input.limits.event.content).to.deep.equal([{ maxLength: 100 }])
  })

  it('starts an indexed write from the effective array when the settings do not hold that array', () => {
    const effective = {
      limits: {
        event: {
          content: [
            { description: 'kinds 0-10', maxLength: 100, kinds: [[0, 10]] },
            { description: 'kinds 11-39', maxLength: 200, kinds: [[11, 39]] },
          ],
        },
      },
    }

    const second = setByPath({} as any, 'limits.event.content[1].maxLength', 500, effective)
    const first = setByPath({ limits: { event: {} } } as any, 'limits.event.content[0].maxLength', 50, effective)

    expect(getByPath(second, 'limits.event.content')).to.deep.equal([
      { description: 'kinds 0-10', maxLength: 100, kinds: [[0, 10]] },
      { description: 'kinds 11-39', maxLength: 500, kinds: [[11, 39]] },
    ])
    expect(getByPath(first, 'limits.event.content')).to.deep.equal([
      { description: 'kinds 0-10', maxLength: 50, kinds: [[0, 10]] },
      { description: 'kinds 11-39', maxLength: 200, kinds: [[11, 39]] },
    ])
    expect(effective.limits.event.content[1].maxLength).to.equal(200)
  })

  it('writes into an array the settings already hold, and refuses an index past the end of the effective array', () => {
    const effective = { limits: { event: { content: [{ maxLength: 100 }, { maxLength: 200 }] } } }

    const updated = setByPath(
      { limits: { event: { content: [{ maxLength: 300 }] } } } as any,
      'limits.event.content[0].maxLength',
      400,
      effective,
    )

    expect(getByPath(updated, 'limits.event.content')).to.deep.equal([{ maxLength: 400 }])
    expect(() => setByPath({} as any, 'limits.event.content[3].maxLength', 1, effective))
      .to.throw(SettingsPathError)
      .with.property('message')
      .that.includes('append at index 2')
  })

  it('keeps the rest of a default array when a guided field writes one of its fields', () => {
    const defaults = loadDefaults() as any

    for (const [path, value] of [
      ['limits.event.content[1].maxLength', 50000],
      ['payments.feeSchedules.admission[0].enabled', true],
    ] as const) {
      const saved = setByPath({} as any, path, value, defaults)
      const reloaded = mergeDeepRight(defaults, saved) as any
      const arrayPath = path.slice(0, path.lastIndexOf('['))
      const expected = setByPath(defaults, path, value)

      expect(getByPath(reloaded, arrayPath)).to.deep.equal(getByPath(expected, arrayPath))
      expect(getByPath(reloaded, path)).to.equal(value)
      expect(validateSettings(reloaded).filter((issue) => issue.path.startsWith(arrayPath))).to.deep.equal([])
    }
  })

  it('does not copy a default into a nested array of a rule the settings hold', () => {
    const defaults = {
      limits: { event: { rateLimits: [{ period: 60000, rate: 720, kinds: [[3, 40, 41]] }] } },
    } as any
    const settings = { limits: { event: { rateLimits: [{ period: 1000, rate: 5 }] } } } as any

    const next = setByPath(settings, 'limits.event.rateLimits[0].kinds[0]', 1, defaults) as any

    expect(next.limits.event.rateLimits[0]).to.deep.equal({ period: 1000, rate: 5, kinds: [1] })
  })

  it('rejects an out-of-range array index as a path validation issue', () => {
    expect(validatePathAgainstDefaults(`limits.event.content[${MAX_SETTINGS_PATH_INDEX}].maxLength`)).to.deep.equal([])

    for (const path of [
      `limits.event.content[${MAX_SETTINGS_PATH_INDEX + 1}].maxLength`,
      'limits.event.content[2000000000].maxLength',
      'limits.event.content[99999999999999999999].maxLength',
    ]) {
      const issues = validatePathAgainstDefaults(path)
      expect(issues).to.have.length(1)
      expect(issues[0].path).to.equal(path)
      expect(issues[0].message).to.include(`from 0 to ${MAX_SETTINGS_PATH_INDEX}`)
    }
  })

  it('validates basic required fields', () => {
    const issues = validateSettings({} as any)

    expect(issues.some((issue) => issue.path === 'info.relay_url')).to.equal(true)
    expect(issues.some((issue) => issue.path === 'network')).to.equal(true)
  })

  describe('peering settings', () => {
    const withPeering = (peering: unknown) =>
      ({
        info: {
          relay_url: 'wss://relay.example.com',
          name: 'Test Relay',
          pubkey: 'abcd',
          contact: 'test@example.com',
        },
        network: { maxPayloadSize: 1024 },
        payments: { enabled: true, processor: 'lnbits' },
        peering,
      }) as any

    const peeringIssues = (peering: unknown) =>
      validateSettings(withPeering(peering)).filter((issue) => issue.path.startsWith('peering'))

    const settlementFreePeering = {
      enabled: true,
      contact: 'mailto:peering@relay.example.com',
      scopes: [{ kinds: [1, 6, [10000, 19999]], windowSeconds: 3600 }],
      terms: [],
    }

    it('accepts a settlement-free configuration', () => {
      expect(peeringIssues(settlementFreePeering)).to.deep.equal([])
    })

    it('accepts a paid configuration with absolute and rolling scopes', () => {
      expect(
        peeringIssues({
          ...settlementFreePeering,
          minRequestPowDifficulty: 20,
          scopes: [
            { kinds: [1], since: 1700000000, until: 1800000000 },
            { kinds: [3], windowSeconds: 3600 },
          ],
          terms: [{ amount: 21000, unit: 'msats', period: 2592000 }],
        }),
      ).to.deep.equal([])
    })

    it('accepts a disabled configuration without scopes or contact details', () => {
      expect(peeringIssues({ enabled: false })).to.deep.equal([])
    })

    it('rejects an enabled configuration without scopes', () => {
      const issues = peeringIssues({ ...settlementFreePeering, scopes: [] })

      expect(issues.some((issue) => issue.path === 'peering.scopes')).to.equal(true)
      expect(issues[0].message).to.include('at least one scope')
    })

    it('rejects an enabled configuration without contact or endpoint', () => {
      const issues = peeringIssues({ ...settlementFreePeering, contact: '', endpoint: '' })

      expect(issues.some((issue) => issue.path === 'peering.contact')).to.equal(true)
      expect(issues[0].message).to.include('contact or endpoint')
    })

    it('rejects an unprefixed endpoint', () => {
      const issues = peeringIssues({ ...settlementFreePeering, endpoint: 'relay.example.com' })

      expect(issues.some((issue) => issue.path === 'peering.endpoint')).to.equal(true)
    })

    it('rejects a contact that is not a URI', () => {
      const issues = peeringIssues({ ...settlementFreePeering, contact: 'not-a-uri' })

      expect(issues.some((issue) => issue.path === 'peering.contact')).to.equal(true)
      expect(issues.find((issue) => issue.path === 'peering.contact')?.message).to.include('valid URI')
    })

    it('accepts a mailto contact and ignores a whitespace-only endpoint', () => {
      expect(peeringIssues({ ...settlementFreePeering, endpoint: '   ' })).to.deep.equal([])
    })

    it('rejects an empty kinds list', () => {
      const issues = peeringIssues({ ...settlementFreePeering, scopes: [{ kinds: [] }] })

      expect(issues.some((issue) => issue.path === 'peering.scopes[0].kinds')).to.equal(true)
    })

    it('rejects event kinds outside the NIP-01 range', () => {
      const issues = peeringIssues({ ...settlementFreePeering, scopes: [{ kinds: [65536] }] })

      expect(issues.some((issue) => issue.path === 'peering.scopes[0].kinds[0]')).to.equal(true)
    })

    it('rejects an inverted kinds range', () => {
      const issues = peeringIssues({ ...settlementFreePeering, scopes: [{ kinds: [[100, 1]] }] })

      expect(issues.some((issue) => issue.path === 'peering.scopes[0].kinds[0]')).to.equal(true)
    })

    it('rejects since later than until', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        scopes: [{ kinds: [1], since: 200, until: 100 }],
      })

      expect(issues.some((issue) => issue.path === 'peering.scopes[0]')).to.equal(true)
    })

    it('rejects a rolling window combined with since or until', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        scopes: [{ kinds: [1], windowSeconds: 3600, since: 100 }],
      })

      expect(issues.some((issue) => issue.path === 'peering.scopes[0]')).to.equal(true)
    })

    it('rejects unknown scope keys', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        scopes: [{ kinds: [1], sinceSeconds: 3600 }],
      })

      expect(issues.some((issue) => issue.path === 'peering.scopes[0].sinceSeconds')).to.equal(true)
    })

    it('rejects malformed terms', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        terms: [{ amount: -1, unit: '', period: 0 }],
      })

      expect(issues.some((issue) => issue.path === 'peering.terms[0].amount')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.terms[0].unit')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.terms[0].period')).to.equal(true)
    })

    it('rejects unknown term keys', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        terms: [{ amount: 1, unit: 'msats', period: 1, currency: 'btc' }],
      })

      expect(issues.some((issue) => issue.path === 'peering.terms[0].currency')).to.equal(true)
    })

    it('rejects a paid msat term that is not a whole number of satoshis', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        terms: [{ amount: 1500, unit: 'msats', period: 2592000 }],
      })

      expect(issues.some((issue) => issue.path === 'peering.terms[0].amount')).to.equal(true)
    })

    it('rejects a paid term in an unsupported unit', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        terms: [{ amount: 1, unit: 'usd', period: 2592000 }],
      })

      expect(issues.some((issue) => issue.path === 'peering.terms[0].unit')).to.equal(true)
    })

    it('rejects more than one paid term', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        terms: [
          { amount: 21000, unit: 'msats', period: 2592000 },
          { amount: 42000, unit: 'msats', period: 2592000 },
        ],
      })

      expect(issues.some((issue) => issue.path === 'peering.terms')).to.equal(true)
      expect(issues.find((issue) => issue.path === 'peering.terms')?.message).to.include('only one paid')
    })

    it('rejects paid terms while payments are disabled', () => {
      const issues = validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        network: { maxPayloadSize: 1024 },
        peering: {
          ...settlementFreePeering,
          terms: [{ amount: 21000, unit: 'msats', period: 2592000 }],
        },
      } as any)

      expect(issues.some((issue) => issue.path === 'peering.terms')).to.equal(true)
      expect(issues.find((issue) => issue.path === 'peering.terms')?.message).to.include('payments must be enabled')
    })

    it('accepts buyer budgets when payments are enabled', () => {
      const issues = validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        payments: { enabled: true },
        network: { maxPayloadSize: 1024 },
        peering: {
          ...settlementFreePeering,
          autoPay: {
            enabled: true,
            globalBudget: { amount: 100000, unit: 'sats', period: 2592000 },
          },
          peers: [
            {
              pubkey: 'a'.repeat(64),
              relayUrl: 'wss://peer.example.com',
              budget: { amount: 10000, unit: 'sats', period: 2592000 },
            },
          ],
        },
      } as any)

      expect(issues.filter((issue) => issue.path.startsWith('peering'))).to.deep.equal([])
    })

    it('rejects malformed buyer budgets', () => {
      const issues = validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        payments: { enabled: true },
        network: { maxPayloadSize: 1024 },
        peering: {
          ...settlementFreePeering,
          autoPay: {
            enabled: true,
            globalBudget: { amount: 0.5, unit: 'usd', period: 0, extra: true },
          },
          peers: [
            {
              pubkey: 'a'.repeat(64),
              relayUrl: 'wss://peer.example.com',
              budget: { amount: 0, unit: 'msats', period: 2592000 },
            },
          ],
        },
      } as any)

      expect(issues.some((issue) => issue.path === 'peering.autoPay.globalBudget.amount')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.autoPay.globalBudget.unit')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.autoPay.globalBudget.period')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.autoPay.globalBudget.extra')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.peers[0].budget.amount')).to.equal(true)
    })

    it('accepts a zero global budget as no cap', () => {
      const issues = validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        payments: { enabled: true },
        network: { maxPayloadSize: 1024 },
        peering: {
          ...settlementFreePeering,
          autoPay: {
            enabled: true,
            globalBudget: { amount: 0, unit: 'sats', period: 2592000 },
          },
        },
      } as any)

      expect(issues.filter((issue) => issue.path.startsWith('peering'))).to.deep.equal([])
    })

    it('rejects auto-pay while payments are disabled', () => {
      const issues = validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        network: { maxPayloadSize: 1024 },
        peering: {
          ...settlementFreePeering,
          autoPay: { enabled: true },
        },
      } as any)

      expect(issues.some((issue) => issue.path === 'peering.autoPay.enabled')).to.equal(true)
    })

    it('rejects a proof-of-work requirement above the NIP-13 maximum', () => {
      const issues = peeringIssues({ ...settlementFreePeering, minRequestPowDifficulty: 257 })

      expect(issues.some((issue) => issue.path === 'peering.minRequestPowDifficulty')).to.equal(true)
    })

    it('rejects an unknown owner attestation policy', () => {
      const issues = peeringIssues({ ...settlementFreePeering, ownerAttestation: 'sometimes' })

      expect(issues.some((issue) => issue.path === 'peering.ownerAttestation')).to.equal(true)
    })

    it('rejects a non-boolean configured-peer PoW waiver', () => {
      const issues = peeringIssues({ ...settlementFreePeering, waiveRequestPowForConfiguredPeers: 'yes' })

      expect(issues.some((issue) => issue.path === 'peering.waiveRequestPowForConfiguredPeers')).to.equal(true)
    })

    it('validates an optional peer owner pubkey', () => {
      expect(
        peeringIssues({
          ...settlementFreePeering,
          peers: [{ pubkey: 'a'.repeat(64), relayUrl: 'wss://peer.example.com', ownerPubkey: 'b'.repeat(64) }],
        }),
      ).to.deep.equal([])

      const issues = peeringIssues({
        ...settlementFreePeering,
        peers: [{ pubkey: 'a'.repeat(64), relayUrl: 'wss://peer.example.com', ownerPubkey: 'nope' }],
      })
      expect(issues.some((issue) => issue.path === 'peering.peers[0].ownerPubkey')).to.equal(true)
    })

    it('requires a positive settlement failure threshold', () => {
      expect(peeringIssues({ ...settlementFreePeering, settlementFailureThreshold: 3 })).to.deep.equal([])

      const issues = peeringIssues({ ...settlementFreePeering, settlementFailureThreshold: 0 })
      expect(issues.some((issue) => issue.path === 'peering.settlementFailureThreshold')).to.equal(true)
    })

    it('accepts configured peers by hex or npub', () => {
      expect(
        peeringIssues({
          ...settlementFreePeering,
          peers: [
            { pubkey: 'a'.repeat(64), relayUrl: 'wss://peer.example.com' },
            { pubkey: toBech32('npub')('b'.repeat(64)), relayUrl: 'wss://peer-two.example.com', enabled: false },
          ],
        }),
      ).to.deep.equal([])
    })

    it('rejects a peer pubkey that is not a 32-byte key', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        peers: [{ pubkey: 'not-a-pubkey', relayUrl: 'wss://peer.example.com' }],
      })

      expect(issues.some((issue) => issue.path === 'peering.peers[0].pubkey')).to.equal(true)
    })

    it('rejects a peer URL that is not ws or wss', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        peers: [{ pubkey: 'a'.repeat(64), relayUrl: 'https://peer.example.com' }],
      })

      expect(issues.some((issue) => issue.path === 'peering.peers[0].relayUrl')).to.equal(true)
    })

    it('rejects the same peer pubkey in hex and npub form', () => {
      const pubkey = 'a'.repeat(64)
      const issues = peeringIssues({
        ...settlementFreePeering,
        peers: [
          { pubkey, relayUrl: 'wss://peer.example.com' },
          { pubkey: toBech32('npub')(pubkey), relayUrl: 'wss://peer.example.com' },
        ],
      })

      expect(issues.some((issue) => issue.path === 'peering.peers[1].pubkey')).to.equal(true)
    })

    it('rejects unknown peer keys and a non-boolean enabled flag', () => {
      const issues = peeringIssues({
        ...settlementFreePeering,
        peers: [{ pubkey: 'a'.repeat(64), relayUrl: 'wss://peer.example.com', note: 'x', enabled: 'yes' }],
      })

      expect(issues.some((issue) => issue.path === 'peering.peers[0].note')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'peering.peers[0].enabled')).to.equal(true)
    })
  })

  it('rejects invalid nip66 history retention settings', () => {
    const issues = validateSettings({
      info: { relay_url: 'wss://test.relay', name: 'test' },
      network: {},
      nip66: { historyRetentionRuns: 0, historyRetentionHours: 0 },
    } as any)

    expect(issues.some((issue) => issue.path === 'nip66.historyRetentionRuns')).to.equal(true)
    expect(issues.some((issue) => issue.path === 'nip66.historyRetentionHours')).to.equal(false)
  })

  it('rejects non-finite nip66 historyRetentionRuns', () => {
    const issues = validateSettings({
      info: { relay_url: 'wss://test.relay', name: 'test' },
      network: {},
      nip66: { historyRetentionRuns: Number.POSITIVE_INFINITY },
    } as any)

    expect(issues.some((issue) => issue.path === 'nip66.historyRetentionRuns')).to.equal(true)
  })

  it('accepts a relay_url with a valid ws/wss/http/https absolute URL', () => {
    for (const relay_url of [
      'ws://nostream.example.com:8008',
      'wss://nostream.example.com',
      'http://localhost:8008',
      'http://nostream.example.com',
      'https://nostream.example.com',
      'https://nostream.example.com:8443',
      'ws://[::1]:8008',
      'wss://127.0.0.1',
    ]) {
      const issues = validateSettings({ info: { relay_url, name: 'test' } } as any)

      expect(
        issues.filter((issue) => issue.path === 'info.relay_url'),
        `expected ${relay_url} to pass`,
      ).to.be.empty
    }
  })

  it('rejects a relay_url that is not a valid absolute URL', () => {
    const issues = validateSettings({ info: { relay_url: 'nostream.example.com', name: 'test' } } as any)

    expect(
      issues.some(
        (issue) => issue.path === 'info.relay_url' && issue.message === 'relay_url must be a valid absolute URL',
      ),
    ).to.equal(true)
  })

  it('rejects a scheme-only relay_url with no host', () => {
    const issues = validateSettings({ info: { relay_url: 'localhost:8008', name: 'test' } } as any)

    expect(
      issues.some(
        (issue) => issue.path === 'info.relay_url' && issue.message === 'relay_url must include a valid host',
      ),
    ).to.equal(true)
  })

  it('rejects a relay_url whose protocol is not ws/wss/http/https', () => {
    for (const relay_url of [
      'ftp://nostream.example.com',
      'gopher://nostream.example.com:70',
      'whttp://nostream.example.com',
    ]) {
      const issues = validateSettings({ info: { relay_url, name: 'test' } } as any)

      expect(
        issues.some(
          (issue) =>
            issue.path === 'info.relay_url' && issue.message === 'relay_url must use ws, wss, http, or https protocol',
        ),
        `expected ${relay_url} to be rejected for protocol`,
      ).to.equal(true)
    }
  })

  describe('nip05.proxy', () => {
    const withNip05 = (nip05: Record<string, unknown>) =>
      validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        network: { maxPayloadSize: 1024 },
        nip05,
      } as any).filter((issue) => issue.path.startsWith('nip05'))

    it('accepts disabled, pin and no value', () => {
      expect(withNip05({ mode: 'disabled', proxy: 'disabled' })).to.deep.equal([])
      expect(withNip05({ mode: 'disabled', proxy: 'pin' })).to.deep.equal([])
      expect(withNip05({ mode: 'disabled' })).to.deep.equal([])
    })

    it('rejects any other value', () => {
      const issues = withNip05({ mode: 'disabled', proxy: 'env' })

      expect(issues).to.deep.equal([{ path: 'nip05.proxy', message: 'proxy must be disabled or pin' }])
    })
  })

  describe('pubkey lists', () => {
    const hex = 'ab'.repeat(32)
    const withLimits = (event: Record<string, unknown>) =>
      validateSettings({
        info: { relay_url: 'wss://relay.example.com', name: 'Test Relay' },
        network: { maxPayloadSize: 1024 },
        limits: { event },
      } as any).filter((issue) => issue.path.startsWith('limits.event'))

    it('accepts lists of 64-character lowercase hex pubkeys, and settings without lists', () => {
      expect(
        withLimits({ pubkey: { blacklist: [hex], whitelist: [hex] }, whitelists: { pubkeys: [hex] } }),
      ).to.deep.equal([])
      expect(withLimits({})).to.deep.equal([])
      expect(withLimits({ pubkey: { blacklist: [] } })).to.deep.equal([])
    })

    it('rejects an uppercase pubkey, which would never match an event and so would not ban anybody', () => {
      const issues = withLimits({ pubkey: { blacklist: [hex, hex.toUpperCase()] } })

      expect(issues).to.have.length(1)
      expect(issues[0].path).to.equal('limits.event.pubkey.blacklist[1]')
      expect(issues[0].message).to.include('lowercase hex')
    })

    it('rejects entries that are not 64 hex characters, such as an npub, a short key or a number', () => {
      const issues = withLimits({
        pubkey: { whitelist: ['npub1' + 'q'.repeat(58), 'ab'.repeat(31)] },
        whitelists: { pubkeys: [123, ` ${hex}`] },
      })

      expect(issues.map((issue) => issue.path)).to.have.members([
        'limits.event.pubkey.whitelist[0]',
        'limits.event.pubkey.whitelist[1]',
        'limits.event.whitelists.pubkeys[0]',
        'limits.event.whitelists.pubkeys[1]',
      ])
    })
  })

  describe('rate limit period validation', () => {
    const baseSettings = () =>
      ({
        info: { relay_url: 'wss://test.relay', name: 'test' },
        network: {},
      }) as any

    const nonPositivePeriodCases: { issuePath: string; limits: Record<string, unknown> }[] = [
      {
        issuePath: 'limits.event.rateLimits[0].period',
        limits: { event: { rateLimits: [{ period: 0, rate: 1 }] } },
      },
      {
        issuePath: 'limits.message.rateLimits[0].period',
        limits: { message: { rateLimits: [{ period: 0, rate: 1 }] } },
      },
      {
        issuePath: 'limits.peer.message.rateLimits[0].period',
        limits: { peer: { message: { rateLimits: [{ period: 0, rate: 1 }] } } },
      },
      {
        issuePath: 'limits.peer.request.rateLimits[0].period',
        limits: { peer: { request: { rateLimits: [{ period: 0, rate: 1 }] } } },
      },
      {
        issuePath: 'limits.connection.rateLimits[0].period',
        limits: { connection: { rateLimits: [{ period: -1, rate: 1 }] } },
      },
      {
        issuePath: 'limits.invoice.rateLimits[0].period',
        limits: { invoice: { rateLimits: [{ period: 0, rate: 1 }] } },
      },
      {
        issuePath: 'limits.admissionCheck.rateLimits[0].period',
        limits: { admissionCheck: { rateLimits: [{ period: 0, rate: 1 }] } },
      },
      {
        issuePath: 'limits.invite.rateLimits[0].period',
        limits: { invite: { rateLimits: [{ period: 0, rate: 1 }] } },
      },
      {
        issuePath: 'limits.admin.rateLimits[0].period',
        limits: { admin: { rateLimits: [{ period: 0, rate: 1 }] } },
      },
      {
        issuePath: 'limits.admin.loginRateLimits[0].period',
        limits: { admin: { loginRateLimits: [{ period: -1, rate: 1 }] } },
      },
    ]

    for (const { issuePath, limits } of nonPositivePeriodCases) {
      it(`rejects a non-positive period on ${issuePath.replace('[0].period', '')}`, () => {
        const settings = baseSettings()
        settings.limits = limits

        const issues = validateSettings(settings)
        expect(issues.some((issue) => issue.path === issuePath)).to.equal(true)
      })
    }

    it('accepts a positive period on limits.event.rateLimits', () => {
      const settings = baseSettings()
      settings.limits = { event: { rateLimits: [{ period: 60_000, rate: 10 }] } }

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path.startsWith('limits.event.rateLimits'))).to.equal(false)
    })

    // The window is milliseconds everywhere, but 60 is as plausible a number as
    // 60000, so the unit cannot be inferred. What can be refused is a value that
    // is not a whole count of milliseconds at all: a fraction (0.5 ms), a string
    // from a hand-edited YAML, and a value that is not a number.
    const invalidPeriodCases: { label: string; period: unknown }[] = [
      { label: 'a fractional period', period: 0.5 },
      { label: 'a string period', period: '60000' },
      { label: 'a NaN period', period: Number.NaN },
    ]

    for (const { label, period } of invalidPeriodCases) {
      it(`rejects ${label} on limits.event.rateLimits`, () => {
        const settings = baseSettings()
        settings.limits = { event: { rateLimits: [{ period, rate: 10 }] } }

        const issues = validateSettings(settings)
        expect(issues.some((issue) => issue.path === 'limits.event.rateLimits[0].period')).to.equal(true)
      })
    }

    it('names milliseconds in the period message, so a rejected value is not read as seconds', () => {
      const settings = baseSettings()
      settings.limits = { event: { rateLimits: [{ period: 0.5, rate: 10 }] } }

      const message = validateSettings(settings).find(
        (issue) => issue.path === 'limits.event.rateLimits[0].period',
      )?.message
      expect(message).to.contain('milliseconds')
    })

    it('rejects a null entry in limits.event.rateLimits without throwing', () => {
      const settings = baseSettings()
      settings.limits = { event: { rateLimits: [null] } }

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.rateLimits[0]')).to.equal(true)
    })
  })

  describe('nip96 settings', () => {
    const baseSettings = (nip96: any) =>
      ({
        info: { relay_url: 'wss://relay.example.com', name: 'relay' },
        network: {},
        nip96,
      }) as any

    const nip96Issues = (nip96: any) =>
      validateSettings(baseSettings(nip96)).filter((issue) => issue.path.startsWith('nip96'))

    it('accepts the defaults and a typical set up', () => {
      expect(
        nip96Issues({
          enabled: true,
          storage: { path: '' },
          maxFileSizeBytes: 10485760,
          allowedContentTypes: ['image/*', 'video/mp4'],
          quotaBytesPerPubkey: 0,
        }),
      ).to.deep.equal([])
      expect(nip96Issues({ enabled: true })).to.deep.equal([])
    })

    it('refuses a file size that is not a positive integer', () => {
      for (const bad of [0, -1, 1.5]) {
        expect(nip96Issues({ enabled: true, maxFileSizeBytes: bad }).map((issue) => issue.path)).to.deep.equal([
          'nip96.maxFileSizeBytes',
        ])
      }
    })

    it('refuses a quota that is negative or not a whole number, and accepts 0', () => {
      for (const bad of [-1, 2.5]) {
        expect(nip96Issues({ enabled: true, quotaBytesPerPubkey: bad }).map((issue) => issue.path)).to.deep.equal([
          'nip96.quotaBytesPerPubkey',
        ])
      }
      expect(nip96Issues({ enabled: true, quotaBytesPerPubkey: 0 })).to.deep.equal([])
    })

    it('refuses a content type that is not type/subtype or type/*', () => {
      expect(
        nip96Issues({ enabled: true, allowedContentTypes: ['image/*', 'png'] }).map((issue) => issue.path),
      ).to.deep.equal(['nip96.allowedContentTypes'])
      expect(nip96Issues({ enabled: true, allowedContentTypes: [] })).to.deep.equal([])
    })

    it('accepts a content type in upper case', () => {
      expect(nip96Issues({ enabled: true, allowedContentTypes: ['IMAGE/*'] })).to.deep.equal([])
    })

    it('does not check the values while the feature is off', () => {
      expect(nip96Issues({ enabled: false, maxFileSizeBytes: 0, allowedContentTypes: ['png'] })).to.deep.equal([])
    })
  })

  describe('nip77 settings', () => {
    const baseSettings = (nip77: any) =>
      ({
        info: { relay_url: 'wss://test.relay', name: 'test' },
        network: {},
        nip77,
      }) as any

    const nip77Issues = (nip77: any) =>
      validateSettings(baseSettings(nip77)).filter((issue) => issue.path.startsWith('nip77'))

    it('accepts the shipped defaults', () => {
      expect(
        nip77Issues({
          enabled: true,
          maxEventsPerSession: 100000,
          maxSessionsPerConnection: 3,
          sessionIdleTimeoutMs: 60000,
        }),
      ).to.deep.equal([])
    })

    it('accepts an enabled section that leaves the limits to their defaults', () => {
      expect(nip77Issues({ enabled: true })).to.deep.equal([])
    })

    for (const key of ['maxEventsPerSession', 'maxSessionsPerConnection', 'sessionIdleTimeoutMs']) {
      for (const bad of [0, -1, 1.5, '10', Number.NaN]) {
        it(`rejects ${key} = ${String(bad)}`, () => {
          const issues = nip77Issues({ enabled: true, [key]: bad })

          expect(issues.map((issue) => issue.path)).to.deep.equal([`nip77.${key}`])
        })
      }
    }

    it('does not validate the limits while the feature is off', () => {
      expect(nip77Issues({ enabled: false, maxEventsPerSession: 0 })).to.deep.equal([])
    })
  })

  describe('wot rebuild settings', () => {
    const wotIssues = (wot: any) =>
      validateSettings({ info: { relay_url: 'wss://test.relay', name: 'test' }, network: {}, wot } as any).filter(
        (issue) => issue.path.startsWith('wot'),
      )

    it('accepts the shipped defaults', () => {
      expect(
        wotIssues({
          enabled: true,
          seedPubkey: 'a'.repeat(64),
          minimumFollowers: 1,
          maxDepth: 2,
          maxPubkeys: DEFAULT_WOT_MAX_PUBKEYS,
          maxFollowListReads: DEFAULT_WOT_MAX_FOLLOW_LIST_READS,
          maxEdges: DEFAULT_WOT_MAX_EDGES,
          minRebuildIntervalSeconds: DEFAULT_WOT_MIN_REBUILD_INTERVAL_SECONDS,
          refreshIntervalHours: 24,
        }),
      ).to.deep.equal([])
    })

    for (const key of ['maxPubkeys', 'maxFollowListReads', 'maxEdges']) {
      for (const bad of [0, -1, 1.5, '10', Number.NaN, Number.MAX_SAFE_INTEGER + 2]) {
        it(`rejects ${key} = ${String(bad)}`, () => {
          expect(wotIssues({ [key]: bad }).map((issue) => issue.path)).to.deep.equal([`wot.${key}`])
        })
      }
    }

    it('accepts 0 for minRebuildIntervalSeconds', () => {
      expect(wotIssues({ minRebuildIntervalSeconds: 0 })).to.deep.equal([])
    })

    for (const bad of [-1, 1.5, '10', Number.NaN]) {
      it(`rejects minRebuildIntervalSeconds = ${String(bad)}`, () => {
        expect(wotIssues({ minRebuildIntervalSeconds: bad }).map((issue) => issue.path)).to.deep.equal([
          'wot.minRebuildIntervalSeconds',
        ])
      })
    }
  })

  describe('subscription plan settings', () => {
    const settingsWith = (subscriptionPlans: any) =>
      ({
        info: { relay_url: 'wss://test.relay', name: 'test' },
        network: {},
        payments: { enabled: true, processor: 'lnbits', subscriptionPlans },
      }) as any

    const planIssues = (subscriptionPlans: any) =>
      validateSettings(settingsWith(subscriptionPlans)).filter((issue) =>
        issue.path.startsWith('payments.subscriptionPlans'),
      )

    const basic = { id: 'basic', amount: 1000000, intervalSeconds: 2592000, graceSeconds: 259200 }
    const premium = { id: 'premium', amount: 5000000, intervalSeconds: 2592000, graceSeconds: 0 }

    it('accepts no plans, an empty list and valid plans', () => {
      expect(planIssues(undefined)).to.deep.equal([])
      expect(planIssues([])).to.deep.equal([])
      expect(planIssues([basic, premium])).to.deep.equal([])
    })

    it('accepts per-plan limits', () => {
      const plan = { ...basic, limits: { rateLimits: [{ period: 60000, rate: 120 }], retentionMaxDays: 90 } }

      expect(planIssues([plan])).to.deep.equal([])
    })

    it('reports a value that is not a list once, through the settings schema', () => {
      expect(planIssues({ basic }).map((issue) => issue.path)).to.deep.equal(['payments.subscriptionPlans'])
    })

    it('rejects a plan that is not an object', () => {
      expect(planIssues(['basic']).map((issue) => issue.path)).to.deep.equal(['payments.subscriptionPlans[0]'])
    })

    it('rejects a missing, empty, reserved or repeated id', () => {
      expect(planIssues([{ ...basic, id: undefined }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].id',
      ])
      expect(planIssues([{ ...basic, id: '  ' }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].id',
      ])
      expect(planIssues([{ ...basic, id: 'grandfathered' }]).map((issue) => issue.message)).to.deep.equal([
        'id "grandfathered" is reserved',
      ])
      expect(planIssues([basic, { ...premium, id: 'basic' }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[1].id',
      ])
    })

    for (const bad of [0, -1, 1.5, '1000', undefined]) {
      it(`rejects amount = ${String(bad)}`, () => {
        expect(planIssues([{ ...basic, amount: bad }]).map((issue) => issue.path)).to.deep.equal([
          'payments.subscriptionPlans[0].amount',
        ])
      })

      it(`rejects intervalSeconds = ${String(bad)}`, () => {
        expect(planIssues([{ ...basic, intervalSeconds: bad }]).map((issue) => issue.path)).to.deep.equal([
          'payments.subscriptionPlans[0].intervalSeconds',
        ])
      })
    }

    it('rejects two plans with the same amount, since the amount selects the plan', () => {
      const issues = planIssues([basic, { ...premium, amount: basic.amount }])

      expect(issues.map((issue) => issue.path)).to.deep.equal(['payments.subscriptionPlans[1].amount'])
    })

    it('accepts a bigint amount', () => {
      expect(planIssues([{ ...basic, amount: 1000000n }])).to.deep.equal([])
    })

    it('allows a zero grace period but not a negative or fractional one', () => {
      expect(planIssues([{ ...basic, graceSeconds: 0 }])).to.deep.equal([])
      for (const bad of [-1, 0.5, '60', undefined]) {
        expect(planIssues([{ ...basic, graceSeconds: bad }]).map((issue) => issue.path)).to.deep.equal([
          'payments.subscriptionPlans[0].graceSeconds',
        ])
      }
    })

    it('rejects invalid per-plan limits', () => {
      expect(planIssues([{ ...basic, limits: 'fast' }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].limits',
      ])
      expect(
        planIssues([{ ...basic, limits: { rateLimits: [{ period: 0, rate: 1 }] } }]).map((issue) => issue.path),
      ).to.deep.equal(['payments.subscriptionPlans[0].limits.rateLimits[0].period'])
      expect(planIssues([{ ...basic, limits: { rateLimits: 'fast' } }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].limits.rateLimits',
      ])
      expect(
        planIssues([{ ...basic, limits: { rateLimits: [{ period: 60000, rate: 'fast' }] } }]).map(
          (issue) => issue.path,
        ),
      ).to.deep.equal(['payments.subscriptionPlans[0].limits.rateLimits[0].rate'])
      expect(
        planIssues([{ ...basic, limits: { rateLimits: [{ period: '60000', rate: 5 }] } }]).map((issue) => issue.path),
      ).to.deep.equal(['payments.subscriptionPlans[0].limits.rateLimits[0].period'])
      expect(
        planIssues([{ ...basic, limits: { rateLimits: [{ period: 60000 }] } }]).map((issue) => issue.path),
      ).to.deep.equal(['payments.subscriptionPlans[0].limits.rateLimits[0].rate'])
      expect(planIssues([{ ...basic, limits: { rateLimits: ['x'] } }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].limits.rateLimits[0]',
      ])
      expect(planIssues([{ ...basic, limits: { retentionMaxDays: 0 } }]).map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].limits.retentionMaxDays',
      ])
    })

    it('reports a problem in each plan', () => {
      const issues = planIssues([
        { ...basic, intervalSeconds: 0 },
        { ...premium, graceSeconds: -1 },
      ])

      expect(issues.map((issue) => issue.path)).to.deep.equal([
        'payments.subscriptionPlans[0].intervalSeconds',
        'payments.subscriptionPlans[1].graceSeconds',
      ])
    })
  })

  describe('adaptive pow settings', () => {
    const baseSettings = () =>
      ({
        info: { relay_url: 'wss://test.relay', name: 'test' },
        network: {},
        limits: {
          event: {
            pow: { enabled: true, floorBits: 8, ceilingBits: 24, targetEventsPerSecond: 10, periodMs: 60000 },
          },
        },
      }) as any

    it('accepts a valid pow config', () => {
      const issues = validateSettings(baseSettings())
      expect(issues.some((issue) => issue.path.startsWith('limits.event.pow'))).to.equal(false)
    })

    it('rejects floorBits greater than ceilingBits', () => {
      const settings = baseSettings()
      settings.limits.event.pow.floorBits = 20
      settings.limits.event.pow.ceilingBits = 10

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.floorBits')).to.equal(true)
    })

    it('rejects a negative floorBits', () => {
      const settings = baseSettings()
      settings.limits.event.pow.floorBits = -1

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.floorBits')).to.equal(true)
    })

    it('rejects a ceilingBits above 256', () => {
      const settings = baseSettings()
      settings.limits.event.pow.ceilingBits = 300

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.ceilingBits')).to.equal(true)
    })

    it('accepts a ceilingBits of exactly 256', () => {
      const settings = baseSettings()
      settings.limits.event.pow.ceilingBits = 256
      settings.limits.event.pow.floorBits = 0

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.ceilingBits')).to.equal(false)
    })

    it('rejects a non-positive periodMs', () => {
      const settings = baseSettings()
      settings.limits.event.pow.periodMs = 0

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.periodMs')).to.equal(true)
    })

    it('rejects a non-positive targetEventsPerSecond', () => {
      const settings = baseSettings()
      settings.limits.event.pow.targetEventsPerSecond = 0

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.targetEventsPerSecond')).to.equal(true)
    })

    it('skips validation entirely when pow is disabled', () => {
      const settings = baseSettings()
      settings.limits.event.pow.enabled = false
      settings.limits.event.pow.floorBits = -1
      settings.limits.event.pow.periodMs = -1

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path.startsWith('limits.event.pow'))).to.equal(false)
    })

    it('accepts valid wotThresholds', () => {
      const settings = baseSettings()
      settings.limits.event.pow.wotThresholds = [
        { maxDistance: 1, difficultyFactor: 0 },
        { maxDistance: 2, difficultyFactor: 0.5 },
      ]

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path.startsWith('limits.event.pow.wotThresholds'))).to.equal(false)
    })

    it('rejects a negative wotThresholds maxDistance', () => {
      const settings = baseSettings()
      settings.limits.event.pow.wotThresholds = [{ maxDistance: -1, difficultyFactor: 0.5 }]

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.wotThresholds[0].maxDistance')).to.equal(true)
    })

    it('rejects a wotThresholds difficultyFactor outside [0, 1]', () => {
      const settings = baseSettings()
      settings.limits.event.pow.wotThresholds = [
        { maxDistance: 1, difficultyFactor: -0.1 },
        { maxDistance: 2, difficultyFactor: 1.1 },
      ]

      const issues = validateSettings(settings)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.wotThresholds[0].difficultyFactor')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.wotThresholds[1].difficultyFactor')).to.equal(true)
    })

    it('rejects null or non-object entries in wotThresholds without throwing', () => {
      const settings = baseSettings()
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      ;(settings.limits.event.pow as any).wotThresholds = [null, undefined, 42]

      let issues: ReturnType<typeof validateSettings>
      expect(() => {
        issues = validateSettings(settings)
      }).not.to.throw()
      expect(issues.some((issue) => issue.path === 'limits.event.pow.wotThresholds[0]')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.wotThresholds[1]')).to.equal(true)
      expect(issues.some((issue) => issue.path === 'limits.event.pow.wotThresholds[2]')).to.equal(true)
    })
  })

  describe('removed settings', () => {
    const settingsWith = (extra: Record<string, unknown>) =>
      ({ ...loadDefaults(), info: { relay_url: 'wss://relay.example.com', name: 'test' }, ...extra }) as any

    it('accepts a mirroring.static that is still configured, so an unrelated change can be saved', () => {
      const settings = settingsWith({ mirroring: { static: [{ address: 'wss://mirror.example', secret: 'x' }] } })
      settings.info.name = 'a new name'

      expect(validateSettings(settings)).to.deep.equal([])
    })

    it('accepts the mirror.disconnected notification toggle that is still configured', () => {
      const settings = settingsWith({})
      settings.admin = {
        ...settings.admin,
        notifications: { ...settings.admin?.notifications, events: { 'mirror.disconnected': true } },
      }

      expect(validateSettings(settings)).to.deep.equal([])
    })

    it('still rejects an unknown key at the top level', () => {
      expect(validateSettings(settingsWith({ nonsense: true })).map((issue) => issue.path)).to.deep.equal(['nonsense'])
    })

    it('still rejects an unknown key inside a known section', () => {
      const settings = settingsWith({})
      settings.limits = { ...settings.limits, nonsense: true }

      expect(validateSettings(settings).map((issue) => issue.path)).to.include('limits.nonsense')
    })
  })

  describe('event store settings', () => {
    const baseSettings = (): any => ({
      info: { relay_url: 'wss://test.relay', name: 'test' },
      network: {},
    })

    it('ships postgres as the default backend', () => {
      expect(loadDefaults().eventStore?.backend).to.equal('postgres')
    })

    it('accepts settings without an eventStore section', () => {
      const issues = validateSettings(baseSettings())

      expect(issues.some((issue) => issue.path.startsWith('eventStore'))).to.equal(false)
    })

    it('accepts the postgres backend', () => {
      const issues = validateSettings({ ...baseSettings(), eventStore: { backend: 'postgres' } })

      expect(issues.some((issue) => issue.path.startsWith('eventStore'))).to.equal(false)
    })

    it('rejects an unsupported backend', () => {
      const issues = validateSettings({ ...baseSettings(), eventStore: { backend: 'mongodb' } })

      expect(issues).to.deep.include({ path: 'eventStore.backend', message: 'backend must be one of: postgres' })
    })
  })

  it('formats setting category labels', () => {
    expect(toCategoryLabel('payments_processors')).to.equal('Payments Processors')
    expect(toCategoryLabel('rate_limiter')).to.equal('Rate Limiter')
  })

  it('lists top-level categories from defaults', () => {
    const categories = getTopLevelSettingCategories()

    expect(categories).to.include('payments')
    expect(categories).to.include('network')
    expect(categories).to.include('info')
  })
})

describe('settings-guided-schema', () => {
  it('exports guided categories for admin and CLI use', () => {
    expect(guidedSettingCategories.length).to.be.greaterThan(0)
    expect(getGuidedSettingCategory('payments')?.settings.some((entry) => entry.path === 'payments.enabled')).to.equal(
      true,
    )
    expect(getGuidedSettingField('limits', 'limits.rateLimiter.strategy')?.options).to.deep.equal([
      'ewma',
      'sliding_window',
    ])
  })

  it('validates guided numeric fields', () => {
    expect(requireSafeNonNegativeIntegerSettingValue('bad')).to.equal('Value must be a non-negative integer')
    expect(requireSafeNonNegativeIntegerSettingValue('2048')).to.equal(undefined)
    expect(requireNonEmptySettingValue(' ')).to.equal('Value is required')
  })

  it('validates guided positive integer fields', () => {
    expect(requireSafePositiveIntegerSettingValue('bad')).to.equal('Value must be a positive integer')
    expect(requireSafePositiveIntegerSettingValue('-1')).to.equal('Value must be a positive integer')
    expect(requireSafePositiveIntegerSettingValue('0')).to.equal('Value must be a positive integer')
    expect(requireSafePositiveIntegerSettingValue('9007199254740993')).to.equal('Value must be a safe integer')
    expect(requireSafePositiveIntegerSettingValue(' 60000 ')).to.equal(undefined)
  })

  it('exposes the nip77 settings with positive integer validation', () => {
    const category = 'nip-features'

    expect(getGuidedSettingField(category, 'nip77.enabled')?.type).to.equal('boolean')
    for (const key of ['maxEventsPerSession', 'maxSessionsPerConnection', 'sessionIdleTimeoutMs']) {
      const field = getGuidedSettingField(category, `nip77.${key}`)
      expect(field?.type, key).to.equal('number')
      expect(field?.validate?.('0'), key).to.equal('Value must be a positive integer')
      expect(field?.validate?.('3'), key).to.equal(undefined)
    }
  })

  it('does not create settings.yaml when ensuring config dir exists', () => {
    const originalConfigDir = process.env.NOSTR_CONFIG_DIR
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-settings-config-'))

    try {
      process.env.NOSTR_CONFIG_DIR = tmpDir
      ensureSettingsExists()
      expect(loadUserSettings()).to.deep.equal({})
      expect(fs.existsSync(path.join(tmpDir, 'settings.yaml'))).to.equal(false)
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true })
      if (originalConfigDir === undefined) {
        delete process.env.NOSTR_CONFIG_DIR
      } else {
        process.env.NOSTR_CONFIG_DIR = originalConfigDir
      }
    }
  })

  it('falls back to deprecated settings.json when settings.yaml is absent', () => {
    const originalConfigDir = process.env.NOSTR_CONFIG_DIR
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-settings-legacy-'))

    try {
      process.env.NOSTR_CONFIG_DIR = tmpDir
      fs.writeFileSync(path.join(tmpDir, 'settings.json'), JSON.stringify({ info: { name: 'legacy' } }))

      expect(loadUserSettings()).to.deep.equal({ info: { name: 'legacy' } })
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true })
      if (originalConfigDir === undefined) {
        delete process.env.NOSTR_CONFIG_DIR
      } else {
        process.env.NOSTR_CONFIG_DIR = originalConfigDir
      }
    }
  })

  it('prefers settings.yaml over deprecated settings.json', () => {
    const originalConfigDir = process.env.NOSTR_CONFIG_DIR
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-settings-precedence-'))

    try {
      process.env.NOSTR_CONFIG_DIR = tmpDir
      fs.writeFileSync(path.join(tmpDir, 'settings.json'), JSON.stringify({ info: { name: 'legacy' } }))
      fs.writeFileSync(path.join(tmpDir, 'settings.yaml'), 'info:\n  name: current\n')

      expect(loadUserSettings()).to.deep.equal({ info: { name: 'current' } })
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true })
      if (originalConfigDir === undefined) {
        delete process.env.NOSTR_CONFIG_DIR
      } else {
        process.env.NOSTR_CONFIG_DIR = originalConfigDir
      }
    }
  })
})

describe('settings write lock', () => {
  const originalConfigDir = process.env.NOSTR_CONFIG_DIR
  let tmpDir: string

  beforeEach(() => {
    tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'nostream-settings-lock-'))
    process.env.NOSTR_CONFIG_DIR = tmpDir
  })

  afterEach(() => {
    fs.rmSync(tmpDir, { recursive: true, force: true })
    if (originalConfigDir === undefined) {
      delete process.env.NOSTR_CONFIG_DIR
    } else {
      process.env.NOSTR_CONFIG_DIR = originalConfigDir
    }
    Sinon.restore()
  })

  it('removes the lock file when writing its metadata fails', async () => {
    const lockPath = getSettingsWriteLockPath()
    Sinon.stub(fs, 'writeFileSync').throws(Object.assign(new Error('no space left on device'), { code: 'ENOSPC' }))

    let error: Error | undefined
    try {
      await withSettingsWriteLock(() => 'unreachable')
    } catch (err) {
      error = err as Error
    }

    expect(error?.message).to.equal('no space left on device')
    expect(fs.existsSync(lockPath)).to.equal(false)
  })

  it('reclaims a lock without metadata once it is older than the grace period', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    fs.writeFileSync(lockPath, '')
    const old = new Date(Date.now() - 61_000)
    fs.utimesSync(lockPath, old, old)

    expect(await withSettingsWriteLock(() => 'ran')).to.equal('ran')
    expect(fs.existsSync(lockPath)).to.equal(false)
  })

  it('reclaims a lock whose owner pid is gone (ESRCH)', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    fs.writeFileSync(lockPath, `${process.pid}\n${Date.now()}\n${os.hostname()}\nowner-token\n`)
    Sinon.stub(process, 'kill').throws(Object.assign(new Error('no such process'), { code: 'ESRCH' }))

    expect(await withSettingsWriteLock(() => 'ran')).to.equal('ran')
    expect(fs.existsSync(lockPath)).to.equal(false)
  })

  it('does not steal a fresh lock from another host even when the pid is gone', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    const acquiredAt = Date.now()
    // A Docker relay and a host CLI share .nostr but not their PID namespaces.
    fs.writeFileSync(lockPath, `5\n${acquiredAt}\nrelay-container\nother-token\n`)
    Sinon.stub(process, 'kill').throws(Object.assign(new Error('no such process'), { code: 'ESRCH' }))

    let now = acquiredAt
    Sinon.stub(Date, 'now').callsFake(() => now)
    setTimeout(() => {
      now = acquiredAt + 31_000
    }, 10)

    let error: Error | undefined
    try {
      await withSettingsWriteLock(() => 'ran')
    } catch (err) {
      error = err as Error
    }

    expect(error?.message).to.equal('Timed out waiting for settings write lock')
    expect(fs.existsSync(lockPath)).to.equal(true)
  })

  it('reclaims a lock from another host once its heartbeat stops', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    fs.writeFileSync(lockPath, `5\n${Date.now()}\nrelay-container\nother-token\n`)
    const old = new Date(Date.now() - 61_000)
    fs.utimesSync(lockPath, old, old)

    expect(await withSettingsWriteLock(() => 'ran')).to.equal('ran')
    expect(fs.existsSync(lockPath)).to.equal(false)
  })

  const linuxIt = fs.existsSync('/proc/self/stat') ? it : it.skip

  linuxIt('reclaims a lock whose pid was reused after a restart', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    // Same host, same live PID, but a different process start time: a restart
    // reused the PID while the old lock file stayed on the shared volume.
    fs.writeFileSync(lockPath, `${process.pid}\n${Date.now()}\n${os.hostname()}\nowner-token\n1\n`)

    expect(await withSettingsWriteLock(() => 'ran')).to.equal('ran')
    expect(fs.existsSync(lockPath)).to.equal(false)
  })

  it('does not steal a slow same-host writer with an old heartbeat', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    fs.writeFileSync(lockPath, `${process.pid}\n${Date.now()}\n${os.hostname()}\nowner-token\n`)
    const old = new Date(Date.now() - 61_000)
    fs.utimesSync(lockPath, old, old)

    let now = Date.now()
    Sinon.stub(Date, 'now').callsFake(() => now)
    setTimeout(() => {
      now += 31_000
    }, 10)

    let error: Error | undefined
    try {
      await withSettingsWriteLock(() => 'ran')
    } catch (err) {
      error = err as Error
    }

    expect(error?.message).to.equal('Timed out waiting for settings write lock')
    expect(fs.existsSync(lockPath)).to.equal(true)
  })

  it('does not remove a lock that was replaced while it was held', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()

    await withSettingsWriteLock(() => {
      fs.rmSync(lockPath)
      fs.writeFileSync(lockPath, `999\n${Date.now()}\n${os.hostname()}\nreplacement-token\n`)
    })

    expect(fs.existsSync(lockPath)).to.equal(true)
    expect(fs.readFileSync(lockPath, 'utf-8')).to.contain('replacement-token')
  })

  it('holds the lock until an async operation settles', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    let release!: () => void
    const held = new Promise<void>((resolve) => {
      release = resolve
    })

    const first = withSettingsWriteLock(async () => {
      await held
      return 'first'
    })

    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(fs.existsSync(lockPath)).to.equal(true)

    let secondRan = false
    const second = withSettingsWriteLock(() => {
      secondRan = true
    })
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(secondRan).to.equal(false)

    release()
    expect(await Promise.all([first, second])).to.deep.equal(['first', undefined])
    expect(secondRan).to.equal(true)
  })

  it('does not steal a live lock when the liveness check fails with EPERM', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    const acquiredAt = Date.now()
    fs.writeFileSync(lockPath, `${process.pid}\n${acquiredAt}\n${os.hostname()}\nowner-token\n`)
    Sinon.stub(process, 'kill').throws(Object.assign(new Error('not permitted'), { code: 'EPERM' }))

    let now = acquiredAt
    Sinon.stub(Date, 'now').callsFake(() => now)
    setTimeout(() => {
      now = acquiredAt + 31_000
    }, 10)

    let error: Error | undefined
    try {
      await withSettingsWriteLock(() => 'ran')
    } catch (err) {
      error = err as Error
    }

    expect(error?.message).to.equal('Timed out waiting for settings write lock')
    expect(fs.existsSync(lockPath)).to.equal(true)
  })

  it('does not reclaim a fresh lock that has no metadata yet', async () => {
    ensureSettingsExists()
    const lockPath = getSettingsWriteLockPath()
    fs.writeFileSync(lockPath, '')

    const acquiredAt = Date.now()
    let now = acquiredAt
    Sinon.stub(Date, 'now').callsFake(() => now)
    setTimeout(() => {
      now = acquiredAt + 31_000
    }, 10)

    let error: Error | undefined
    try {
      await withSettingsWriteLock(() => 'ran')
    } catch (err) {
      error = err as Error
    }

    expect(error?.message).to.equal('Timed out waiting for settings write lock')
    expect(fs.existsSync(lockPath)).to.equal(true)
  })

  it('restores a backup while holding the settings write lock', async () => {
    const backupDir = getSettingsBackupDir()
    fs.mkdirSync(backupDir, { recursive: true })
    const filename = 'settings.2026-11-02T12-00-00-000Z.yaml'
    const defaults = loadDefaults()

    fs.writeFileSync(
      path.join(backupDir, filename),
      yaml.dump({ ...defaults, info: { ...defaults.info, name: 'restored-from-backup' } }),
    )

    const lockPath = getSettingsWriteLockPath()
    const settingsPath = getSettingsFilePath()
    const renameSync = fs.renameSync.bind(fs)
    let lockHeldDuringWrite = false

    // saveSettings() swaps the new document into place with renameSync(). Seeing
    // the lock during that call proves restoreSettingsBackup() still holds it;
    // the test would fail if the lock were removed from the restore path.
    const renameStub = Sinon.stub(fs, 'renameSync').callsFake((from, to) => {
      if (to === settingsPath) {
        lockHeldDuringWrite = fs.existsSync(lockPath)
      }

      return renameSync(from, to)
    })

    try {
      const restored = await restoreSettingsBackup(filename)

      expect(restored.info?.name).to.equal('restored-from-backup')
      expect(loadUserSettings().info?.name).to.equal('restored-from-backup')
    } finally {
      renameStub.restore()
    }

    expect(lockHeldDuringWrite).to.equal(true)
    expect(fs.existsSync(lockPath)).to.equal(false)
  })
})
