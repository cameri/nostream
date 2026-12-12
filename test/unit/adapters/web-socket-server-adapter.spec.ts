import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import EventEmitter from 'events'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'
import * as rateLimiterMiddleware from '../../../src/handlers/request-handlers/rate-limiter-middleware'

chai.use(sinonChai)
chai.use(chaiAsPromised)

const { expect } = chai

import { WebSocketServerAdapter } from '../../../src/adapters/web-socket-server-adapter'
import { WebSocketAdapterEvent, WebSocketServerAdapterEvent } from '../../../src/constants/adapter'
import { EventTagIndex } from '../../../src/utils/event'
import * as shutdownState from '../../../src/utils/shutdown-state'

describe('WebSocketServerAdapter', () => {
  let sandbox: Sinon.SinonSandbox
  let webServer: any
  let webSocketServer: any
  let createWebSocketAdapter: Sinon.SinonStub
  let settings: any
  let adapter: WebSocketServerAdapter
  let isRateLimitedStub: Sinon.SinonStub

  let originalConsoleError: typeof console.error
  let originalDrainTimeout: string | undefined

  const flushClose = async (callback?: () => void) => {
    adapter.close(callback)
    await sandbox.clock.runAllAsync()
  }

  const createMockClient = (overrides: Record<string, unknown> = {}) =>
    Object.assign(new EventEmitter(), {
      readyState: 1,
      pause: sandbox.stub(),
      resume: sandbox.stub(),
      terminate: sandbox.stub(),
      close: sandbox.stub(),
      ...overrides,
    })

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    sandbox.useFakeTimers()
    originalDrainTimeout = process.env.WS_DRAIN_TIMEOUT_MS
    process.env.WS_DRAIN_TIMEOUT_MS = '0'
    shutdownState.resetDrainingState()
    originalConsoleError = console.error
    console.error = () => undefined

    isRateLimitedStub = sandbox.stub(rateLimiterMiddleware, 'isRateLimited').resolves(false)

    webServer = {
      on: sandbox.stub().returnsThis(),
      once: sandbox.stub().returnsThis(),
      close: sandbox.stub(),
      removeAllListeners: sandbox.stub(),
      listen: sandbox.stub(),
    }

    webSocketServer = {
      on: sandbox.stub().returnsThis(),
      clients: new Set(),
      close: sandbox.stub(),
      removeAllListeners: sandbox.stub(),
    }

    createWebSocketAdapter = sandbox.stub()

    settings = () =>
      ({
        network: {
          remoteIpHeader: '',
        },
        limits: {
          connection: {
            rateLimits: [],
          },
        },
      }) as any

    adapter = new WebSocketServerAdapter(webServer, webSocketServer, createWebSocketAdapter, settings)
  })

  afterEach(() => {
    console.error = originalConsoleError
    webServer.close.callsFake((cb: () => void) => cb())
    webSocketServer.clients = new Set()
    webSocketServer.close.callsFake((cb: () => void) => cb())
    adapter.close()
    sandbox.restore()
    shutdownState.resetDrainingState()
    if (originalDrainTimeout === undefined) {
      delete process.env.WS_DRAIN_TIMEOUT_MS
    } else {
      process.env.WS_DRAIN_TIMEOUT_MS = originalDrainTimeout
    }
  })

  describe('constructor', () => {
    it('registers broadcast event listener on itself', () => {
      expect(adapter.listenerCount(WebSocketServerAdapterEvent.Broadcast)).to.be.greaterThan(0)
    })

    it('registers connection event listener on webSocketServer', () => {
      expect(webSocketServer.on).to.have.been.calledWith(WebSocketServerAdapterEvent.Connection)
    })

    it('registers error event listener on webSocketServer', () => {
      expect(webSocketServer.on).to.have.been.calledWith('error')
    })

    it('registers the peering revoke listener on itself', () => {
      expect(adapter.listenerCount(WebSocketServerAdapterEvent.PeeringRevoke)).to.be.greaterThan(0)
    })
  })

  describe('getConnectedClients', () => {
    it('returns 0 when no clients are connected', () => {
      webSocketServer.clients = new Set()

      expect(adapter.getConnectedClients()).to.equal(0)
    })

    it('counts only clients with OPEN readyState', () => {
      const OPEN = 1
      const CLOSING = 2

      webSocketServer.clients = new Set([{ readyState: OPEN }, { readyState: OPEN }, { readyState: CLOSING }] as any)

      expect(adapter.getConnectedClients()).to.equal(2)
    })
  })

  describe('close', () => {
    it('calls parent close which closes webServer', async () => {
      webServer.close.callsFake((cb: () => void) => cb())
      webSocketServer.close.callsFake((cb: () => void) => cb())

      await flushClose()

      expect(webServer.close).to.have.been.calledOnce
    })

    it('drains connected WebSocket clients before closing the server', async () => {
      const drainAndCloseStub1 = sandbox.stub()
      const drainAndCloseStub2 = sandbox.stub()
      const client1 = createMockClient()
      const client2 = createMockClient()

      const mockAdapter1 = {
        drainAndClose: drainAndCloseStub1,
        getClientId: () => 'client-1',
        getClientAddress: () => '127.0.0.1',
      }
      const mockAdapter2 = {
        drainAndClose: drainAndCloseStub2,
        getClientId: () => 'client-2',
        getClientAddress: () => '127.0.0.2',
      }

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]

      webSocketServer.clients = new Set([client1, client2] as any)
      createWebSocketAdapter.callsFake(([client]: [typeof client1, unknown, unknown]) => {
        if (client === client1) {
          return mockAdapter1
        }
        if (client === client2) {
          return mockAdapter2
        }
      })

      await onConnection(client1, { headers: {}, socket: { remoteAddress: '127.0.0.1' } })
      await onConnection(client2, { headers: {}, socket: { remoteAddress: '127.0.0.2' } })

      webServer.close.callsFake((cb: () => void) => cb())
      webSocketServer.close.callsFake((cb: () => void) => cb())

      await flushClose()

      expect(drainAndCloseStub1).to.have.been.calledOnce
      expect(drainAndCloseStub2).to.have.been.calledOnce
      expect(webSocketServer.close).to.have.been.calledOnce
    })

    it('terminates clients that remain open after the drain timeout', async () => {
      process.env.WS_DRAIN_TIMEOUT_MS = '1000'

      const terminateStub = sandbox.stub()
      const client = {
        readyState: 1,
        close: sandbox.stub(),
        terminate: terminateStub,
        once: sandbox.stub(),
      }

      webSocketServer.clients = new Set([client] as any)
      webServer.close.callsFake((cb: () => void) => cb())
      webSocketServer.close.callsFake((cb: () => void) => cb())

      adapter.close()
      await sandbox.clock.tickAsync(1000)

      expect(terminateStub).to.have.been.calledOnce
    })

    it('closes the webSocketServer after draining clients', async () => {
      webSocketServer.clients = new Set()
      webServer.close.callsFake((cb: () => void) => cb())
      webSocketServer.close.callsFake((cb: () => void) => cb())

      await flushClose()

      expect(webSocketServer.close).to.have.been.calledOnce
    })

    it('invokes callback after full close', async () => {
      const callback = sandbox.stub()
      webSocketServer.clients = new Set()
      webServer.close.callsFake((cb: () => void) => cb())
      webSocketServer.close.callsFake((cb: () => void) => cb())

      await flushClose(callback)

      expect(callback).to.have.been.calledOnce
    })

    it('removes all listeners from webSocketServer after close', async () => {
      webSocketServer.clients = new Set()
      webServer.close.callsFake((cb: () => void) => cb())
      webSocketServer.close.callsFake((cb: () => void) => cb())

      await flushClose()

      expect(webSocketServer.removeAllListeners).to.have.been.calledOnce
    })
  })

  describe('onBroadcast', () => {
    it('emits event to adapters of all OPEN clients', async () => {
      const emitStub = sandbox.stub()

      const mockClient = createMockClient()
      webSocketServer.clients = new Set([mockClient] as any)

      const mockAdapter = {
        emit: emitStub,
        getClientId: () => 'test-id',
        getClientAddress: () => '127.0.0.1',
      }
      createWebSocketAdapter.returns(mockAdapter)

      // Populate the WeakMap by invoking onConnection
      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockReq = {
        headers: {},
        socket: { remoteAddress: '127.0.0.1' },
      }
      await onConnection(mockClient, mockReq)

      const event = { id: 'test', pubkey: 'test', kind: 1, content: '', created_at: 0, sig: 'test', tags: [] }
      adapter.emit(WebSocketServerAdapterEvent.Broadcast, event)

      expect(emitStub).to.have.been.calledWith(WebSocketAdapterEvent.Event, event)
    })

    it('gives every client of one broadcast the same tag index', async () => {
      const client1 = createMockClient()
      const client2 = createMockClient()
      const emit1 = sandbox.stub()
      const emit2 = sandbox.stub()
      webSocketServer.clients = new Set([client1, client2] as any)
      createWebSocketAdapter.callsFake(([client]: [typeof client1, unknown, unknown]) => ({
        emit: client === client1 ? emit1 : emit2,
        getClientId: () => 'test-id',
        getClientAddress: () => '127.0.0.1',
      }))

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockReq = { headers: {}, socket: { remoteAddress: '127.0.0.1' } }
      await onConnection(client1, mockReq)
      await onConnection(client2, mockReq)

      const event = { id: 'test', pubkey: 'test', kind: 1, content: '', created_at: 0, sig: 'test', tags: [] }
      adapter.emit(WebSocketServerAdapterEvent.Broadcast, event)

      expect(emit1).to.have.been.calledOnceWith(
        WebSocketAdapterEvent.Event,
        event,
        Sinon.match.instanceOf(EventTagIndex),
      )
      expect(emit2).to.have.been.calledOnce
      expect(emit2.firstCall.args[2]).to.equal(emit1.firstCall.args[2])
    })

    it('skips clients that are not in OPEN state', () => {
      const CLOSING = 2

      const mockClient = { readyState: CLOSING }
      webSocketServer.clients = new Set([mockClient] as any)

      const event = { id: 'test', pubkey: 'test', kind: 1, content: '', created_at: 0, sig: 'test', tags: [] }

      // Should not throw when skipping non-OPEN clients
      expect(() => adapter.emit(WebSocketServerAdapterEvent.Broadcast, event)).not.to.throw()
    })
  })

  describe('onPeeringRevoke', () => {
    const peer = 'a'.repeat(64)
    const adapters = () => (adapter as any).webSocketsAdapters as WeakMap<object, any>

    it('closes only the sockets authenticated as the revoked peer', () => {
      const matching = createMockClient()
      const other = createMockClient()
      const anonymous = createMockClient()
      webSocketServer.clients = new Set([matching, other, anonymous] as any)
      adapters().set(matching, { getPeerPubkey: () => peer })
      adapters().set(other, { getPeerPubkey: () => 'b'.repeat(64) })
      adapters().set(anonymous, { getPeerPubkey: () => undefined })

      adapter.emit(WebSocketServerAdapterEvent.PeeringRevoke, { pubkey: peer })

      expect(matching.close).to.have.been.calledOnceWithExactly(4001, 'payment-required: peering access expired')
      expect(other.close).not.to.have.been.called
      expect(anonymous.close).not.to.have.been.called
    })

    it('ignores a payload without a usable pubkey', () => {
      const client = createMockClient()
      webSocketServer.clients = new Set([client] as any)
      adapters().set(client, { getPeerPubkey: () => peer })

      adapter.emit(WebSocketServerAdapterEvent.PeeringRevoke, {})
      adapter.emit(WebSocketServerAdapterEvent.PeeringRevoke, { pubkey: 42 })
      adapter.emit(WebSocketServerAdapterEvent.PeeringRevoke, undefined as any)

      expect(client.close).not.to.have.been.called
    })

    it('skips clients that were never adapted', () => {
      const client = createMockClient()
      webSocketServer.clients = new Set([client] as any)

      expect(() => adapter.emit(WebSocketServerAdapterEvent.PeeringRevoke, { pubkey: peer })).not.to.throw
      expect(client.close).not.to.have.been.called
    })
  })

  describe('onHeartbeat', () => {
    it('emits heartbeat to connected adapters on the heartbeat interval', async () => {
      const emitStub = sandbox.stub()

      const mockClient = createMockClient()
      webSocketServer.clients = new Set([mockClient] as any)

      const mockWsAdapter = {
        emit: emitStub,
        getClientId: () => 'test-id',
        getClientAddress: () => '127.0.0.1',
      }
      createWebSocketAdapter.returns(mockWsAdapter)

      // Populate the WeakMap via onConnection
      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockReq = {
        headers: {},
        socket: { remoteAddress: '127.0.0.1' },
      }
      await onConnection(mockClient, mockReq)

      // Advance past the heartbeat interval (WSS_CLIENT_HEALTH_PROBE_INTERVAL = 120000ms)
      sandbox.clock.tick(120000)

      expect(emitStub).to.have.been.calledWith(WebSocketAdapterEvent.Heartbeat)
    })
  })

  describe('onConnection', () => {
    it('creates a WebSocketAdapter for new connection', async () => {
      const mockWsAdapter = { getClientId: () => 'test-id', getClientAddress: () => '127.0.0.1' }
      createWebSocketAdapter.returns(mockWsAdapter)

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]

      const mockClient = createMockClient()
      const mockReq = {
        headers: {},
        socket: { remoteAddress: '127.0.0.1' },
      }

      await onConnection(mockClient, mockReq)

      expect(createWebSocketAdapter).to.have.been.calledOnce
      expect(mockClient.pause).to.have.been.calledOnce
      expect(mockClient.resume).to.have.been.calledOnce
    })

    it('buffers and replays messages that arrive during the admission check', async () => {
      let releaseRateLimit: ((limited: boolean) => void) | undefined
      isRateLimitedStub.returns(
        new Promise<boolean>((resolve) => {
          releaseRateLimit = resolve
        }),
      )

      const received: Buffer[] = []
      createWebSocketAdapter.callsFake(([client]: [any]) => {
        client.on('message', (data: Buffer) => received.push(data))
        return { getClientId: () => 'test-id', getClientAddress: () => '127.0.0.1' }
      })

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockClient = createMockClient()
      const mockReq = { headers: {}, socket: { remoteAddress: '127.0.0.1' } }

      const connection = onConnection(mockClient, mockReq)
      const first = Buffer.from('["REQ","r1",{"kinds":[1]}]')
      const second = Buffer.from('["EVENT",{}]')
      mockClient.emit('message', first, false)
      mockClient.emit('message', second, false)
      releaseRateLimit?.(false)
      await connection

      expect(received).to.deep.equal([first, second])
      expect(mockClient.resume).to.have.been.calledOnce
      expect(createWebSocketAdapter).to.have.been.calledOnce
    })

    it('terminates rate-limited connections without replaying buffered messages', async () => {
      let releaseRateLimit: ((limited: boolean) => void) | undefined
      isRateLimitedStub.returns(
        new Promise<boolean>((resolve) => {
          releaseRateLimit = resolve
        }),
      )

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockClient = createMockClient()
      const mockReq = { headers: {}, socket: { remoteAddress: '127.0.0.1' } }

      const connection = onConnection(mockClient, mockReq)
      mockClient.emit('message', Buffer.from('["REQ","r1",{}]'), false)
      releaseRateLimit?.(true)
      await connection

      expect(mockClient.terminate).to.have.been.calledOnce
      expect(createWebSocketAdapter).not.to.have.been.called
      expect(mockClient.resume).not.to.have.been.called
    })

    it('closes connections that overflow the early-message buffer', async () => {
      let releaseRateLimit: ((limited: boolean) => void) | undefined
      isRateLimitedStub.returns(
        new Promise<boolean>((resolve) => {
          releaseRateLimit = resolve
        }),
      )

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockClient = createMockClient()
      const mockReq = { headers: {}, socket: { remoteAddress: '127.0.0.1' } }

      const connection = onConnection(mockClient, mockReq)
      for (let index = 0; index < 65; index++) {
        mockClient.emit('message', Buffer.from('[]'), false)
      }
      releaseRateLimit?.(false)
      await connection

      expect(mockClient.close).to.have.been.calledWith(1009, 'message backlog before admission')
      expect(mockClient.resume).to.have.been.calledOnce
      expect(createWebSocketAdapter).not.to.have.been.called
    })

    it('resumes the socket when admission finishes after the client started closing', async () => {
      let releaseRateLimit: ((limited: boolean) => void) | undefined
      isRateLimitedStub.returns(
        new Promise<boolean>((resolve) => {
          releaseRateLimit = resolve
        }),
      )

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]
      const mockClient = createMockClient({ readyState: 2 })
      const mockReq = { headers: {}, socket: { remoteAddress: '127.0.0.1' } }

      const connection = onConnection(mockClient, mockReq)
      releaseRateLimit?.(false)
      await connection

      expect(mockClient.resume).to.have.been.calledOnce
      expect(createWebSocketAdapter).not.to.have.been.called
    })

    it('terminates a connection from a blocked address before any rate limit is spent', async () => {
      adapter = new WebSocketServerAdapter(
        webServer,
        webSocketServer,
        createWebSocketAdapter,
        () =>
          ({
            network: { remoteIpHeader: '' },
            limits: { connection: { rateLimits: [], ipBlacklist: ['203.0.113.7'] } },
          }) as any,
      )

      // The adapter built above registered last.
      const connectionCall = webSocketServer.on
        .getCalls()
        .filter((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
        .pop()
      const onConnection = connectionCall.args[1]

      const mockClient = createMockClient()
      await onConnection(mockClient, { headers: {}, socket: { remoteAddress: '203.0.113.7' } })

      expect(mockClient.terminate).to.have.been.calledOnce
      expect(isRateLimitedStub).not.to.have.been.called
      expect(createWebSocketAdapter).not.to.have.been.called
    })

    it('terminates rate-limited connections', async () => {
      isRateLimitedStub.resolves(true)

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]

      const mockClient = createMockClient()
      const mockReq = {
        headers: {},
        socket: { remoteAddress: '127.0.0.1' },
      }

      await onConnection(mockClient, mockReq)

      expect(mockClient.terminate).to.have.been.calledOnce
      expect(createWebSocketAdapter).not.to.have.been.called
      expect(mockClient.resume).not.to.have.been.called
    })

    it('rejects new connections while draining', async () => {
      const closeStub = sandbox.stub()
      shutdownState.beginDraining()

      const connectionCall = webSocketServer.on
        .getCalls()
        .find((call: any) => call.args[0] === WebSocketServerAdapterEvent.Connection)
      const onConnection = connectionCall.args[1]

      await onConnection({ close: closeStub }, { headers: {}, socket: { remoteAddress: '127.0.0.1' } })

      expect(closeStub).to.have.been.calledOnceWithExactly(1001, 'relay shutting down')
      expect(createWebSocketAdapter).not.to.have.been.called
    })
  })
})
