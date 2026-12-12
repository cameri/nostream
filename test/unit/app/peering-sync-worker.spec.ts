import { expect } from 'chai'
import EventEmitter from 'events'
import Sinon from 'sinon'
import { Event } from '../../../src/@types/event'
import { PeeringPeerSyncState } from '../../../src/@types/peering'
import { IEventRepository, ReconciliationItem } from '../../../src/@types/repositories'
import { Settings } from '../../../src/@types/settings'
import {
  PEERING_INVOICE_MAX_PENDING_EVENT_BYTES,
  PEERING_INVOICE_MAX_PENDING_EVENTS,
  PeeringSyncWorker,
} from '../../../src/app/peering-sync-worker'
import * as eventUtils from '../../../src/utils/event'
import { getPublicKey, identifyEvent, isEventMatchingFilter, signEvent } from '../../../src/utils/event'
import { PeeringFetchOverflowError } from '../../../src/utils/peering-connection'
import { PeeringSyncStateStore } from '../../../src/utils/peering-sync-state'

const privateKey = 'a'.repeat(64)
const pubkey = getPublicKey(privateKey)
const peerPubkey = getPublicKey('b'.repeat(64))

const makeEvent = async (content: string, createdAt: number): Promise<Event> => {
  const unsigned = await identifyEvent({
    pubkey,
    created_at: createdAt,
    kind: 1,
    tags: [],
    content,
  })

  return signEvent(privateKey)(unsigned)
}


const makePaidInvoiceEvent = async (): Promise<Event> =>
  signEvent('b'.repeat(64))(
    await identifyEvent({
      pubkey: peerPubkey,
      created_at: Math.floor(Date.now() / 1000),
      kind: 402,
      tags: [
        ['p', pubkey],
        ['t', 'peering'],
        [
          'bolt11',
          'lnbc2500u1pvjluezsp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygspp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpu9qrsgquk0rl77nj30yxdy8j9vdx85fkpmdla2087ne0xh8nhedh8w27kyke0lp53ut353s06fv3qfegext0eh0ymjpf39tuven09sam30g4vgpfna3rh',
        ],
      ],
      content: '',
    }),
  )

const waitFor = async (predicate: () => boolean, timeoutMs = 5_000): Promise<void> => {
  const startedAt = Date.now()
  while (!predicate()) {
    if (Date.now() - startedAt > timeoutMs) {
      throw new Error('timed out waiting for condition')
    }
    await new Promise((resolve) => setTimeout(resolve, 10))
  }
}

class FakeConnection {
  public liveOnEvent?: (event: Event) => void
  public invoiceOnEvent?: (event: Event) => void
  public closeCalls = 0
  private readonly closed: Promise<void>
  private resolveClosed: (() => void) | undefined

  public constructor(private readonly remoteEvents: Event[]) {
    this.closed = new Promise<void>((resolve) => {
      this.resolveClosed = resolve
    })
  }

  public async reconcile(
    filter: Parameters<typeof isEventMatchingFilter>[0],
    items: ReconciliationItem[],
  ): Promise<{ output: null; haveIds: string[]; needIds: string[] }> {
    const localIds = new Set(items.map((item) => Buffer.from(item.event_id).toString('hex')))
    const remoteIds = this.remoteEvents.filter((event) => isEventMatchingFilter(filter)(event)).map((event) => event.id)

    return {
      output: null,
      haveIds: [],
      needIds: remoteIds.filter((id) => !localIds.has(id)),
    }
  }

  public async fetchEvents(ids: string[]): Promise<Event[]> {
    const wanted = new Set(ids)

    return this.remoteEvents.filter((event) => wanted.has(event.id))
  }

  public async subscribe(filters: unknown[], onEvent: (event: Event) => void): Promise<void> {
    const isInvoice = (filters as any[]).some(
      (filter) => Array.isArray(filter?.kinds) && filter.kinds.length === 1 && filter.kinds[0] === 402,
    )
    if (isInvoice) {
      this.invoiceOnEvent = onEvent
    } else {
      this.liveOnEvent = onEvent
    }
  }

  public waitForClose(): Promise<void> {
    return this.closed
  }

  public close(): void {
    this.closeCalls += 1
    this.resolveClosed?.()
  }
}

class FakeStateStore extends PeeringSyncStateStore {
  public readonly published: PeeringPeerSyncState[] = []

