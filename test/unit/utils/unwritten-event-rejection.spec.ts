import chai from 'chai'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { Event } from '../../../src/@types/event'
import { getUnwrittenEventRejection } from '../../../src/utils/unwritten-event-rejection'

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
