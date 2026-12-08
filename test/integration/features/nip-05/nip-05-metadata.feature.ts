import { After, Given, Then, When } from '@cucumber/cucumber'
import chai from 'chai'
import Sinon from 'sinon'

import { Event } from '../../../../src/@types/event'
import { Nip05Verification } from '../../../../src/@types/nip05'
import { Settings } from '../../../../src/@types/settings'
import { admitEvent, EventAdmissionContext } from '../../../../src/utils/event-admission'
import * as nip05 from '../../../../src/utils/nip05'
import { processNip05MetadataIfCurrent } from '../../../../src/utils/nip05-metadata'
import { createEvent, createIdentity } from '../helpers'

const { expect } = chai

const POLL_INTERVAL_MS = 25
const POLL_TIMEOUT_MS = 5_000

const author = createIdentity('nip05-metadata-author')
const relayPubkey = 'ff'.repeat(32)

let settings: Settings
let rows: Map<string, Nip05Verification>
let event: Event
let reason: string | undefined
let sandbox: Sinon.SinonSandbox | undefined

const verificationRow = (overrides: Partial<Nip05Verification> = {}): Nip05Verification => ({
  pubkey: author.pubkey,
  nip05: 'alice@example.com',
  domain: 'example.com',
  isVerified: true,
  lastVerifiedAt: new Date(),
  lastCheckedAt: new Date(),
  failureCount: 0,
  createdAt: new Date(),
  updatedAt: new Date(),
  ...overrides,
})

const admissionContext = (): EventAdmissionContext => ({
  settings: () => settings,
  relayPubkey: () => relayPubkey,
  userRepository: { findByPubkey: async () => undefined, isVanished: async () => false },
  nip05VerificationRepository: {
    findByPubkey: async (pubkey: string) => rows.get(pubkey),
  },
})

const metadataContext = () => ({
  settings: () => settings,
  eventRepository: {
    findStoredReplaceable: async () => [
      { event_created_at: event.created_at, event_id: Buffer.from(event.id, 'hex') },
    ],
  },
  nip05VerificationRepository: {
    findByPubkey: async (pubkey: string) => rows.get(pubkey),
    upsert: async (row: Nip05Verification) => {
      rows.set(row.pubkey, row)
      return 1
    },
    upsertIfCurrentProfile: async (row: Nip05Verification) => {
      rows.set(row.pubkey, row)
      return 1
    },
    deleteByPubkey: async (pubkey: string) => (rows.delete(pubkey) ? 1 : 0),
  },
}) as any

const waitFor = async (predicate: () => boolean): Promise<void> => {
  const deadline = Date.now() + POLL_TIMEOUT_MS
  while (!predicate()) {
    if (Date.now() > deadline) {
      throw new Error('timed out waiting for NIP-05 metadata')
    }
    await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS))
  }
}

Given('the relay enables NIP-05 verification', function () {
  settings = {
    info: { relay_url: 'ws://localhost:18808' },
    nip05: {
      mode: 'enabled',
      verifyExpiration: 86_400_000,
      domainWhitelist: [],
      domainBlacklist: [],
    },
  } as Settings
})

Given('no NIP-05 verification is stored for the author', function () {
  rows = new Map()
})

Given('the author has a current NIP-05 verification', function () {
  rows = new Map([[author.pubkey, verificationRow()]])
})

Given('the author already has a stored verification', function () {
  rows = new Map([[author.pubkey, verificationRow()]])
})

Given('the NIP-05 lookup says the identifier is verified', function () {
  // This scenario must not inherit a verification from another scenario.
  rows = new Map()
  sandbox = Sinon.createSandbox()
  sandbox.stub(nip05, 'verifyNip05Identifier').resolves({ status: 'verified' })
})

When('the author publishes a note', async function () {
  event = await createEvent({ pubkey: author.pubkey, kind: 1, content: 'hello', tags: [] }, author.privkey)
  reason = await admitEvent(event, admissionContext())
})

Then('the admission policy refuses it for NIP-05', function () {
  expect(reason).to.equal('blocked: NIP-05 verification required')
})

Then('the admission policy admits it', function () {
  expect(reason).to.be.undefined
})

When('the author publishes a profile with identifier {string}', async function (identifier: string) {
  event = await createEvent(
    {
      pubkey: author.pubkey,
      kind: 0,
      content: JSON.stringify({ nip05: identifier }),
      tags: [],
    },
    author.privkey,
  )

  expect(rows.has(author.pubkey)).to.equal(false)

  await processNip05MetadataIfCurrent(event, metadataContext())
  await waitFor(() => rows.get(author.pubkey)?.nip05 === identifier)
})

Then('the stored verification is verified for {string}', function (identifier: string) {
  expect(rows.get(author.pubkey)?.isVerified).to.equal(true)
  expect(rows.get(author.pubkey)?.nip05).to.equal(identifier)
})

When('the author publishes a profile without an identifier', async function () {
  event = await createEvent({ pubkey: author.pubkey, kind: 0, content: '{}', tags: [] }, author.privkey)

  await processNip05MetadataIfCurrent(event, metadataContext())
  await waitFor(() => !rows.has(author.pubkey))
})

Then('the stored verification is removed', function () {
  expect(rows.has(author.pubkey)).to.equal(false)
})

After(function () {
  sandbox?.restore()
  sandbox = undefined
})
