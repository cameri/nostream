import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { Event } from '../../../src/@types/event'
import {
  getUnwrittenEventRejection,
  getUnwrittenReplaceableRejection,
} from '../../../src/utils/unwritten-event-rejection'

chai.use(sinonChai)

const { expect } = chai

describe('getUnwrittenEventRejection', () => {
  const event = { id: 'event-id' } as Event

  let isEventBanned: Sinon.SinonStub
  let isEventStored: Sinon.SinonStub

  beforeEach(() => {
    isEventBanned = Sinon.stub().resolves(false)
    isEventStored = Sinon.stub().resolves(true)
  })

  it('refuses a banned event without reading the stored state', async () => {
    isEventBanned.resolves(true)

    const rejection = await getUnwrittenEventRejection({ isEventBanned, isEventStored }, event)

    expect(rejection).to.equal('blocked: this event has been banned by the relay')
    expect(isEventBanned).to.have.been.calledOnceWithExactly('event-id')
    expect(isEventStored).not.to.have.been.called
  })

  it('refuses an event that is neither banned nor stored', async () => {
    isEventStored.resolves(false)

    const rejection = await getUnwrittenEventRejection({ isEventBanned, isEventStored }, event)

    expect(rejection).to.equal('error: unable to store event')
  })

  it('returns nothing for an event that is stored and not banned, which is a duplicate', async () => {
    const rejection = await getUnwrittenEventRejection({ isEventBanned, isEventStored }, event)

    expect(rejection).to.equal(undefined)
  })
})

describe('getUnwrittenReplaceableRejection', () => {
  const event = { id: 'bb', pubkey: 'author', kind: 3, created_at: 100 } as Event

  let isEventBanned: Sinon.SinonStub
  let findStoredReplaceable: Sinon.SinonStub

  const stored = (createdAt: number, id: string) => [{ event_created_at: createdAt, event_id: Buffer.from(id, 'hex') }]

  beforeEach(() => {
    isEventBanned = Sinon.stub().resolves(false)
    findStoredReplaceable = Sinon.stub().resolves(stored(200, 'cc'))
  })

  const run = () => getUnwrittenReplaceableRejection({ isEventBanned, findStoredReplaceable } as any, event)

  it('refuses a banned event without reading the slot', async () => {
    isEventBanned.resolves(true)

    expect(await run()).to.equal('blocked: this event has been banned by the relay')
    expect(findStoredReplaceable).not.to.have.been.called
  })

  it('refuses an event when the slot is empty', async () => {
    findStoredReplaceable.resolves([])

    expect(await run()).to.equal('error: unable to store event')
    expect(findStoredReplaceable).to.have.been.calledOnceWithExactly('author', 3)
  })

  it('refuses an event when the stored one is older', async () => {
    findStoredReplaceable.resolves(stored(99, '00'))

    expect(await run()).to.equal('error: unable to store event')
  })

  it('refuses an event when the stored one has the same timestamp and a higher id', async () => {
    findStoredReplaceable.resolves(stored(100, 'cc'))

    expect(await run()).to.equal('error: unable to store event')
  })

  it('returns nothing when a newer event holds the slot', async () => {
    expect(await run()).to.equal(undefined)
  })

  it('returns nothing when the stored one has the same timestamp and a lower id', async () => {
    findStoredReplaceable.resolves(stored(100, 'aa'))

    expect(await run()).to.equal(undefined)
  })

  it('returns nothing when the stored event is the submitted one', async () => {
    findStoredReplaceable.resolves(stored(100, 'bb'))

    expect(await run()).to.equal(undefined)
  })
})
