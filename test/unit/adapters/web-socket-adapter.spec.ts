import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import EventEmitter from 'events'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'
import { WebSocket } from 'ws'

chai.use(sinonChai)
chai.use(chaiAsPromised)

const { expect } = chai

import { IWebSocketServerAdapter } from '../../../src/@types/adapters'
import { Tag } from '../../../src/@types/base'
import { WebSocketAdapter } from '../../../src/adapters/web-socket-adapter'
import { WebSocketAdapterEvent, WebSocketServerAdapterEvent } from '../../../src/constants/adapter'
import { EventTagIndex } from '../../../src/utils/event'
import { markActionableTarget, resetHiddenContentCache } from '../../../src/utils/hidden-content-cache'
import { Negentropy, NegentropyStorageVector } from '../../../src/utils/negentropy'
import { peeringTermsHash } from '../../../src/utils/peering-attestation'

describe('WebSocketAdapter', () => {
  let sandbox: Sinon.SinonSandbox
  let client: any
  let request: any
  let webSocketServer: any
  let createMessageHandler: Sinon.SinonStub
  let slidingWindowRateLimiter: Sinon.SinonStub
  let settingsFactory: Sinon.SinonStub
  let requestStats: { addEventsServed: Sinon.SinonStub }
  let adapter: WebSocketAdapter

  let originalConsoleError: typeof console.error

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    originalConsoleError = console.error
    console.error = () => undefined

    client = {
      on: sandbox.stub().returnsThis(),
      // `ws` invokes the send callback once the frame is flushed.
      send: sandbox.stub().callsFake((_data: string, callback?: () => void) => callback?.()),
      close: sandbox.stub(),
      ping: sandbox.stub(),
      pong: sandbox.stub(),
      readyState: WebSocket.OPEN,
      removeAllListeners: sandbox.stub(),
    }

    request = {
      headers: {
        'sec-websocket-key': Buffer.from('test-key-123', 'utf8').toString('base64'),
      },
      socket: {
        remoteAddress: '127.0.0.1',
      },
    }

    webSocketServer = new EventEmitter() as IWebSocketServerAdapter

    createMessageHandler = sandbox.stub()
    slidingWindowRateLimiter = sandbox.stub().returns({
      hit: sandbox.stub().resolves(false),
    })
    settingsFactory = sandbox.stub().returns({
      network: {
        remoteIpHeader: '',
      },
      limits: {
        message: {
          rateLimits: [],
          ipWhitelist: [],
        },
      },
    })
    requestStats = { addEventsServed: sandbox.stub().resolves() }

    adapter = new WebSocketAdapter(
      client,
      request,
      webSocketServer as any,
      createMessageHandler,
      slidingWindowRateLimiter,
      settingsFactory,
      requestStats as any,
    )

    // Reset send history so existing tests see a clean slate
    client.send.resetHistory()
  })

  afterEach(() => {
    console.error = originalConsoleError
    adapter.removeAllListeners()
    webSocketServer.removeAllListeners()
    sandbox.restore()
  })

  describe('constructor', () => {
    it('extracts clientId from sec-websocket-key header', () => {
      const expectedId = Buffer.from(Buffer.from('test-key-123', 'utf8').toString('base64'), 'base64').toString('hex')

      expect(adapter.getClientId()).to.equal(expectedId)
    })

    it('resolves client address from request', () => {
      expect(adapter.getClientAddress()).to.equal('127.0.0.1')
    })

    it('registers WebSocket event listeners', () => {
      expect(client.on).to.have.been.calledWith('error')
      expect(client.on).to.have.been.calledWith('message')
      expect(client.on).to.have.been.calledWith('close')
      expect(client.on).to.have.been.calledWith('pong')
      expect(client.on).to.have.been.calledWith('ping')
    })

    it('registers internal event listeners', () => {
      expect(adapter.listenerCount(WebSocketAdapterEvent.Heartbeat)).to.be.greaterThan(0)
      expect(adapter.listenerCount(WebSocketAdapterEvent.Subscribe)).to.be.greaterThan(0)
      expect(adapter.listenerCount(WebSocketAdapterEvent.Unsubscribe)).to.be.greaterThan(0)
      expect(adapter.listenerCount(WebSocketAdapterEvent.Event)).to.be.greaterThan(0)
      expect(adapter.listenerCount(WebSocketAdapterEvent.Broadcast)).to.be.greaterThan(0)
      expect(adapter.listenerCount(WebSocketAdapterEvent.Message)).to.be.greaterThan(0)
    })
  })

  describe('getClientId', () => {
    it('returns the client ID', () => {
      expect(adapter.getClientId()).to.be.a('string')
      expect(adapter.getClientId().length).to.be.greaterThan(0)
    })
  })

  describe('getClientAddress', () => {
    it('returns the client IP address', () => {
      expect(adapter.getClientAddress()).to.equal('127.0.0.1')
    })
  })

  describe('getSubscriptions', () => {
    it('returns an empty map when no subscriptions', () => {
      const subs = adapter.getSubscriptions()

      expect(subs).to.be.instanceOf(Map)
      expect(subs.size).to.equal(0)
    })

    it('returns a copy of subscriptions map', () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])

      const subs = adapter.getSubscriptions()

      expect(subs.size).to.equal(1)
      expect(subs.get('sub-1')).to.deep.equal([{ kinds: [1] }])
    })
  })

  describe('onSubscribed', () => {
    it('adds subscription to the map', () => {
      const filters = [{ kinds: [1] }, { authors: ['abc'] }]

      adapter.onSubscribed('sub-1', filters)

      const subs = adapter.getSubscriptions()
      expect(subs.get('sub-1')).to.deep.equal(filters)
    })

    it('overwrites existing subscription with same id', () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.onSubscribed('sub-1', [{ kinds: [2] }])

      const subs = adapter.getSubscriptions()
      expect(subs.size).to.equal(1)
      expect(subs.get('sub-1')).to.deep.equal([{ kinds: [2] }])

      const event = (kind: number) => ({
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      })
      adapter.emit(WebSocketAdapterEvent.Event, event(1))
      adapter.emit(WebSocketAdapterEvent.Event, event(2))

      expect(client.send).to.have.been.calledOnce
      expect(JSON.parse(client.send.firstCall.args[0])).to.deep.equal(['EVENT', 'sub-1', event(2)])
    })
  })

  describe('onUnsubscribed', () => {
    it('removes subscription from the map', () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.onUnsubscribed('sub-1')

      const subs = adapter.getSubscriptions()
      expect(subs.size).to.equal(0)
    })

    it('does not throw when removing non-existent subscription', () => {
      expect(() => adapter.onUnsubscribed('non-existent')).not.to.throw()
    })
  })

  describe('setSubscriptionExpiry', () => {
    let clock: Sinon.SinonFakeTimers

    beforeEach(() => {
      clock = Sinon.useFakeTimers({ now: new Date('2026-11-09T12:00:00.000Z') })
    })

    afterEach(() => {
      clock.restore()
    })

    const closedMessage = (subscriptionId: string) =>
      JSON.stringify(['CLOSED', subscriptionId, 'payment-required: peering access expired'])

    it('closes the subscription when paid access ends', async () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry('sub-1', new Date('2026-11-09T12:00:01.000Z'), sandbox.stub().resolves(undefined))

      await clock.tickAsync(1000)

      expect(adapter.getSubscriptions().has('sub-1')).to.be.false
      expect(client.send).to.have.been.calledWith(closedMessage('sub-1'))
    })

    it('closes with an error reason when the expiry check fails', async () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry(
        'sub-1',
        new Date('2026-11-09T12:00:01.000Z'),
        sandbox.stub().rejects(new Error('db down')),
      )

      await clock.tickAsync(1000)

      expect(adapter.getSubscriptions().has('sub-1')).to.be.false
      const closed = client.send
        .getCalls()
        .map((call: any) => JSON.parse(call.args[0]))
        .find((message: any) => message[0] === 'CLOSED')
      expect(closed).to.deep.equal(['CLOSED', 'sub-1', 'error: unable to check peering access'])
      expect(client.send).not.to.have.been.calledWith(closedMessage('sub-1'))
    })

    it('keeps the subscription open when access becomes free', async () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry('sub-1', new Date('2026-11-09T12:00:01.000Z'), sandbox.stub().resolves(null))

      await clock.tickAsync(1000)

      expect(adapter.getSubscriptions().has('sub-1')).to.be.true
      expect(client.send).not.to.have.been.calledWith(closedMessage('sub-1'))
    })

    it('clears the timer when the subscription is closed', async () => {
      const check = sandbox.stub().resolves(undefined)
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry('sub-1', new Date('2026-11-09T12:00:01.000Z'), check)
      adapter.onUnsubscribed('sub-1')

      await clock.tickAsync(1000)

      expect(check).not.to.have.been.called
    })

    it('clears the timer when the subscription id is reused', async () => {
      const check = sandbox.stub().resolves(undefined)
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry('sub-1', new Date('2026-11-09T12:00:01.000Z'), check)
      adapter.onSubscribed('sub-1', [{ kinds: [2] }])

      await clock.tickAsync(1000)

      expect(check).not.to.have.been.called
      expect(adapter.getSubscriptions().get('sub-1')).to.deep.equal([{ kinds: [2] }])
    })

    it('does not close a reused subscription when an old expiry check resolves late', async () => {
      let releaseCheck: ((periodEnd: Date | undefined) => void) | undefined
      const check = () =>
        new Promise<Date | undefined>((resolve) => {
          releaseCheck = resolve
        })
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry('sub-1', new Date('2026-11-09T12:00:00.000Z'), check)

      clock.tick(1)
      expect(releaseCheck).to.be.a('function')
      adapter.onSubscribed('sub-1', [{ kinds: [2] }])
      releaseCheck?.(undefined)
      await clock.tickAsync(0)

      expect(adapter.getSubscriptions().get('sub-1')).to.deep.equal([{ kinds: [2] }])
      expect(client.send).not.to.have.been.calledWith(closedMessage('sub-1'))
    })

    it('clears all timers when the socket closes', async () => {
      const check = sandbox.stub().resolves(undefined)
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.setSubscriptionExpiry('sub-1', new Date('2026-11-09T12:00:01.000Z'), check)
      const closeCall = client.on.getCalls().find((call: any) => call.args[0] === 'close')
      closeCall.args[1]()

      await clock.tickAsync(1000)

      expect(check).not.to.have.been.called
    })
  })

  describe('onBroadcast', () => {
    it('emits broadcast event on the WebSocket server adapter', () => {
      const emitSpy = sandbox.spy(webSocketServer, 'emit')
      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'test',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      }

      adapter.onBroadcast(event)

      expect(emitSpy).to.have.been.calledWith(WebSocketServerAdapterEvent.Broadcast, event)
    })
  })

  describe('onHeartbeat', () => {
    it('pings the client and sets alive to false', () => {
      // Adapter starts with alive = true
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      expect(client.ping).to.have.been.calledOnce
    })

    it('closes connection when client is not alive and has no subscriptions', () => {
      // First heartbeat: sets alive to false, pings
      adapter.emit(WebSocketAdapterEvent.Heartbeat)
      // Second heartbeat: alive is false, no subs -> close
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      expect(client.close).to.have.been.calledOnce
    })

    it('closes when client is not alive even if it has active subscriptions', () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])

      // First heartbeat: sets alive to false, pings
      adapter.emit(WebSocketAdapterEvent.Heartbeat)
      // Second heartbeat: alive is still false, has subs -> still close
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      expect(client.close).to.have.been.called
    })
  })

  describe('sendMessage (via Message event)', () => {
    it('sends JSON-serialized message when WebSocket is OPEN', () => {
      client.readyState = WebSocket.OPEN
      const message = ['NOTICE', 'hello']

      adapter.emit(WebSocketAdapterEvent.Message, message)

      expect(client.send).to.have.been.calledOnce
      expect(client.send.firstCall.args[0]).to.equal(JSON.stringify(message))
    })

    it('does nothing when WebSocket is not OPEN', () => {
      client.readyState = WebSocket.CLOSED
      const message = ['NOTICE', 'hello']

      adapter.emit(WebSocketAdapterEvent.Message, message)

      expect(client.send).not.to.have.been.called
    })
  })

  describe('onSendEvent (via Event event)', () => {
    it('sends event matching subscription filters', () => {
      client.readyState = WebSocket.OPEN
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).to.have.been.calledOnce
      const sent = JSON.parse(client.send.firstCall.args[0])
      expect(sent[0]).to.equal('EVENT')
      expect(sent[1]).to.equal('sub-1')
      expect(sent[2]).to.deep.equal(event)
    })

    it('counts each EVENT frame delivered to a peer', () => {
      const peer = 'd'.repeat(64)
      sandbox.stub(adapter, 'getPeerPubkey').returns(peer)
      client.readyState = WebSocket.OPEN
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).to.have.been.calledOnce
      expect(requestStats.addEventsServed).to.have.been.calledOnceWithExactly(peer, 1)
    })

    it('does not send event not matching any filter', () => {
      client.readyState = WebSocket.OPEN
      adapter.onSubscribed('sub-1', [{ kinds: [999] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).not.to.have.been.called
    })

    it('does not send restricted-kind event to unauthenticated client', () => {
      settingsFactory.returns({ nip42: { restrictedReads: { enabled: true } } })
      client.readyState = WebSocket.OPEN
      adapter.onSubscribed('sub-1', [{ kinds: [1059] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1059,
        content: 'sealed',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [['p', 'd'.repeat(64)]],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).not.to.have.been.called
    })

    it('does not send restricted-kind event to a client authenticated as somebody else', () => {
      settingsFactory.returns({ nip42: { restrictedReads: { enabled: true } } })
      client.readyState = WebSocket.OPEN
      adapter.addAuthenticatedPubkey('e'.repeat(64), '1'.repeat(64))
      adapter.onSubscribed('sub-1', [{ kinds: [1059] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1059,
        content: 'sealed',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [['p', 'd'.repeat(64)]],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).not.to.have.been.called
    })

    it('sends restricted-kind event to the authenticated recipient', () => {
      const recipient = 'd'.repeat(64)
      settingsFactory.returns({ nip42: { restrictedReads: { enabled: true } } })
      client.readyState = WebSocket.OPEN
      adapter.addAuthenticatedPubkey(recipient, '1'.repeat(64))
      adapter.onSubscribed('sub-1', [{ kinds: [1059] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1059,
        content: 'sealed',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [['p', recipient]],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).to.have.been.calledOnce
      const sent = JSON.parse(client.send.firstCall.args[0])
      expect(sent[0]).to.equal('EVENT')
      expect(sent[2]).to.deep.equal(event)
    })

    it('sends restricted-kind event to the authenticated author', () => {
      const author = 'b'.repeat(64)
      settingsFactory.returns({ nip42: { restrictedReads: { enabled: true } } })
      client.readyState = WebSocket.OPEN
      adapter.addAuthenticatedPubkey(author, '1'.repeat(64))
      adapter.onSubscribed('sub-1', [{ kinds: [4] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: author,
        kind: 4,
        content: 'ciphertext',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [['p', 'd'.repeat(64)]],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).to.have.been.calledOnce
    })

    describe('NIP-56: hidden content', () => {
      afterEach(() => {
        resetHiddenContentCache()
      })

      it('does not broadcast an event matching an actionable report when hideActionableReports is enabled', () => {
        const reportedPubkey = 'a'.repeat(64)
        markActionableTarget({ reportedPubkey, reportedEventId: null })
        settingsFactory.returns({ nip56: { enabled: true, hideActionableReports: true } })
        client.readyState = WebSocket.OPEN
        adapter.onSubscribed('sub-1', [{ kinds: [1] }])

        const event = {
          id: 'a'.repeat(64),
          pubkey: reportedPubkey,
          kind: 1,
          content: 'spam',
          created_at: 1000000,
          sig: 'c'.repeat(128),
          tags: [],
        }

        adapter.emit(WebSocketAdapterEvent.Event, event)

        expect(client.send).not.to.have.been.called
      })

      it('still broadcasts a hidden-target event when hideActionableReports is disabled', () => {
        const reportedPubkey = 'a'.repeat(64)
        markActionableTarget({ reportedPubkey, reportedEventId: null })
        settingsFactory.returns({ nip56: { enabled: true, hideActionableReports: false } })
        client.readyState = WebSocket.OPEN
        adapter.onSubscribed('sub-1', [{ kinds: [1] }])

        const event = {
          id: 'a'.repeat(64),
          pubkey: reportedPubkey,
          kind: 1,
          content: 'spam',
          created_at: 1000000,
          sig: 'c'.repeat(128),
          tags: [],
        }

        adapter.emit(WebSocketAdapterEvent.Event, event)

        expect(client.send).to.have.been.calledOnce
      })

      it('still broadcasts an unrelated event when hideActionableReports is enabled', () => {
        markActionableTarget({ reportedPubkey: 'a'.repeat(64), reportedEventId: null })
        settingsFactory.returns({ nip56: { enabled: true, hideActionableReports: true } })
        client.readyState = WebSocket.OPEN
        adapter.onSubscribed('sub-1', [{ kinds: [1] }])

        const event = {
          id: 'b'.repeat(64),
          pubkey: 'c'.repeat(64),
          kind: 1,
          content: 'hello',
          created_at: 1000000,
          sig: 'c'.repeat(128),
          tags: [],
        }

        adapter.emit(WebSocketAdapterEvent.Event, event)

        expect(client.send).to.have.been.calledOnce
      })
    })
  })

  describe('onClientClose', () => {
    it('clears all subscriptions when client disconnects', () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.onSubscribed('sub-2', [{ kinds: [2] }])

      // Trigger the close handler
      const closeCall = client.on.getCalls().find((call: any) => call.args[0] === 'close')
      const onClose = closeCall.args[1]
      onClose()

      expect(adapter.getSubscriptions().size).to.equal(0)
    })

    it('removes all listeners from client', () => {
      const closeCall = client.on.getCalls().find((call: any) => call.args[0] === 'close')
      const onClose = closeCall.args[1]
      onClose()

      expect(client.removeAllListeners).to.have.been.calledOnce
    })
  })

  describe('onClientPong', () => {
    it('marks client as alive', () => {
      // First heartbeat sets alive = false
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      // Trigger pong handler - should set alive = true
      const pongCall = client.on.getCalls().find((call: any) => call.args[0] === 'pong')
      const onPong = pongCall.args[1]
      onPong()

      // Next heartbeat should not close (alive was reset to true)
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      expect(client.close).not.to.have.been.called
    })
  })

  describe('onClientPing', () => {
    it('responds with pong', () => {
      const pingCall = client.on.getCalls().find((call: any) => call.args[0] === 'ping')
      const onPing = pingCall.args[1]
      const data = Buffer.from('ping-data')

      onPing(data)

      expect(client.pong).to.have.been.calledOnceWithExactly(data)
    })
  })

  describe('error handling', () => {
    it('closes client on RangeError with max payload exceeded', () => {
      const errorCall = client.on.getCalls().find((call: any) => call.args[0] === 'error')
      const onError = errorCall.args[1]

      const error = new RangeError('Max payload size exceeded')

      onError(error)

      expect(client.close).to.have.been.calledOnce
    })

    it('closes client on RSV1 compression error', () => {
      const errorCall = client.on.getCalls().find((call: any) => call.args[0] === 'error')
      const onError = errorCall.args[1]

      const error = new RangeError('Invalid WebSocket frame: RSV1 must be clear')

      onError(error)

      expect(client.close).to.have.been.calledOnce
    })

    it('closes client on generic errors', () => {
      const errorCall = client.on.getCalls().find((call: any) => call.args[0] === 'error')
      const onError = errorCall.args[1]

      const error = new Error('something went wrong')

      onError(error)

      expect(client.close).to.have.been.calledOnce
    })
  })

  describe('onClientMessage', () => {
    it('handles invalid JSON gracefully', async () => {
      client.readyState = WebSocket.OPEN

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      await onMessage(Buffer.from('not-json'))

      // Should send a NOTICE about invalid message
      expect(client.send).to.have.been.calledOnce
      const sent = JSON.parse(client.send.firstCall.args[0])
      expect(sent[0]).to.equal('NOTICE')
    })

    describe('when rate limited', () => {
      let onMessage: (raw: Buffer) => Promise<void>

      const sentFrame = () => JSON.parse(client.send.firstCall.args[0])

      beforeEach(() => {
        client.readyState = WebSocket.OPEN

        settingsFactory.returns({
          network: { remoteIpHeader: '' },
          limits: {
            message: {
              rateLimits: [{ period: 60000, rate: 1 }],
              ipWhitelist: [],
            },
          },
        })

        slidingWindowRateLimiter.returns({
          hit: sandbox.stub().resolves({ limited: true }),
        })

        onMessage = client.on.getCalls().find((call: any) => call.args[0] === 'message').args[1]
      })

      it('sends a rate-limited notice for non-read messages', async () => {
        await onMessage(Buffer.from(JSON.stringify(['EVENT', {}])))

        expect(client.send).to.have.been.calledOnce
        expect(sentFrame()).to.deep.equal(['NOTICE', 'rate limited'])
      })

      it('closes a REQ with the tripped window as backoff hint', async () => {
        await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub1', { kinds: [1] }])))

        expect(client.send).to.have.been.calledOnce
        expect(sentFrame()).to.deep.equal(['CLOSED', 'sub1', 'rate-limited: slow down', '60000'])
      })

      it('ends an active subscription and aborts its in-flight read before CLOSED', async () => {
        adapter.onSubscribed('sub1', [{ kinds: [1] }])

        const abort = sandbox.stub()
        let unblockFirstReq!: () => void
        const firstReqBlocked = new Promise<void>((resolve) => {
          unblockFirstReq = resolve
        })
        const inFlightHandler = {
          activeSubscriptionId: 'sub1',
          abort,
          handleMessage: sandbox.stub().returns(firstReqBlocked),
        }

        const hitStub = sandbox.stub()
        hitStub.onFirstCall().resolves({ limited: false })
        hitStub.resolves({ limited: true })
        slidingWindowRateLimiter.returns({ hit: hitStub })
        createMessageHandler.returns(inFlightHandler)

        const firstReq = onMessage(Buffer.from(JSON.stringify(['REQ', 'sub1', { kinds: [1] }])))
        await Promise.resolve()

        await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub1', { kinds: [7] }])))

        expect(abort).to.have.been.calledOnce
        expect(adapter.getSubscriptions().has('sub1')).to.equal(false)
        expect(JSON.parse(client.send.lastCall.args[0])).to.deep.equal([
          'CLOSED',
          'sub1',
          'rate-limited: slow down',
          '60000',
        ])

        unblockFirstReq()
        await firstReq.catch(() => undefined)
      })

      it('closes a COUNT with the tripped window as backoff hint', async () => {
        await onMessage(Buffer.from(JSON.stringify(['COUNT', 'q1', { kinds: [1] }])))

        expect(client.send).to.have.been.calledOnce
        expect(sentFrame()).to.deep.equal(['CLOSED', 'q1', 'rate-limited: slow down', '60000'])
      })

      // The strategy's own estimate wins when it has one: a sliding window's
      // period is the upper bound, an EWMA half-life is not.
      it("sends the limiter's own backoff when it has one", async () => {
        slidingWindowRateLimiter.returns({
          hit: sandbox.stub().resolves({ limited: true, retryAfterMs: 120000 }),
        })

        await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub1', { kinds: [1] }])))

        expect(sentFrame()).to.deep.equal(['CLOSED', 'sub1', 'rate-limited: slow down', '120000'])
      })

      it('buckets the limit by message type, so a REQ is not refused for EVENTs', async () => {
        const hitStub = sandbox.stub()
        hitStub.withArgs(Sinon.match(/:message:EVENT:/)).resolves({ limited: true })
        hitStub.withArgs(Sinon.match(/:message:REQ:/)).resolves({ limited: false })
        slidingWindowRateLimiter.returns({ hit: hitStub })

        await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub1', { kinds: [1] }])))

        expect(hitStub).to.have.been.calledOnceWithExactly('127.0.0.1:message:REQ:60000', 1, { period: 60000, rate: 1 })
      })

      it('uses peer limits and a separate bucket for a recognized peer', async () => {
        const peerPubkey = 'a'.repeat(64)
        settingsFactory.returns({
          network: { remoteIpHeader: '' },
          peering: {
            enabled: true,
            peers: [{ pubkey: peerPubkey, relayUrl: 'wss://peer.example.com' }],
          },
          limits: {
            message: { rateLimits: [{ period: 60000, rate: 1 }], ipWhitelist: [] },
            peer: { message: { rateLimits: [{ period: 60000, rate: 100 }], ipWhitelist: [] } },
          },
        })
        adapter.addAuthenticatedPubkey(peerPubkey, '1'.repeat(64))
        adapter.setPeerPubkey(peerPubkey)

        const hitStub = sandbox.stub().resolves({ limited: false })
        slidingWindowRateLimiter.returns({ hit: hitStub })

        await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub1', { kinds: [1] }])))

        expect(hitStub).to.have.been.calledOnceWithExactly('127.0.0.1:peer-message:REQ:60000', 1, {
          period: 60000,
          rate: 100,
        })
      })

      // A closed set of types, or a client could rotate invented ones and keep
      // every bucket empty.
      it('buckets an invented message type with everything else unrecognised', async () => {
        const hitStub = sandbox.stub().resolves({ limited: false })
        slidingWindowRateLimiter.returns({ hit: hitStub })

        await onMessage(Buffer.from(JSON.stringify(['AAAA'])))
        await onMessage(Buffer.from(JSON.stringify(['BBBB'])))

        expect(hitStub.firstCall.args[0]).to.equal('127.0.0.1:message:OTHER:60000')
        expect(hitStub.secondCall.args[0]).to.equal('127.0.0.1:message:OTHER:60000')
      })

      it('falls back to the notice when the frame is not valid JSON', async () => {
        await onMessage(Buffer.from('not-json'))

        expect(client.send).to.have.been.calledOnce
        expect(sentFrame()).to.deep.equal(['NOTICE', 'rate limited'])
      })
    })

    it('stops hitting subsequent rate limit windows once one is exceeded', async () => {
      client.readyState = WebSocket.OPEN

      const hitStub = sandbox.stub().resolves({ limited: true })

      settingsFactory.returns({
        network: { remoteIpHeader: '' },
        limits: {
          message: {
            rateLimits: [
              { period: 60000, rate: 1 },
              { period: 180, rate: 3 },
            ],
            ipWhitelist: [],
          },
        },
      })

      slidingWindowRateLimiter.returns({ hit: hitStub })

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      await onMessage(Buffer.from(JSON.stringify(['EVENT', {}])))

      expect(hitStub).to.have.been.calledOnce
    })

    it('does not rate limit when no rateLimits are configured', async () => {
      client.readyState = WebSocket.OPEN

      settingsFactory.returns({
        network: { remoteIpHeader: '' },
        limits: {
          message: {},
        },
      })

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      // Invalid JSON will cause a parsing NOTICE, not a rate-limit NOTICE
      await onMessage(Buffer.from('invalid'))

      expect(client.send).to.have.been.calledOnce
      const sent = JSON.parse(client.send.firstCall.args[0])
      expect(sent[0]).to.equal('NOTICE')
      expect(sent[1]).not.to.include('rate limited')
    })

    it('does not rate limit when client IP is whitelisted', async () => {
      client.readyState = WebSocket.OPEN

      settingsFactory.returns({
        network: { remoteIpHeader: '' },
        limits: {
          message: {
            rateLimits: [{ period: 60000, rate: 0 }],
            ipWhitelist: ['127.0.0.1'],
          },
        },
      })

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      await onMessage(Buffer.from('invalid'))

      // Should get a parsing error NOTICE, not a rate-limit NOTICE
      expect(client.send).to.have.been.calledOnce
      const sent = JSON.parse(client.send.firstCall.args[0])
      expect(sent[1]).not.to.include('rate limited')
    })

    it('sets alive to true when message is received', async () => {
      // First heartbeat sets alive = false
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      // Receiving any message sets alive = true
      await onMessage(Buffer.from('invalid'))

      // Next heartbeat should NOT close (alive was reset by message)
      adapter.emit(WebSocketAdapterEvent.Heartbeat)

      expect(client.close).not.to.have.been.called
    })

    it('handles AbortError without sending notice', async () => {
      client.readyState = WebSocket.OPEN

      settingsFactory.returns({
        network: { remoteIpHeader: '' },
        limits: { message: {} },
      })

      const abortError = new Error('aborted')
      abortError.name = 'AbortError'

      createMessageHandler.returns({
        handleMessage: sandbox.stub().rejects(abortError),
      })

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub-1', {}])))

      // AbortError should NOT send a NOTICE to client
      expect(client.send).not.to.have.been.called
    })

    it('accepts a REQ with more than ten filters so peer limits can apply', async () => {
      client.readyState = WebSocket.OPEN
      settingsFactory.returns({ network: { remoteIpHeader: '' }, limits: { message: {} } })

      const handleMessage = sandbox.stub().resolves()
      createMessageHandler.returns({ handleMessage })

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]
      const filters = Array.from({ length: 11 }, (_, index) => ({ kinds: [index + 1] }))

      await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub-1', ...filters])))

      expect(handleMessage).to.have.been.calledOnce
      expect(client.send).not.to.have.been.called
    })

    it('accepts a COUNT with more than ten filters so peer limits can apply', async () => {
      client.readyState = WebSocket.OPEN
      settingsFactory.returns({ network: { remoteIpHeader: '' }, limits: { message: {} } })

      const handleMessage = sandbox.stub().resolves()
      createMessageHandler.returns({ handleMessage })

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]
      const filters = Array.from({ length: 11 }, (_, index) => ({ kinds: [index + 1] }))

      await onMessage(Buffer.from(JSON.stringify(['COUNT', 'q-1', ...filters])))

      expect(handleMessage).to.have.been.calledOnce
      expect(client.send).not.to.have.been.called
    })

    it('returns early when no handler is found for message', async () => {
      client.readyState = WebSocket.OPEN

      settingsFactory.returns({
        network: { remoteIpHeader: '' },
        limits: { message: {} },
      })

      createMessageHandler.returns(null)

      const messageCall = client.on.getCalls().find((call: any) => call.args[0] === 'message')
      const onMessage = messageCall.args[1]

      // Should not throw and should not send any message
      await onMessage(Buffer.from(JSON.stringify(['REQ', 'sub-1', {}])))

      expect(client.send).not.to.have.been.called
    })
  })

  describe('onSendEvent edge cases', () => {
    it('sends event to multiple matching subscriptions', () => {
      client.readyState = WebSocket.OPEN
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])
      adapter.onSubscribed('sub-2', [{ kinds: [1] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).to.have.been.calledTwice
    })

    it('compiles a subscription once, not on every event', () => {
      let reads = 0
      const criteria = new Proxy(['e'.repeat(64)], {
        get(target, property, receiver) {
          if (property === '0') {
            reads++
          }
          return Reflect.get(target, property, receiver)
        },
      })
      adapter.onSubscribed('sub-1', [{ '#p': criteria }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [['p', 'f'.repeat(64)]],
      }
      for (let count = 0; count < 5; count++) {
        adapter.emit(WebSocketAdapterEvent.Event, event)
      }

      expect(reads).to.equal(1)
      expect(client.send).not.to.have.been.called
    })

    it('reads the tags of an event once for every subscription sharing its tag index', () => {
      let reads = 0
      const tags = [
        ['p', 'f'.repeat(64)],
        ['t', 'nostr'],
      ].map(
        (tag) =>
          new Proxy(tag, {
            get(target, property, receiver) {
              if (property === '0' || property === '1') {
                reads++
              }
              return Reflect.get(target, property, receiver)
            },
          }),
      )
      adapter.onSubscribed('sub-1', [{ '#p': ['e'.repeat(64)] }])
      adapter.onSubscribed('sub-2', [{ '#t': ['bitcoin'] }, { '#p': ['d'.repeat(64)] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags,
      }
      const tagIndex = new EventTagIndex(tags as Tag[])
      adapter.emit(WebSocketAdapterEvent.Event, event, tagIndex)
      adapter.emit(WebSocketAdapterEvent.Event, event, tagIndex)

      expect(reads).to.equal(4)
      expect(client.send).not.to.have.been.called
    })

    it('keeps delivering when an event has a tag without a value or a malformed tag', () => {
      adapter.onSubscribed('sub-1', [{ '#g': ['u4*'] }])
      adapter.onSubscribed('sub-2', [{ '#p': ['f'.repeat(64)] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [['g'], {}, [{ toString: null }, 'f'.repeat(64)], ['p', 'f'.repeat(64)]],
      }
      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).to.have.been.calledOnce
      expect(JSON.parse(client.send.firstCall.args[0])).to.deep.equal(['EVENT', 'sub-2', event])
    })

    it('does not send when socket is not OPEN', () => {
      client.readyState = WebSocket.CLOSED
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])

      const event = {
        id: 'a'.repeat(64),
        pubkey: 'b'.repeat(64),
        kind: 1,
        content: 'hello',
        created_at: 1000000,
        sig: 'c'.repeat(128),
        tags: [],
      }

      adapter.emit(WebSocketAdapterEvent.Event, event)

      expect(client.send).not.to.have.been.called
    })
  })

  describe('getSubscriptions edge cases', () => {
    it('returns a copy that does not affect internal state', () => {
      adapter.onSubscribed('sub-1', [{ kinds: [1] }])

      const subs = adapter.getSubscriptions()
      subs.delete('sub-1')

      // Internal state should not be affected
      expect(adapter.getSubscriptions().size).to.equal(1)
    })
  })

  describe('IPv6 support', () => {
    it('handles IPv6 client address', () => {
      const ipv6Request = {
        headers: {
          'sec-websocket-key': Buffer.from('ipv6-key', 'utf8').toString('base64'),
        },
        socket: {
          remoteAddress: '::1',
        },
      }

      const ipv6Adapter = new WebSocketAdapter(
        client,
        ipv6Request as any,
        webSocketServer as any,
        createMessageHandler,
        slidingWindowRateLimiter,
        settingsFactory,
      )

      expect(ipv6Adapter.getClientAddress()).to.equal('::1')
      ipv6Adapter.removeAllListeners()
    })
  })

  describe('NIP-42 authentication', () => {
    it('sends AUTH challenge message on construction', () => {
      const freshClient = {
        on: sandbox.stub().returnsThis(),
        send: sandbox.stub(),
        close: sandbox.stub(),
        ping: sandbox.stub(),
        pong: sandbox.stub(),
        readyState: WebSocket.OPEN,
        removeAllListeners: sandbox.stub(),
      }
      const freshAdapter = new WebSocketAdapter(
        freshClient as any,
        request,
        webSocketServer as any,
        createMessageHandler,
        slidingWindowRateLimiter,
        settingsFactory,
      )

      expect(freshClient.send).to.have.been.calledOnce
      const sent = JSON.parse(freshClient.send.firstCall.args[0])
      expect(sent[0]).to.equal('AUTH')
      expect(sent[1]).to.be.a('string')
      expect(sent[1].length).to.be.greaterThan(0)
      freshAdapter.removeAllListeners()
    })

    it('getChallenge returns a non-empty string', () => {
      const challenge = adapter.getChallenge()
      expect(challenge).to.be.a('string')
      expect(challenge.length).to.be.greaterThan(0)
    })

    it('getChallenge returns consistent value for the same adapter', () => {
      const c1 = adapter.getChallenge()
      const c2 = adapter.getChallenge()
      expect(c1).to.equal(c2)
    })

    it('getAuthenticatedPubkeys returns empty set initially', () => {
      const pubkeys = adapter.getAuthenticatedPubkeys()
      expect(pubkeys.size).to.equal(0)
    })

    it('addAuthenticatedPubkey adds a pubkey without rotating the challenge', () => {
      const pubkey = 'a'.repeat(64)
      const previousChallenge = adapter.getChallenge()
      const sendCallsBefore = (client.send as Sinon.SinonStub).callCount

      expect(adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))).to.equal(true)

      const pubkeys = adapter.getAuthenticatedPubkeys()
      expect(pubkeys.size).to.equal(1)
      expect(pubkeys.has(pubkey)).to.be.true
      expect(adapter.getChallenge()).to.equal(previousChallenge)
      expect((client.send as Sinon.SinonStub).callCount).to.equal(sendCallsBefore)
    })

    it('addAuthenticatedPubkey supports multiple pubkeys', () => {
      const pk1 = 'a'.repeat(64)
      const pk2 = 'b'.repeat(64)
      const challengeBefore = adapter.getChallenge()
      expect(adapter.addAuthenticatedPubkey(pk1, '1'.repeat(64))).to.equal(true)
      expect(adapter.addAuthenticatedPubkey(pk2, '2'.repeat(64))).to.equal(true)

      const pubkeys = adapter.getAuthenticatedPubkeys()
      expect(pubkeys.size).to.equal(2)
      expect(pubkeys.has(pk1)).to.be.true
      expect(pubkeys.has(pk2)).to.be.true
      // Same challenge must remain valid for subsequent AUTH messages (NIP-42).
      expect(adapter.getChallenge()).to.equal(challengeBefore)
    })

    it('addAuthenticatedPubkey deduplicates same pubkey', () => {
      const pubkey = 'a'.repeat(64)
      expect(adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))).to.equal(true)
      expect(adapter.addAuthenticatedPubkey(pubkey, '2'.repeat(64))).to.equal(true)

      const pubkeys = adapter.getAuthenticatedPubkeys()
      expect(pubkeys.size).to.equal(1)
    })

    it('rejects replayed AUTH event ids', () => {
      const pubkey = 'a'.repeat(64)
      const eventId = '1'.repeat(64)
      expect(adapter.addAuthenticatedPubkey(pubkey, eventId)).to.equal(true)
      expect(adapter.addAuthenticatedPubkey(pubkey, eventId)).to.equal(false)
    })

    it('exposes a peer pubkey only after it authenticates', () => {
      const pubkey = 'a'.repeat(64)
      settingsFactory.returns({
        peering: { enabled: true, peers: [{ pubkey, relayUrl: 'wss://peer.example.com' }] },
      })

      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(undefined)

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(pubkey)
    })

    it('drops peer status when the AUTH session expires', () => {
      const clock = sandbox.useFakeTimers({ now: 1_700_000_000_000 })
      const pubkey = 'a'.repeat(64)
      settingsFactory.returns({
        nip42: { sessionExpirySeconds: 60 },
        peering: { enabled: true, peers: [{ pubkey, relayUrl: 'wss://peer.example.com' }] },
      })

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(pubkey)

      clock.tick(60_000)
      expect(adapter.getPeerPubkey()).to.equal(undefined)
    })

    it('revokes peer status when the peer is disabled or removed from settings', () => {
      const pubkey = 'a'.repeat(64)
      const peer = { pubkey, relayUrl: 'wss://peer.example.com' }
      settingsFactory.returns({ peering: { enabled: true, peers: [peer] } })

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(pubkey)

      settingsFactory.returns({ peering: { enabled: true, peers: [{ ...peer, enabled: false }] } })
      expect(adapter.getPeerPubkey()).to.equal(undefined)

      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(undefined)

      settingsFactory.returns({ peering: { enabled: true, peers: [] } })
      expect(adapter.getPeerPubkey()).to.equal(undefined)
    })

    it('rechecks a required owner agreement against live settings', () => {
      const pubkey = 'a'.repeat(64)
      const terms = [{ amount: 21000, unit: 'msats', period: 2592000 }]
      const scopes = [{ kinds: [1] }]
      const settings = {
        peering: {
          enabled: true,
          ownerAttestation: 'required' as const,
          peers: [{ pubkey, relayUrl: 'wss://peer.example.com' }],
          terms,
          scopes,
        },
      }
      settingsFactory.returns(settings)

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey, {
        termsHash: peeringTermsHash(terms),
        scopes,
        ownerPubkey: 'b'.repeat(64),
      })
      expect(adapter.getPeerPubkey()).to.equal(pubkey)

      settingsFactory.returns({
        ...settings,
        peering: { ...settings.peering, terms: [{ amount: 22000, unit: 'msats', period: 2592000 }] },
      })
      expect(adapter.getPeerPubkey()).to.equal(undefined)
    })

    it('fails closed when a configured owner pin cannot be parsed', () => {
      const pubkey = 'a'.repeat(64)
      const terms = [{ amount: 21000, unit: 'msats', period: 2592000 }]
      const scopes = [{ kinds: [1] }]
      settingsFactory.returns({
        peering: {
          enabled: true,
          ownerAttestation: 'required',
          peers: [{ pubkey, relayUrl: 'wss://peer.example.com', ownerPubkey: 'not-a-pubkey' }],
          terms,
          scopes,
        },
      })

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey, {
        termsHash: peeringTermsHash(terms),
        scopes,
        ownerPubkey: 'b'.repeat(64),
      })

      expect(adapter.getPeerPubkey()).to.equal(undefined)
    })

    it('requires an agreement for a required policy', () => {
      const pubkey = 'a'.repeat(64)
      settingsFactory.returns({
        peering: {
          enabled: true,
          ownerAttestation: 'required',
          peers: [{ pubkey, relayUrl: 'wss://peer.example.com' }],
          terms: [],
          scopes: [],
        },
      })

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(undefined)
    })

    it('clears peer status explicitly', () => {
      const pubkey = 'a'.repeat(64)
      settingsFactory.returns({
        peering: { enabled: true, peers: [{ pubkey, relayUrl: 'wss://peer.example.com' }] },
      })

      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      adapter.setPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(pubkey)

      adapter.clearPeerPubkey('b'.repeat(64))
      expect(adapter.getPeerPubkey()).to.equal(pubkey)

      adapter.clearPeerPubkey(pubkey)
      expect(adapter.getPeerPubkey()).to.equal(undefined)
    })

    it('expires authenticated pubkeys after sessionExpirySeconds', () => {
      const clock = sandbox.useFakeTimers({ now: 1_700_000_000_000 })
      settingsFactory.returns({ nip42: { sessionExpirySeconds: 60 } })

      const pubkey = 'a'.repeat(64)
      adapter.addAuthenticatedPubkey(pubkey, '1'.repeat(64))
      expect(adapter.getAuthenticatedPubkeys().has(pubkey)).to.be.true

      clock.tick(60_000)
      expect(adapter.getAuthenticatedPubkeys().has(pubkey)).to.be.false
    })

    it('generates different challenges for different adapters', () => {
      const adapter2 = new WebSocketAdapter(
        client,
        request,
        webSocketServer as any,
        createMessageHandler,
        slidingWindowRateLimiter,
        settingsFactory,
      )

      expect(adapter.getChallenge()).not.to.equal(adapter2.getChallenge())
      adapter2.removeAllListeners()
    })
  })

  describe('waitForWritable', () => {
    it('resolves immediately when nothing has been sent', async () => {
      await adapter.waitForWritable()

      expect(client.send).not.to.have.been.called
    })

    it('resolves once the send callback reports the frame as flushed', async () => {
      let sendCallback: (() => void) | undefined
      ;(client.send as Sinon.SinonStub).callsFake((_data: string, callback: () => void) => {
        sendCallback = callback
      })

      adapter.emit(WebSocketAdapterEvent.Message, ['NOTICE', 'hello'])

      let resolved = false
      const pending = adapter.waitForWritable().then(() => {
        resolved = true
      })
      await Promise.resolve()
      expect(resolved).to.equal(false)

      sendCallback?.()
      await pending

      expect(resolved).to.equal(true)
    })

    it('resolves immediately when the socket is not open', async () => {
      client.readyState = WebSocket.CLOSED

      await adapter.waitForWritable()

      expect(client.send).not.to.have.been.called
    })
  })

  describe('NIP-77 negentropy sessions', () => {
    const emptyStorage = () => {
      const storage = new NegentropyStorageVector()
      storage.seal()

      return new Negentropy(storage)
    }

    const openSession = (id: string, idleTimeoutMs = 60000) => {
      const sessions = adapter.getNegentropySessions()
      sessions.activate(
        id,
        sessions.reserve(id, 3) as symbol,
        { negentropy: emptyStorage(), filter: {} },
        idleTimeoutMs,
      )
    }

    const sentMessages = () => client.send.getCalls().map((call: any) => JSON.parse(call.args[0]))

    const triggerMessage = async (payload: unknown) => {
      const call = client.on.getCalls().find((c: any) => c.args[0] === 'message')
      await call.args[1](Buffer.from(JSON.stringify(payload)))
    }

    it('hands the same sessions to every caller', () => {
      expect(adapter.getNegentropySessions()).to.equal(adapter.getNegentropySessions())
    })

    it('dispatches NEG-OPEN, NEG-MSG and NEG-CLOSE to a message handler', async () => {
      const handleMessage = sandbox.stub().resolves()
      createMessageHandler.returns({ handleMessage })

      await triggerMessage(['NEG-OPEN', 'sync1', { kinds: [1] }, '6100000200'])
      await triggerMessage(['NEG-MSG', 'sync1', '6100'])
      await triggerMessage(['NEG-CLOSE', 'sync1'])

      expect(handleMessage.getCalls().map((call: any) => call.args[0][0])).to.deep.equal([
        'NEG-OPEN',
        'NEG-MSG',
        'NEG-CLOSE',
      ])
    })

    it('replies with a NOTICE to a NEG-OPEN whose initial message is not hex', async () => {
      await triggerMessage(['NEG-OPEN', 'sync1', {}, 'not hex'])

      expect(createMessageHandler).to.not.have.been.called
      expect(sentMessages()).to.have.lengthOf(1)
      expect(sentMessages()[0][0]).to.equal('NOTICE')
      expect(sentMessages()[0][1]).to.match(/^invalid:/)
    })

    it('tells the client when a session times out', () => {
      const clock = sandbox.useFakeTimers()
      openSession('sync1', 1000)

      clock.tick(1000)

      expect(sentMessages()).to.deep.include(['NEG-ERR', 'sync1', 'closed: negentropy session timed out'])
      expect(adapter.getNegentropySessions().getSessionIds()).to.deep.equal([])
    })

    it('drops every session and its timer when the client disconnects', () => {
      const clock = sandbox.useFakeTimers()
      openSession('sync1', 1000)
      const onClose = client.on.getCalls().find((call: any) => call.args[0] === 'close').args[1]

      onClose()
      clock.tick(5000)

      expect(adapter.getNegentropySessions().getSessionIds()).to.deep.equal([])
      expect(sentMessages().filter((message: any[]) => message[0] === 'NEG-ERR')).to.deep.equal([])
    })

    it('tells the client its sessions are closed when the relay drains', () => {
      openSession('a')
      openSession('b')

      adapter.drainAndClose('relay shutting down')

      expect(sentMessages()).to.deep.include(['NEG-ERR', 'a', 'closed: relay shutting down'])
      expect(sentMessages()).to.deep.include(['NEG-ERR', 'b', 'closed: relay shutting down'])
      expect(adapter.getNegentropySessions().getSessionIds()).to.deep.equal([])
    })
  })
})
