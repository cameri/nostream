import { After, Given, Then, When } from '@cucumber/cucumber'
import { expect } from 'chai'
import type { Knex } from 'knex'

import { createEvent, createIdentity } from '../helpers'
import { createEventRepository } from '../../../../src/factories/event-repository-factory'
import { DatabaseClient } from '../../../../src/@types/base'
import { Event } from '../../../../src/@types/event'
import { EventKinds } from '../../../../src/constants/base'
import { getMasterDbClient } from '../../../../src/database/client'
import { IEventRepository } from '../../../../src/@types/repositories'
import { UserRepository } from '../../../../src/repositories/user-repository'

type Author = { pubkey: string; privkey: string }

type Race = {
  db: DatabaseClient
  eventRepository: IEventRepository
  userRepository: UserRepository
  author: Author
  transaction?: Knex.Transaction
  transactionPid?: number
  flagChange?: Promise<unknown>
  flagChangeDone: boolean
}

const race = (world: { parameters: Record<string, any> }): Race => world.parameters.insertRace

const eventRow = (event: Event) => ({
  event_id: Buffer.from(event.id, 'hex'),
  event_pubkey: Buffer.from(event.pubkey, 'hex'),
  event_kind: event.kind,
  event_created_at: event.created_at,
  event_content: event.content,
  event_tags: JSON.stringify(event.tags),
  event_signature: Buffer.from(event.sig, 'hex'),
})

const activeEventsOf = async (state: Race, ...exceptKinds: number[]): Promise<number> => {
  const query = state
    .db('events')
    .where('event_pubkey', Buffer.from(state.author.pubkey, 'hex'))
    .whereNull('deleted_at')
  if (exceptKinds.length) {
    query.whereNotIn('event_kind', exceptKinds)
  }

  const [{ count }] = await query.count('* as count')
  return Number(count)
}

// A scenario that fails before the insert commits would otherwise keep its connection, and the flag change waiting
// on it, for the rest of the run.
After(async function () {
  const state = this.parameters.insertRace as Race | undefined
  if (state?.transaction && !state.transaction.isCompleted()) {
    await state.transaction.rollback()
  }
  await state?.flagChange?.catch(() => undefined)
})

const WAIT_FOR_LOCK_TIMEOUT_MS = 10_000

// Reads the lock state through the open transaction, so it does not take a third pooled connection. Waiting for a
// fixed time instead would pass a flag change that has not reached the database yet, with or without the lock.
const waitUntilFlagChangeIsBlocked = async (state: Race): Promise<void> => {
  const startedAt = Date.now()

  while (Date.now() - startedAt < WAIT_FOR_LOCK_TIMEOUT_MS) {
    // pg_stat_activity is read from a snapshot that lasts for the transaction, so a backend that connected after the
    // first read stays out of the later ones until the snapshot is dropped.
    await state.transaction?.raw('SELECT pg_stat_clear_snapshot()')
    const result = await state.transaction?.raw(
      "SELECT pid FROM pg_stat_activity WHERE wait_event_type = 'Lock' AND ? = ANY(pg_blocking_pids(pid))",
      [state.transactionPid],
    )
    if (result?.rows.length) {
      return
    }

    await new Promise((resolve) => setTimeout(resolve, 20))
  }

  throw new Error('the flag change never waited for the insert in flight')
}

Given('an author with a stored account', async function () {
  const db = getMasterDbClient()
  const eventRepository = createEventRepository(db, db)
  const userRepository = new UserRepository(db, eventRepository)
  const author = createIdentity('insert-race-author')

  this.parameters.insertRace = { db, eventRepository, userRepository, author, flagChangeDone: false } as Race
  await userRepository.upsert({ pubkey: author.pubkey })
})

Given('an event of the author is being inserted in an open transaction', async function () {
  const state = race(this)
  const event = await createEvent(
    { pubkey: state.author.pubkey, kind: EventKinds.TEXT_NOTE, content: 'in flight' },
    state.author.privkey,
  )

  state.transaction = await state.db.transaction()
  const inserted = await state.transaction('events').insert(eventRow(event)).returning('event_id')
  expect(inserted).to.have.length(1)
  state.transactionPid = (await state.transaction.raw('SELECT pg_backend_pid() AS pid')).rows[0].pid
})

When("the author's flag change starts", async function () {
  const state = race(this)

  state.flagChange = state.userRepository.setVanished(state.author.pubkey, true).then(() => {
    state.flagChangeDone = true
  })
  await waitUntilFlagChangeIsBlocked(state)
})

Given('the author is flagged as vanished', async function () {
  const state = race(this)

  await state.userRepository.setVanished(state.author.pubkey, true)
})

Then('the flag change is still waiting', function () {
  expect(race(this).flagChangeDone).to.equal(false)
})

When('the insert commits', async function () {
  await race(this).transaction?.commit()
})

When('the flag change completes and the events of the author are deleted', async function () {
  const state = race(this)

  await state.flagChange
  expect(state.flagChangeDone).to.equal(true)
  await state.eventRepository.deleteByPubkeyExceptKinds(state.author.pubkey, [EventKinds.REQUEST_TO_VANISH])
})

Then('the author has no stored event except requests to vanish', async function () {
  const state = race(this)

  expect(await activeEventsOf(state, EventKinds.REQUEST_TO_VANISH)).to.equal(0)
})

When("the author's events are created, upserted and imported", async function () {
  const state = race(this)
  const { pubkey, privkey } = state.author
  const note = await createEvent({ pubkey, kind: EventKinds.TEXT_NOTE, content: 'created' }, privkey)
  const metadata = await createEvent({ pubkey, kind: EventKinds.SET_METADATA, content: '{}' }, privkey)
  const imported = await createEvent({ pubkey, kind: EventKinds.TEXT_NOTE, content: 'imported' }, privkey)
  const importedMetadata = await createEvent({ pubkey, kind: EventKinds.SET_METADATA, content: '{"a":1}' }, privkey)

  this.parameters.insertRaceCounts = [
    await state.eventRepository.create(note),
    await state.eventRepository.upsert(metadata),
    await state.eventRepository.createMany([imported]),
    await state.eventRepository.upsertMany([importedMetadata]),
  ]
})

Then('none of them is stored', async function () {
  const state = race(this)

  expect(this.parameters.insertRaceCounts).to.deep.equal([0, 0, 0, 0])
  expect(await activeEventsOf(state)).to.equal(0)
})

Then('a request to vanish of the author is stored', async function () {
  const state = race(this)
  const request = await createEvent(
    { pubkey: state.author.pubkey, kind: EventKinds.REQUEST_TO_VANISH, content: '' },
    state.author.privkey,
  )

  expect(await state.eventRepository.create(request)).to.equal(1)
  expect(await activeEventsOf(state)).to.equal(1)
})
