import { Then, When } from '@cucumber/cucumber'
import chai from 'chai'

import { Nip05VerificationOutcome, verifyNip05Identifier } from '../../../../src/utils/nip05'

const { expect } = chai

// The pubkeys `test/integration/wiremock/mappings` answers with.
const POINTED_AT: Record<string, string> = {
  'alice@nip05.test': 'a'.repeat(64),
  'bob@nip05.test': 'b'.repeat(64),
}

let outcome: Nip05VerificationOutcome

When('the relay verifies {string} for the pubkey the name points at', async (identifier: string) => {
  outcome = await verifyNip05Identifier(identifier, POINTED_AT[identifier])
})

When('the relay verifies {string} for a pubkey the name does not point at', async (identifier: string) => {
  outcome = await verifyNip05Identifier(identifier, 'c'.repeat(64))
})

Then('the NIP-05 outcome is {string}', (status: string) => {
  expect(outcome.status, JSON.stringify(outcome)).to.equal(status)
})