  public constructor() {
    super({} as any)
  }

  public override async publish(state: PeeringPeerSyncState): Promise<void> {
    this.published.push({ ...state })
  }
}

describe('PeeringSyncWorker', () => {
  const now = Math.floor(Date.now() / 1000)
  let fakeProcess: EventEmitter & { exit: (...args: unknown[]) => void }
  let connection: FakeConnection
  let stateStore: FakeStateStore
  let localEvents: Event[]
  let bannedIds: Set<string>
  let eventRepository: IEventRepository
  let worker: PeeringSyncWorker
  let settingsState: Settings
  const sandbox = Sinon.createSandbox()

  beforeEach(async () => {
    fakeProcess = Object.assign(new EventEmitter(), {
      exit: () => {},
    })
    localEvents = []
    bannedIds = new Set()
    stateStore = new FakeStateStore()
    settingsState = {
      info: { relay_url: 'wss://relay.example.com' },
      peering: {
        enabled: true,
        peers: [{ pubkey: peerPubkey, relayUrl: 'wss://peer.example.com', enabled: true }],
      },
    } as Settings

    eventRepository = {
      isEventBanned: async (id: string) => bannedIds.has(id),
      findReconciliationItems: async (filter: Parameters<typeof isEventMatchingFilter>[0]) =>
        localEvents
          .filter((event) => isEventMatchingFilter(filter)(event))
          .map((event) => ({ event_created_at: event.created_at, event_id: Buffer.from(event.id, 'hex') })),
      create: async (event: Event) => {
        if (localEvents.some((local) => local.id === event.id)) {
          return 0
        }
        localEvents.push(event)
        return 1
      },
      createMany: async (events: Event[]) => {
        let inserted = 0
        for (const event of events) {
          if (!localEvents.some((local) => local.id === event.id)) {
            localEvents.push(event)
            inserted += 1
          }
        }
        return inserted
      },
      upsert: async (event: Event) => {
        const index = localEvents.findIndex((local) => local.id === event.id)
        if (index >= 0) {
          if (localEvents[index].created_at < event.created_at) {
            localEvents[index] = event
            return 1
          }
          return 0
        }
        localEvents.push(event)
        return 1
      },
      upsertMany: async (events: Event[]) => {
        let inserted = 0
        for (const event of events) {
          if (!localEvents.some((local) => local.id === event.id)) {
            localEvents.push(event)
            inserted += 1
          }
        }
        return inserted
      },
      deleteByPubkeyAndIds: async (pubkey: string, ids: string[]) => {
        const before = localEvents.length
        const remaining = localEvents.filter((event) => !(event.pubkey === pubkey && ids.includes(event.id)))
        localEvents.splice(0, localEvents.length, ...remaining)
        return before - localEvents.length
      },
      deleteByPubkeyExceptKinds: async (pubkey: string, excludedKinds: number[]) => {
        const before = localEvents.length
        const remaining = localEvents.filter((event) => event.pubkey !== pubkey || excludedKinds.includes(event.kind))
        localEvents.splice(0, localEvents.length, ...remaining)
        return before - localEvents.length
      },
    } as unknown as IEventRepository
  })

  afterEach(() => {
    worker?.close()
    sandbox.restore()
  })

  interface StartWorkerOptions {
    scopes?: { kinds: number[]; windowSeconds?: number }[]
    terms?: { amount: number; unit: string; period: number }[]
    buyerService?: {
      handleInvoice?: (...args: any[]) => Promise<unknown>
      recover?: (now?: Date) => Promise<number>
    }
    reconcileIntervalMs?: number
    peerRefreshMs?: number
    stateHeartbeatMs?: number
    configureConnection?: (connection: FakeConnection) => void
    userRepository?: {
      findByPubkey: (pubkey: string) => Promise<any>
      isVanished: (pubkey: string) => Promise<boolean>
      setVanished: (pubkey: string) => Promise<number>
    }
    nip05VerificationRepository?: {
      findByPubkey: (pubkey: string) => Promise<any>
      upsert: (verification: any) => Promise<number>
      deleteByPubkey: (pubkey: string) => Promise<number>
    }
  }

  const startWorker = (remoteEvents: Event[], options: StartWorkerOptions = {}): void => {
    connection = new FakeConnection(remoteEvents)
    options.configureConnection?.(connection)

    worker = new PeeringSyncWorker(fakeProcess as unknown as NodeJS.Process, () => settingsState, eventRepository, {
      authenticate: async () => ({ socket: { close: () => {} }, challenge: 'c', authEvent: {} }) as any,
      fetchAdvertisement: async () => ({
        enabled: true,
        supportedNips: [1, 77],
        self: peerPubkey,
        terms: options.terms ?? [],
        scopes: options.scopes ?? [{ kinds: [1] }],
      }),
      createConnection: () => connection as any,
      stateStore,
      privateKey: () => privateKey,
      reconcileIntervalMs: options.reconcileIntervalMs ?? 60_000,
      peerRefreshMs: options.peerRefreshMs,
      stateHeartbeatMs: options.stateHeartbeatMs,
      reconnectDelayMs: 10,
      userRepository: options.userRepository,
      nip05VerificationRepository: options.nip05VerificationRepository as any,
      buyerService: options.buyerService as any,
    })

    worker.run()
  }

  /**
   * Simulate the seller re-publishing its open invoice during the subscribe
   * handshake, which is when the initial payment barrier is captured.
   */
  const injectInvoiceOnSubscribe = (target: FakeConnection, event: Event): void => {
    const subscribe = target.subscribe.bind(target)
    let injected = false
    target.subscribe = async (filters, onEvent) => {
      await subscribe(filters, onEvent)
      if (injected) {
        return
      }

      const isInvoice = (filters as any[]).some(
        (filter) => Array.isArray(filter?.kinds) && filter.kinds.length === 1 && filter.kinds[0] === 402,
      )
      if (isInvoice) {
        injected = true
        target.invoiceOnEvent?.(event)
      }
    }
  }

  const invoiceWaiters = (): any[] =>
    [...((worker as any).sessions as Map<string, any>).values()].flatMap(
      (session) => session.invoiceWaiters as any[],
    )

  it('converges an empty store from negentropy and then applies live events', async () => {
    const current = Math.floor(Date.now() / 1000)
    const historical = await makeEvent('historical', current - 30)
    startWorker([historical])

    await waitFor(() => localEvents.length === 1)
    expect(localEvents[0].id).to.equal(historical.id)
    expect(connection.liveOnEvent).to.be.a('function')

    await waitFor(() => stateStore.published.some((state) => state.status === 'live'))
    const liveState = stateStore.published.filter((state) => state.status === 'live').at(-1)
    expect(liveState?.lastReconciledAt).to.be.a('string')
    expect(liveState?.missingEvents).to.equal(1)
    expect(liveState?.receivedEvents).to.equal(1)

    const live = await makeEvent('live', current)
    connection.liveOnEvent?.(live)

    await waitFor(() => localEvents.length === 2)
    expect(localEvents.map((event) => event.id)).to.include(live.id)

    const older = await makeEvent('older overlap replay', current - 20)
    connection.liveOnEvent?.(older)

    await waitFor(() => localEvents.length === 3)
    await waitFor(() => stateStore.published.at(-1)?.latestEventCreatedAt === live.created_at)
    const lag = stateStore.published.at(-1)?.lagSeconds ?? Infinity
    expect(lag).to.be.at.least(0)
    expect(lag).to.be.at.most(5)
  })

  it('delivers live events while history reconciliation is still running', async () => {
    let releaseReconcile: (() => void) | undefined
    const reconcileGate = new Promise<void>((resolve) => {
      releaseReconcile = resolve
    })

    startWorker([], {
      configureConnection: (fake) => {
        const reconcile = fake.reconcile.bind(fake)
        fake.reconcile = async (filter, items) => {
          await reconcileGate
          return reconcile(filter as any, items)
        }
      },
    })

    await waitFor(() => connection.liveOnEvent !== undefined)

    const live = await makeEvent('during history sync', Math.floor(Date.now() / 1000))
    connection.liveOnEvent?.(live)

    await waitFor(() => localEvents.length === 1)
    expect(localEvents[0].id).to.equal(live.id)
    releaseReconcile?.()
  })

  it('republishes sync state while a long reconciliation is running', async () => {
    let releaseReconcile: (() => void) | undefined
    const reconcileGate = new Promise<void>((resolve) => {
      releaseReconcile = resolve
    })

    startWorker([], {
      stateHeartbeatMs: 20,
      configureConnection: (fake) => {
        const reconcile = fake.reconcile.bind(fake)
        fake.reconcile = async (filter, items) => {
          await reconcileGate
          return reconcile(filter as any, items)
        }
      },
    })

    await waitFor(() => stateStore.published.filter((state) => state.status === 'reconciling').length >= 2)
    releaseReconcile?.()
  })

  it('advances lag on state heartbeats between reconciliations', async () => {
    const head = await makeEvent('head', Math.floor(Date.now() / 1000))
    startWorker([head], { stateHeartbeatMs: 20 })

    await waitFor(() => localEvents.length === 1)
    await waitFor(() => stateStore.published.some((state) => (state.lagSeconds ?? 0) >= 1), 4_000)
  })

  it('retries an overflowing fetch batch in smaller pieces', async () => {
    const first = await makeEvent('first', now - 30)
    const second = await makeEvent('second', now - 20)
    const fetchSizes: number[] = []

    startWorker([first, second], {
      configureConnection: (fake) => {
        const fetchEvents = fake.fetchEvents.bind(fake)
        fake.fetchEvents = async (ids) => {
          fetchSizes.push(ids.length)
          if (ids.length > 1) {
            throw new PeeringFetchOverflowError()
          }
          return fetchEvents(ids)
        }
      },
    })

    await waitFor(() => localEvents.length === 2)
    expect(fetchSizes).to.deep.equal([2, 1, 1])
  })

  it('re-checks live events against scope bounds, not the subscription overlap', async () => {
    startWorker([])

    await waitFor(() => connection.liveOnEvent !== undefined)

    const late = await makeEvent('late publish', Math.floor(Date.now() / 1000) - 120)
    connection.liveOnEvent?.(late)

    await waitFor(() => localEvents.length === 1)
    expect(localEvents[0].id).to.equal(late.id)
  })

  it('splits a scope the peer rejects as too large', async () => {
    const historical = await makeEvent('historical', now - 30)
    let calls = 0

    startWorker([historical], {
      configureConnection: (fake) => {
        const reconcile = fake.reconcile.bind(fake)
        fake.reconcile = async (filter, items) => {
          calls += 1
          if (calls === 1) {
            throw new Error('blocked: this query is too big')
          }
          return reconcile(filter as any, items)
        }
      },
    })

    await waitFor(() => localEvents.length === 1)
    expect(localEvents[0].id).to.equal(historical.id)
    expect(calls).to.be.greaterThan(2)
    await waitFor(() => stateStore.published.some((state) => state.status === 'live'))
    expect(stateStore.published.filter((state) => state.status === 'live').at(-1)?.missingEvents).to.equal(1)
  })

  it('does not count a batch whose write stored nothing', async () => {
    const historical = await makeEvent('historical', now - 30)
    eventRepository.createMany = async () => 0
    eventRepository.upsertMany = async () => 0
    eventRepository.create = async () => 0
    eventRepository.upsert = async () => 0

    startWorker([historical])

    await waitFor(() => stateStore.published.some((state) => state.status === 'live'))
    const liveState = stateStore.published.filter((state) => state.status === 'live').at(-1)
    expect(localEvents).to.have.length(0)
    expect(liveState?.receivedEvents).to.equal(0)
  })

  it('applies the rolling window to live events using the current time', async () => {
    startWorker([], { scopes: [{ kinds: [1], windowSeconds: 60 }] })

    await waitFor(() => connection.liveOnEvent !== undefined)

    const current = Math.floor(Date.now() / 1000)
    const stale = await makeEvent('outside window', current - 120)
    connection.liveOnEvent?.(stale)
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(localEvents).to.have.length(0)

    const fresh = await makeEvent('inside window', current)
    connection.liveOnEvent?.(fresh)
    await waitFor(() => localEvents.length === 1)
    expect(localEvents[0].id).to.equal(fresh.id)
  })

  it('refuses a live peering event that the local admission policy rejects', async () => {
    settingsState = {
      ...settingsState,
      limits: { event: { content: { maxLength: 10 } } },
    } as Settings

    startWorker([])
    await waitFor(() => connection.liveOnEvent !== undefined)

    const rejected = await makeEvent('this content is far too long', Math.floor(Date.now() / 1000))
    const accepted = await makeEvent('short', Math.floor(Date.now() / 1000))

    connection.liveOnEvent?.(rejected)
    connection.liveOnEvent?.(accepted)

    await waitFor(() => localEvents.some((event) => event.id === accepted.id))
    expect(localEvents.some((event) => event.id === rejected.id)).to.equal(false)
  })

  it('refuses a live peering event the relay manager banned, and does not rebroadcast it', async () => {
    startWorker([])
    await waitFor(() => connection.liveOnEvent !== undefined)

    const banned = await makeEvent('banned', Math.floor(Date.now() / 1000))
    const accepted = await makeEvent('fine', Math.floor(Date.now() / 1000))
    bannedIds.add(banned.id)

    connection.liveOnEvent?.(banned)
    connection.liveOnEvent?.(accepted)

    await waitFor(() => localEvents.some((event) => event.id === accepted.id))
    expect(localEvents.some((event) => event.id === banned.id)).to.equal(false)
  })

  it('stores a live peering event that is within the admission limits', async () => {
    settingsState = {
      ...settingsState,
      limits: { event: { content: { maxLength: 64 } } },
    } as Settings

    startWorker([])
    await waitFor(() => connection.liveOnEvent !== undefined)

    const event = await makeEvent('within limits', Math.floor(Date.now() / 1000))
    connection.liveOnEvent?.(event)

    await waitFor(() => localEvents.some((local) => local.id === event.id))
    expect(localEvents).to.have.length(1)
  })

  it('forwards NIP-05 verification to the sessions that admit live events', async () => {
    settingsState = {
      ...settingsState,
      nip05: { mode: 'enabled', verifyExpiration: 86_400_000, domainWhitelist: [], domainBlacklist: [] },
    } as Settings

    startWorker([], {
      nip05VerificationRepository: {
        findByPubkey: async () => ({
          pubkey,
          nip05: 'author@example.com',
          domain: 'example.com',
          isVerified: true,
          lastVerifiedAt: new Date(),
        }),
        upsert: async () => 1,
        deleteByPubkey: async () => 0,
      },
    })

    await waitFor(() => connection.liveOnEvent !== undefined)

    const event = await makeEvent('allowed by NIP-05', Math.floor(Date.now() / 1000))
    connection.liveOnEvent?.(event)

    await waitFor(() => localEvents.some((local) => local.id === event.id))
  })

  it('re-verifies NIP-05 metadata for a live peer profile', async () => {
    settingsState = {
      ...settingsState,
      nip05: { mode: 'enabled', verifyExpiration: 86_400_000, domainWhitelist: [], domainBlacklist: [] },
    } as Settings

    const removed: string[] = []
    startWorker([], {
      scopes: [{ kinds: [0, 1] }],
      nip05VerificationRepository: {
        findByPubkey: async () => ({
          pubkey,
          nip05: 'author@example.com',
          domain: 'example.com',
          isVerified: true,
          lastVerifiedAt: new Date(),
        }),
        upsert: async () => 1,
        deleteByPubkey: async (pubkey) => {
          removed.push(pubkey)
          return 1
        },
      },
    })

    await waitFor(() => connection.liveOnEvent !== undefined)

    const profile = await signEvent(privateKey)(
      await identifyEvent({
        pubkey,
        created_at: Math.floor(Date.now() / 1000),
        kind: 0,
        tags: [],
        content: '{}',
      }),
    )
    connection.liveOnEvent?.(profile)

    await waitFor(() => removed.includes(pubkey))
  })

  it('does not change NIP-05 metadata when a peer profile write is superseded', async () => {
    settingsState = {
      ...settingsState,
      nip05: { mode: 'enabled', verifyExpiration: 86_400_000, domainWhitelist: [], domainBlacklist: [] },
    } as Settings

    const removed: string[] = []
    const newerProfileId = 'c'.repeat(64)
    eventRepository.findStoredReplaceable = (async () => [
      { event_created_at: now + 10, event_id: Buffer.from(newerProfileId, 'hex') },
    ]) as any
    eventRepository.upsertMany = async () => 0

    startWorker([], {
      scopes: [{ kinds: [0, 1] }],
      nip05VerificationRepository: {
        findByPubkey: async () => ({
          pubkey,
          nip05: 'author@example.com',
          domain: 'example.com',
          isVerified: true,
          lastVerifiedAt: new Date(),
        }),
        upsert: async () => 1,
        deleteByPubkey: async (pubkey) => {
          removed.push(pubkey)
          return 1
        },
      },
    })

    await waitFor(() => connection.liveOnEvent !== undefined)

    const profile = await signEvent(privateKey)(
      await identifyEvent({
        pubkey,
        created_at: Math.floor(Date.now() / 1000),
        kind: 0,
        tags: [],
        content: '{}',
      }),
    )
    const marker = await makeEvent('after the superseded profile', Math.floor(Date.now() / 1000))

    connection.liveOnEvent?.(profile)
    connection.liveOnEvent?.(marker)

    // The marker proves the queue reached both events; the rejected profile
    // must not have deleted the verification that belongs to the stored one.
    await waitFor(() => localEvents.some((local) => local.id === marker.id))
    expect(removed).to.deep.equal([])
  })

  it('refuses a live reaction that the local event schema rejects', async () => {
    startWorker([], { scopes: [{ kinds: [7] }] })
    await waitFor(() => connection.liveOnEvent !== undefined)

    const current = Math.floor(Date.now() / 1000)
    const invalid = await signEvent(privateKey)(
      await identifyEvent({ pubkey, created_at: current, kind: 7, tags: [], content: '+' }),
    )
    const valid = await signEvent(privateKey)(
      await identifyEvent({
        pubkey,
        created_at: current,
        kind: 7,
        tags: [['e', 'a'.repeat(64)]],
        content: '+',
      }),
    )

    connection.liveOnEvent?.(invalid)
    connection.liveOnEvent?.(valid)

    await waitFor(() => localEvents.some((event) => event.id === valid.id))
    expect(localEvents.some((event) => event.id === invalid.id)).to.equal(false)
  })

  it('enforces the peering-request PoW floor when the configured waiver is off', async () => {
    settingsState = {
      ...settingsState,
      peering: {
        ...settingsState.peering,
        waiveRequestPowForConfiguredPeers: false,
        minRequestPowDifficulty: 32,
      },
    } as Settings

    const broadcast = sandbox.stub(eventUtils, 'broadcastEvent').resolves({} as any)
    startWorker([], { scopes: [{ kinds: [1, 28937] }] })
    await waitFor(() => connection.liveOnEvent !== undefined)

    const current = Math.floor(Date.now() / 1000)
    const request = await signEvent(privateKey)(
      await identifyEvent({ pubkey, created_at: current, kind: 28937, tags: [], content: '{}' }),
    )
    const marker = await makeEvent('after the low-pow request', current)

    connection.liveOnEvent?.(request)
    connection.liveOnEvent?.(marker)

    // A peering request is ephemeral, so storage cannot show the gate. The
    // broadcast boundary can: an admitted request would be fanned out.
    await waitFor(() => broadcast.getCalls().some((call) => call.args[0].id === marker.id))
    expect(broadcast.getCalls().some((call) => call.args[0].id === request.id)).to.equal(false)
  })

  it('broadcasts a peering request when the configured PoW waiver applies', async () => {
    settingsState = {
      ...settingsState,
      peering: {
        ...settingsState.peering,
        waiveRequestPowForConfiguredPeers: true,
        minRequestPowDifficulty: 32,
      },
    } as Settings

    const broadcast = sandbox.stub(eventUtils, 'broadcastEvent').resolves({} as any)
    startWorker([], { scopes: [{ kinds: [28937] }] })
    await waitFor(() => connection.liveOnEvent !== undefined)

    const request = await signEvent(privateKey)(
      await identifyEvent({
        pubkey,
        created_at: Math.floor(Date.now() / 1000),
        kind: 28937,
        tags: [],
        content: '{}',
      }),
    )

    connection.liveOnEvent?.(request)

    await waitFor(() => broadcast.getCalls().some((call) => call.args[0].id === request.id))
  })

  it('stops a session when its peer is disabled in reloaded settings', async () => {
    startWorker([], { peerRefreshMs: 20 })
    await waitFor(() => connection.liveOnEvent !== undefined)

    settingsState = {
      ...settingsState,
      peering: {
        enabled: true,
        peers: [],
      },
    } as Settings

    await waitFor(() => connection.closeCalls > 0)
  })

  it('skips events from vanished authors', async () => {
    const event = await makeEvent('from vanished author', now)
    startWorker([event], {
      userRepository: {
        findByPubkey: async () => undefined,
        isVanished: async () => true,
        setVanished: async () => 1,
      },
    })

    await waitFor(() => stateStore.published.some((state) => state.status === 'live'))
    expect(localEvents).to.have.length(0)
    expect(stateStore.published.filter((state) => state.status === 'live').at(-1)?.receivedEvents).to.equal(0)
  })

  it('records a periodic reconciliation failure in peer state', async () => {
    let calls = 0

    startWorker([], {
      reconcileIntervalMs: 500,
      configureConnection: (fake) => {
        const reconcile = fake.reconcile.bind(fake)
        fake.reconcile = async (filter, items) => {
          calls += 1
          if (calls > 1) {
            throw new Error('negentropy timeout')
          }
          return reconcile(filter as any, items)
        }
      },
    })

    await waitFor(() => stateStore.published.some((state) => state.status === 'live'))
    await waitFor(() =>
      stateStore.published.some((state) => state.status === 'error' && state.lastError === 'negentropy timeout'),
    )
  })

  it('records an error when the peer has no peering advertisement', async () => {
    connection = new FakeConnection([])
    const settings = {
      info: { relay_url: 'wss://relay.example.com' },
      peering: {
        enabled: true,
        peers: [{ pubkey: peerPubkey, relayUrl: 'wss://peer.example.com', enabled: true }],
      },
    } as Settings

    worker = new PeeringSyncWorker(fakeProcess as unknown as NodeJS.Process, () => settings, eventRepository, {
      authenticate: async () => ({ socket: { close: () => {} }, challenge: 'c', authEvent: {} }) as any,
      fetchAdvertisement: async () => ({
        enabled: false,
        supportedNips: [1],
        scopes: [],
        terms: [],
      }),
      createConnection: () => connection as any,
      stateStore,
      privateKey: () => privateKey,
      reconnectDelayMs: 1_000,
    })

    worker.run()

    await waitFor(() => stateStore.published.some((state) => state.status === 'error'))
    expect(stateStore.published.some((state) => state.lastError === 'peer does not advertise peering')).to.equal(true)
  })


  it('recovers interrupted payments on start', async () => {
    let recovered = 0
    startWorker([], {
      buyerService: {
        recover: async () => {
          recovered++
          return 0
        },
      },
    })

    await waitFor(() => recovered > 0)
    expect(recovered).to.be.greaterThan(0)
  })

  it('hands a paid peer invoice to the buyer service', async () => {
    const calls: any[][] = []
    const terms = [{ amount: 250_000_000, unit: 'msats', period: 2592000 }]
    const buyerService = {
      handleInvoice: async (...args: any[]) => {
        calls.push(args)
      },
    }
    const invoiceEvent = await signEvent('b'.repeat(64))(
      await identifyEvent({
        pubkey: peerPubkey,
        created_at: Math.floor(Date.now() / 1000),
        kind: 402,
        tags: [
          ['p', getPublicKey(privateKey)],
          ['t', 'peering'],
          [
            'bolt11',
            'lnbc2500u1pvjluezsp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygspp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpu9qrsgquk0rl77nj30yxdy8j9vdx85fkpmdla2087ne0xh8nhedh8w27kyke0lp53ut353s06fv3qfegext0eh0ymjpf39tuven09sam30g4vgpfna3rh',
          ],
        ],
        content: '',
      }),
    )

    startWorker([], { terms, buyerService })
    await waitFor(() => typeof connection.invoiceOnEvent === 'function')
    connection.invoiceOnEvent?.(invoiceEvent)
    await waitFor(() => calls.length > 0)

    expect(calls[0][0].pubkey).to.equal(peerPubkey)
    expect(calls[0][1].terms).to.deep.equal(terms)
    expect(calls[0][2].id).to.equal(invoiceEvent.id)
  })

  it('starts the live feed without waiting for invoices admitted after the handshake', async () => {
    const terms = [{ amount: 250_000_000, unit: 'msats', period: 2592000 }]
    const invoiceEvent = await makePaidInvoiceEvent()
    let calls = 0
    let releaseFirst: (() => void) | undefined
    const firstGate = new Promise<void>((resolve) => {
      releaseFirst = resolve
    })
    const buyerService = {
      handleInvoice: async () => {
        calls += 1
        if (calls === 1) {
          return firstGate
        }

        return new Promise<void>(() => undefined)
      },
    }

    startWorker([], {
      terms,
      buyerService,
      configureConnection: (target) => injectInvoiceOnSubscribe(target, invoiceEvent),
    })

    // The handshake invoice belongs to the barrier, so the live feed waits.
    await waitFor(() => calls === 1)
    expect(connection.liveOnEvent).to.equal(undefined)

    // This one arrives after the barrier and must not extend it.
    connection.invoiceOnEvent?.(invoiceEvent)
    releaseFirst?.()

    // The first invoice settling releases the barrier even though the second is
    // still blocked in the wallet.
    await waitFor(() => typeof connection.liveOnEvent === 'function')
    expect(calls).to.equal(2)
  })

  it('drops the handshake invoice barrier waiter when the connection closes', async () => {
    const terms = [{ amount: 250_000_000, unit: 'msats', period: 2592000 }]
    const invoiceEvent = await makePaidInvoiceEvent()
    const buyerService = {
      handleInvoice: async () => new Promise<void>(() => undefined),
    }

    startWorker([], {
      terms,
      buyerService,
      configureConnection: (target) => injectInvoiceOnSubscribe(target, invoiceEvent),
    })

    await waitFor(() => invoiceWaiters().length === 1)
    const waiter = invoiceWaiters()[0]

    connection.close()

    // The abandoned waiter belongs to the closed connection and must be removed,
    // even while the wallet call is still running.
    await waitFor(() => !invoiceWaiters().includes(waiter))
  })

  it('closes the connection when the invoice backlog count is exceeded', async () => {
    const terms = [{ amount: 250_000_000, unit: 'msats', period: 2592000 }]
    let release: (() => void) | undefined
    const gate = new Promise<void>((resolve) => {
      release = resolve
    })
    const calls: any[][] = []
    const buyerService = {
      handleInvoice: async (...args: any[]) => {
        calls.push(args)
        return gate
      },
    }
    const invoiceEvent = await makePaidInvoiceEvent()

    startWorker([], { terms, buyerService })
    await waitFor(() => typeof connection.invoiceOnEvent === 'function')

    for (let index = 0; index <= PEERING_INVOICE_MAX_PENDING_EVENTS + 1; index += 1) {
      connection.invoiceOnEvent?.(invoiceEvent)
    }

    await waitFor(() => connection.closeCalls > 0)
    release?.()
    await new Promise((resolve) => setTimeout(resolve, 50))

    // The in-flight call finishes, but the 99 queued events were discarded.
    expect(calls).to.have.length(1)
  })

  it('closes the connection when the invoice backlog bytes are exceeded', async () => {
    const terms = [{ amount: 250_000_000, unit: 'msats', period: 2592000 }]
    const buyerService = {
      handleInvoice: async () => new Promise<void>(() => undefined),
    }
    const invoiceEvent = await makePaidInvoiceEvent()
    const hugeEvent = {
      ...invoiceEvent,
      content: 'x'.repeat(PEERING_INVOICE_MAX_PENDING_EVENT_BYTES),
    }

    startWorker([], { terms, buyerService })
    await waitFor(() => typeof connection.invoiceOnEvent === 'function')

    connection.invoiceOnEvent?.(invoiceEvent)
    connection.invoiceOnEvent?.(hugeEvent)

    await waitFor(() => connection.closeCalls > 0)
  })

  it('keeps processing invoices after a malformed event', async () => {
    const calls: any[][] = []
    const terms = [{ amount: 250_000_000, unit: 'msats', period: 2592000 }]
    const buyerService = {
      handleInvoice: async (...args: any[]) => {
        calls.push(args)
      },
    }
    const invoiceEvent = await makePaidInvoiceEvent()

    startWorker([], { terms, buyerService })
    await waitFor(() => typeof connection.invoiceOnEvent === 'function')
    connection.invoiceOnEvent?.({} as any)
    connection.invoiceOnEvent?.(invoiceEvent)
    await waitFor(() => calls.length > 0)

    expect(calls).to.have.length(1)
    expect(calls[0][2].id).to.equal(invoiceEvent.id)
  })
})
