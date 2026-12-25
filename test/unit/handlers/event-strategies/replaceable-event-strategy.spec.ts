import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import Sinon from 'sinon'

chai.use(chaiAsPromised)

import { DatabaseClient } from '../../../../src/@types/base'
import { Event } from '../../../../src/@types/event'
import { EventRepository } from '../../../../src/repositories/event-repository'
import { IEventRepository } from '../../../../src/@types/repositories'
import { IEventStrategy } from '../../../../src/@types/message-handlers'
import { IWebSocketAdapter } from '../../../../src/@types/adapters'
import { MessageType } from '../../../../src/@types/messages'
import { ReplaceableEventStrategy } from '../../../../src/handlers/event-strategies/replaceable-event-strategy'
import { WebSocketAdapterEvent } from '../../../../src/constants/adapter'

const { expect } = chai

describe('ReplaceableEventStrategy', () => {
  const event: Event = {
    id: 'id',
    pubkey: 'author-pubkey',
    kind: 0,
    created_at: 100,
  } as any
  let webSocket: IWebSocketAdapter
  let eventRepository: IEventRepository

  let webSocketEmitStub: Sinon.SinonStub
  let eventRepositoryUpsertStub: Sinon.SinonStub
  let eventRepositoryIsEventBannedStub: Sinon.SinonStub
  let eventRepositoryFindStoredReplaceableStub: Sinon.SinonStub

  let strategy: IEventStrategy<Event, Promise<void>>

  let sandbox: Sinon.SinonSandbox

  beforeEach(() => {
    sandbox = Sinon.createSandbox()

    eventRepositoryUpsertStub = sandbox.stub(EventRepository.prototype, 'upsert')
    eventRepositoryIsEventBannedStub = sandbox.stub(EventRepository.prototype, 'isEventBanned').resolves(false)
    // A newer event of the same author and kind holds the slot.
    eventRepositoryFindStoredReplaceableStub = sandbox
      .stub(EventRepository.prototype, 'findStoredReplaceable')
      .resolves([{ event_created_at: 200, event_id: Buffer.from('cc', 'hex') }] as any)

    webSocketEmitStub = sandbox.stub()
    webSocket = {
      emit: webSocketEmitStub,
    } as any
    const masterClient: DatabaseClient = {} as any
    const readReplicaClient: DatabaseClient = {} as any
    eventRepository = new EventRepository(masterClient, readReplicaClient)

    strategy = new ReplaceableEventStrategy(webSocket, eventRepository)
  })

  afterEach(() => {
    sandbox.restore()
  })

  describe('execute', () => {
    it('upserts event', async () => {
      await strategy.execute(event)

      expect(eventRepositoryUpsertStub).to.have.been.calledOnceWithExactly(event)
    })

    it('broadcast event if event is created', async () => {
      eventRepositoryUpsertStub.resolves(1)

      await strategy.execute(event)

      expect(eventRepositoryUpsertStub).to.have.been.calledOnceWithExactly(event)
      expect(webSocketEmitStub).to.have.been.calledTwice
      expect(webSocketEmitStub).to.have.been.calledWithExactly(WebSocketAdapterEvent.Message, [
        MessageType.OK,
        'id',
        true,
        '',
      ])
      expect(webSocketEmitStub).to.have.been.calledWithExactly(WebSocketAdapterEvent.Broadcast, event)
    })

    it('does not broadcast event if event is duplicate', async () => {
      eventRepositoryUpsertStub.resolves(0)

      await strategy.execute(event)

      expect(eventRepositoryUpsertStub).to.have.been.calledOnceWithExactly(event)
      expect(webSocketEmitStub).to.have.been.calledOnceWithExactly(WebSocketAdapterEvent.Message, [
        'OK',
        'id',
        true,
        'duplicate:',
      ])
    })

    it('refuses a banned event instead of acknowledging a duplicate', async () => {
      eventRepositoryUpsertStub.resolves(0)
      eventRepositoryIsEventBannedStub.resolves(true)

      await strategy.execute(event)

      expect(webSocketEmitStub).to.have.been.calledOnceWithExactly(WebSocketAdapterEvent.Message, [
        'OK',
        'id',
        false,
        'blocked: this event has been banned by the relay',
      ])
    })

    it('refuses a refused insert when no newer event holds the slot', async () => {
      eventRepositoryUpsertStub.resolves(0)
      eventRepositoryFindStoredReplaceableStub.resolves([])

      await strategy.execute(event)

      expect(eventRepositoryFindStoredReplaceableStub).to.have.been.calledOnceWithExactly('author-pubkey', 0)
      expect(webSocketEmitStub).to.have.been.calledOnceWithExactly(WebSocketAdapterEvent.Message, [
        'OK',
        'id',
        false,
        'error: unable to store event',
      ])
    })

    it('acknowledges an event with the same timestamp and a lower stored id as a duplicate', async () => {
      eventRepositoryUpsertStub.resolves(0)
      eventRepositoryFindStoredReplaceableStub.resolves([{ event_created_at: 100, event_id: Buffer.from('aa', 'hex') }])

      await strategy.execute({ ...event, id: 'bb' })

      expect(webSocketEmitStub).to.have.been.calledOnceWithExactly(WebSocketAdapterEvent.Message, [
        'OK',
        'bb',
        true,
        'duplicate:',
      ])
    })

    it('rejects if unable to upsert event', async () => {
      const error = new Error('connection lost')
      eventRepositoryUpsertStub.rejects(error)

      await strategy.execute(event)

      expect(eventRepositoryUpsertStub).to.have.been.calledOnceWithExactly(event)
      expect(webSocketEmitStub).to.have.been.calledOnceWithExactly(WebSocketAdapterEvent.Message, [
        'OK',
        'id',
        false,
        'error: connection lost',
      ])
    })
  })
})
