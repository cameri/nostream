import chai from 'chai'
import chaiAsPromised from 'chai-as-promised'
import Sinon from 'sinon'
import sinonChai from 'sinon-chai'

import { PaymentsProcessorOutcomeUnknownError } from '../../../src/@types/clients'
import { Event } from '../../../src/@types/event'
import { OperatorNotificationEventType } from '../../../src/@types/operator-notifications'
import {
  PeeringInvoice,
  PeeringInvoiceReason,
  PeeringInvoiceStatus,
} from '../../../src/@types/peering'
import { PeeringPeer, Settings } from '../../../src/@types/settings'
import { PeeringBuyerService } from '../../../src/services/peering-buyer-service'
import * as peeringAdvertisement from '../../../src/utils/peering-advertisement'
import { peeringBudgetWindow } from '../../../src/utils/peering-billing'

chai.use(sinonChai)
chai.use(chaiAsPromised)
const { expect } = chai

const INVOICE =
  'lnbc2500u1pvjluezsp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygspp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpu9qrsgquk0rl77nj30yxdy8j9vdx85fkpmdla2087ne0xh8nhedh8w27kyke0lp53ut353s06fv3qfegext0eh0ymjpf39tuven09sam30g4vgpfna3rh'
const PAYMENT_HASH = '0001020304050607080900010203040506070809000102030405060708090102'
const SELF = 'b'.repeat(64)
const PEER = 'a'.repeat(64)

describe('PeeringBuyerService', () => {
  const now = new Date('2026-11-18T12:00:00.000Z')
  let sandbox: Sinon.SinonSandbox
  let service: PeeringBuyerService
  let dbClient: any
  let trx: { commit: Sinon.SinonStub; rollback: Sinon.SinonStub }
  let invoiceRepository: any
  let paymentsService: any
  let notificationOutboxRepository: any
  let fetchAdvertisement: Sinon.SinonStub
  let settings: Settings
  let peer: PeeringPeer
  let event: Event

  const invoice = (overrides: Partial<PeeringInvoice> = {}): PeeringInvoice => ({
    paymentHash: PAYMENT_HASH,
    eventId: 'event-1',
    peerPubkey: PEER,
    bolt11: INVOICE,
    amountMsats: 250_000_000n,
    status: PeeringInvoiceStatus.RECEIVED,
    reason: null,
    autoPaid: false,
    budgetPeriodStart: null,
    budgetPeriodEnd: null,
    termPeriodSeconds: 2592000,
    expiresAt: new Date(now.getTime() + 60_000),
    seenCount: 1,
    paidAt: null,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  })

  const advertisement = {
    enabled: true,
    scopes: [{ kinds: [1] }],
    terms: [{ amount: 250_000_000, unit: 'msats', period: 2592000 }],
    supportedNips: [77],
  }

  beforeEach(() => {
    sandbox = Sinon.createSandbox()
    trx = { commit: sandbox.stub().resolves(), rollback: sandbox.stub().resolves() }
    dbClient = { transaction: sandbox.stub().resolves(trx) }

    invoiceRepository = {
      insertIfNew: sandbox.stub().resolves({ inserted: true, invoice: invoice() }),
      findByHash: sandbox.stub().resolves(invoice()),
      update: sandbox.stub().callsFake(async (_hash, changes) => invoice(changes)),
      claim: sandbox.stub().resolves(invoice({ status: PeeringInvoiceStatus.PAYING })),
      claimForAttempt: sandbox.stub().callsFake(async (_hash, _from, to, attemptId, changes) =>
        invoice({ ...changes, status: to, paymentAttemptId: attemptId }),
      ),
      transitionAttempt: sandbox.stub().callsFake(async (_hash, attemptId, _from, to, changes) =>
        invoice({ ...changes, status: to, paymentAttemptId: attemptId }),
      ),
      transitionStale: sandbox.stub().callsFake(async (_hash, attemptId, _staleBefore, to, changes) =>
        invoice({ ...changes, status: to, paymentAttemptId: attemptId }),
      ),
      list: sandbox.stub().resolves([]),
      listStalePaying: sandbox.stub().resolves([]),
      reserveBudget: sandbox.stub().resolves(250_000_000n),
      releaseBudget: sandbox.stub().resolves(),
      listBudgets: sandbox.stub().resolves([]),
      countInWindows: sandbox.stub().resolves(new Map()),
    }

    paymentsService = {
      payInvoice: sandbox.stub().resolves({ paymentHash: PAYMENT_HASH, settled: true }),
    }

    notificationOutboxRepository = { enqueue: sandbox.stub().resolves() }
    fetchAdvertisement = sandbox.stub(peeringAdvertisement, 'fetchPeeringAdvertisement').resolves(advertisement)

    settings = {
      info: { name: 'relay', relay_url: 'wss://relay.example.com' },
      payments: { enabled: true },
      peering: {
        enabled: true,
        autoPay: {
          enabled: true,
          globalBudget: { amount: 10_000_000_000, unit: 'msats', period: 2592000 },
        },
        peers: [
          {
            pubkey: PEER,
            relayUrl: 'wss://peer.example.com',
            budget: { amount: 1_000_000_000, unit: 'msats', period: 2592000 },
          },
        ],
      },
    } as Settings

    peer = settings.peering!.peers![0]
    event = {
      id: 'event-1',
      pubkey: PEER,
      created_at: Math.floor(now.getTime() / 1000),
      kind: 402,
      tags: [
        ['p', SELF],
        ['t', 'peering'],
        ['bolt11', INVOICE],
        ['i', 'seller-invoice-1'],
        ['expiration', String(Math.floor(now.getTime() / 1000) + 60)],
      ],
      content: '',
      sig: 'c'.repeat(128),
    }

    service = new PeeringBuyerService(
      dbClient,
      invoiceRepository,
      paymentsService,
      notificationOutboxRepository,
      () => settings,
      () => SELF,
    )
  })

  afterEach(() => sandbox.restore())

  it('auto-pays a trusted invoice that matches the advertised term', async () => {
    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).to.have.been.calledOnceWith(INVOICE)
    expect(invoiceRepository.reserveBudget).to.have.been.calledTwice
    expect(invoiceRepository.transitionAttempt).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match.any,
      [PeeringInvoiceStatus.PAYING],
      PeeringInvoiceStatus.PAID,
      Sinon.match({ autoPaid: true, reason: null }),
    )
    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
  })

  it('holds an invoice over the per-peer budget without paying', async () => {
    invoiceRepository.reserveBudget.resolves(undefined)

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.BUDGET_EXCEEDED)
  })

  it('holds an invoice whose amount does not match the advertised term', async () => {
    const result = await service.handleInvoice(
      peer,
      { ...advertisement, terms: [{ amount: 21_000, unit: 'sats', period: 2592000 }] },
      event,
      now,
    )

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.AMOUNT_MISMATCH)
  })

  it('holds an invoice when auto-pay is disabled', async () => {
    settings.peering!.autoPay!.enabled = false

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.AUTO_PAY_DISABLED)
  })

  it('holds an invoice from an unconfigured pubkey', async () => {
    event.pubkey = 'd'.repeat(64)

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.UNKNOWN_PEER)
  })

  it('does not pay a duplicate payment hash twice', async () => {
    invoiceRepository.insertIfNew.resolves({
      inserted: false,
      peerMismatch: false,
      invoice: invoice({ status: PeeringInvoiceStatus.PAID, paidAt: now }),
    })

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(invoiceRepository.update).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
  })

  it('holds a duplicate payment hash republished by a different peer', async () => {
    invoiceRepository.insertIfNew.resolves({
      inserted: false,
      peerMismatch: true,
      invoice: invoice({ peerPubkey: 'e'.repeat(64) }),
    })

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(invoiceRepository.update).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({
        status: PeeringInvoiceStatus.HELD,
        reason: PeeringInvoiceReason.UNKNOWN_PEER,
      }),
      undefined,
      [PeeringInvoiceStatus.RECEIVED],
    )
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.UNKNOWN_PEER)
  })

  it('leaves a paid invoice alone when another peer republishes its hash', async () => {
    invoiceRepository.insertIfNew.resolves({
      inserted: false,
      peerMismatch: true,
      invoice: invoice({ peerPubkey: 'e'.repeat(64), status: PeeringInvoiceStatus.PAID }),
    })
    invoiceRepository.update.resolves(undefined)
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.PAID }))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
  })

  it('holds and releases the budget when the wallet payment fails', async () => {
    paymentsService.payInvoice.rejects(new Error('insufficient balance'))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(invoiceRepository.releaseBudget).to.have.been.calledTwice
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.PAYMENT_FAILED)
  })

  it('approves a held invoice within the budget and records the spend', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    invoiceRepository.claimForAttempt.resolves(
      invoice({ status: PeeringInvoiceStatus.PAYING, paymentAttemptId: 'attempt-1' }),
    )

    const result = await service.approve(PAYMENT_HASH, now)

    expect(peeringAdvertisement.fetchPeeringAdvertisement).to.have.been.calledWith('wss://peer.example.com')
    expect(paymentsService.payInvoice).to.have.been.calledOnce
    expect(invoiceRepository.claimForAttempt).to.have.been.calledWith(
      PAYMENT_HASH,
      [PeeringInvoiceStatus.HELD, PeeringInvoiceStatus.FAILED],
      PeeringInvoiceStatus.PAYING,
      Sinon.match.string,
    )
    expect(invoiceRepository.reserveBudget).to.have.been.calledTwice
    expect(invoiceRepository.transitionAttempt).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match.any,
      [PeeringInvoiceStatus.PAYING],
      PeeringInvoiceStatus.PAID,
      Sinon.match({ autoPaid: false }),
    )
    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
  })

  it('does not pay a held invoice past its expiry', async () => {
    invoiceRepository.findByHash.resolves(
      invoice({
        status: PeeringInvoiceStatus.HELD,
        expiresAt: new Date(now.getTime() - 1_000),
      }),
    )

    const result = await service.approve(PAYMENT_HASH, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(invoiceRepository.claimForAttempt).not.to.have.been.called
    expect(invoiceRepository.reserveBudget).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.EXPIRED)
  })

  it('does not pay a held invoice after the peer advertised a different term', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    fetchAdvertisement.resolves({
      ...advertisement,
      terms: [{ amount: 21_000, unit: 'sats', period: 2592000 }],
    })

    const result = await service.approve(PAYMENT_HASH, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(invoiceRepository.claimForAttempt).not.to.have.been.called
    expect(invoiceRepository.reserveBudget).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.AMOUNT_MISMATCH)
  })

  it('refuses to approve a held invoice that would exceed the peer budget', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    invoiceRepository.reserveBudget.resolves(undefined)

    const result = await service.approve(PAYMENT_HASH, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.BUDGET_EXCEEDED)
  })

  it('does not pay a held invoice from a peer that is no longer configured', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    settings.peering!.peers = []

    const result = await service.approve(PAYMENT_HASH, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(peeringAdvertisement.fetchPeeringAdvertisement).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.UNKNOWN_PEER)
  })

  it('leaves an unresolved payment attempt alone instead of holding it', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'pending' })

    await expect(service.approve(PAYMENT_HASH, now)).to.be.rejectedWith('not awaiting approval')

    expect(invoiceRepository.update).not.to.have.been.called
    expect(paymentsService.payInvoice).not.to.have.been.called
  })

  it('returns the current row when a validation hold loses the race', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    invoiceRepository.update.resolves(undefined)
    invoiceRepository.findByHash.onSecondCall().resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
    fetchAdvertisement.resolves({
      ...advertisement,
      terms: [{ amount: 21_000, unit: 'sats', period: 2592000 }],
    })

    const result = await service.approve(PAYMENT_HASH, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(invoiceRepository.update).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({ status: PeeringInvoiceStatus.HELD, reason: PeeringInvoiceReason.AMOUNT_MISMATCH }),
      undefined,
      [PeeringInvoiceStatus.HELD, PeeringInvoiceStatus.FAILED],
    )
    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
  })

  it('rejects a held invoice', async () => {
    invoiceRepository.claim.resolves(invoice({ status: PeeringInvoiceStatus.REJECTED }))

    const result = await service.reject(PAYMENT_HASH)

    expect(result.status).to.equal(PeeringInvoiceStatus.REJECTED)
    expect(paymentsService.payInvoice).not.to.have.been.called
  })


  it('holds an invoice when the peer advertises an invalid term', async () => {
    const result = await service.handleInvoice(
      peer,
      {
        ...advertisement,
        terms: [
          { amount: 1000, unit: 'msats', period: 3600 },
          { amount: 2000, unit: 'msats', period: 3600 },
        ],
      },
      event,
      now,
    )

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.AMOUNT_MISMATCH)
  })

  it('holds an invoice when the peer has no budget configured', async () => {
    peer.budget = undefined

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.BUDGET_NOT_CONFIGURED)
  })

  it('holds an expired invoice without reserving a budget', async () => {
    event.tags = event.tags.map((tag) =>
      tag[0] === 'expiration' ? ['expiration', String(Math.floor(now.getTime() / 1000) - 1)] : tag,
    )

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(invoiceRepository.reserveBudget).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.EXPIRED)
  })

  it('holds when the global budget has no room even if the peer budget does', async () => {
    invoiceRepository.reserveBudget.onFirstCall().resolves(250_000_000n)
    invoiceRepository.reserveBudget.onSecondCall().resolves(undefined)

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.BUDGET_EXCEEDED)
    expect(notificationOutboxRepository.enqueue).to.have.been.calledWith(
      OperatorNotificationEventType.PEERING_INVOICE_FAILED,
      Sinon.match({ paymentHash: PAYMENT_HASH, reason: PeeringInvoiceReason.BUDGET_EXCEEDED }),
    )
  })

  it('holds when the processor reports a different payment hash', async () => {
    paymentsService.payInvoice.resolves({ paymentHash: 'f'.repeat(64), settled: true })

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(invoiceRepository.releaseBudget).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
    expect(result.reason).to.equal(PeeringInvoiceReason.PAYMENT_FAILED)
  })

  it('keeps the charge when the wallet paid but the paid update fails', async () => {
    invoiceRepository.transitionAttempt
      .onFirstCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
      .onSecondCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
      .onThirdCall()
      .rejects(new Error('database down'))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(invoiceRepository.releaseBudget).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
  })

  it('recovers a paying invoice from the wallet result', async () => {
    invoiceRepository.listStalePaying.resolves([invoice({ status: PeeringInvoiceStatus.PAYING })])
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'completed' })

    expect(await service.recover(now)).to.equal(1)
    expect(paymentsService.getInvoiceFromPaymentsProcessor).to.have.been.calledWith(
      PAYMENT_HASH,
      'outgoing',
    )
    expect(invoiceRepository.update).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({ status: PeeringInvoiceStatus.PAID, autoPaid: false }),
    )
    expect(notificationOutboxRepository.enqueue).to.have.been.calledWith(
      OperatorNotificationEventType.PEERING_INVOICE_PAID,
      Sinon.match({ paymentHash: PAYMENT_HASH }),
    )
  })

  it('releases and holds a paying invoice the wallet reports expired', async () => {
    invoiceRepository.listStalePaying.resolves([
      invoice({
        status: PeeringInvoiceStatus.PAYING,
        autoPaid: true,
        budgetPeriodStart: now,
        budgetPeriodEnd: new Date(now.getTime() + 60_000),
        globalBudgetPeriodStart: now,
        globalBudgetPeriodEnd: new Date(now.getTime() + 60_000),
      }),
    ])
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'expired' })
    invoiceRepository.transitionStale.resolves(
      invoice({
        status: PeeringInvoiceStatus.HELD,
        budgetPeriodStart: now,
        budgetPeriodEnd: new Date(now.getTime() + 60_000),
        globalBudgetPeriodStart: now,
        globalBudgetPeriodEnd: new Date(now.getTime() + 60_000),
      }),
    )

    expect(await service.recover(now)).to.equal(1)
    expect(invoiceRepository.transitionStale).to.have.been.calledWith(
      PAYMENT_HASH,
      undefined,
      Sinon.match.instanceOf(Date),
      PeeringInvoiceStatus.HELD,
    )
    expect(invoiceRepository.releaseBudget).to.have.been.calledTwice
    expect(invoiceRepository.update).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({ reason: PeeringInvoiceReason.PAYMENT_FAILED, autoPaid: false }),
    )
    expect(notificationOutboxRepository.enqueue).to.have.been.calledWith(
      OperatorNotificationEventType.PEERING_INVOICE_FAILED,
      Sinon.match({ paymentHash: PAYMENT_HASH, reason: PeeringInvoiceReason.PAYMENT_FAILED }),
    )
  })

  it('leaves a newer attempt alone when an old recovery finds the invoice expired', async () => {
    invoiceRepository.listStalePaying.resolves([
      invoice({
        status: PeeringInvoiceStatus.PAYING,
        paymentAttemptId: 'attempt-1',
        budgetPeriodStart: now,
        budgetPeriodEnd: new Date(now.getTime() + 60_000),
      }),
    ])
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'expired' })
    invoiceRepository.transitionStale.resolves(undefined)

    expect(await service.recover(now)).to.equal(0)
    expect(invoiceRepository.transitionStale).to.have.been.calledWith(
      PAYMENT_HASH,
      'attempt-1',
      Sinon.match.instanceOf(Date),
      PeeringInvoiceStatus.HELD,
    )
    expect(invoiceRepository.releaseBudget).not.to.have.been.called
  })

  it('releases the windows returned by the claim, not the stale snapshot', async () => {
    invoiceRepository.listStalePaying.resolves([
      invoice({ status: PeeringInvoiceStatus.PAYING, paymentAttemptId: 'attempt-1' }),
    ])
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'expired' })
    invoiceRepository.transitionStale.resolves(
      invoice({
        status: PeeringInvoiceStatus.HELD,
        budgetPeriodStart: now,
        budgetPeriodEnd: new Date(now.getTime() + 60_000),
      }),
    )

    expect(await service.recover(now)).to.equal(1)
    expect(invoiceRepository.releaseBudget).to.have.been.calledWith(`peer:${PEER}`, now, 250_000_000n)
  })

  it('does not release a reservation twice for retained recovery snapshots', async () => {
    const snapshot = invoice({
      status: PeeringInvoiceStatus.PAYING,
      paymentAttemptId: 'attempt-1',
      budgetPeriodStart: now,
      budgetPeriodEnd: new Date(now.getTime() + 60_000),
    })
    invoiceRepository.listStalePaying.resolves([snapshot])
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'expired' })
    invoiceRepository.transitionStale.onFirstCall().resolves(
      invoice({
        status: PeeringInvoiceStatus.HELD,
        budgetPeriodStart: now,
        budgetPeriodEnd: new Date(now.getTime() + 60_000),
      }),
    )
    invoiceRepository.transitionStale.onSecondCall().resolves(undefined)

    expect(await service.recover(now)).to.equal(1)
    expect(await service.recover(now)).to.equal(0)
    expect(invoiceRepository.releaseBudget).to.have.been.calledOnce
  })

  it('reconciles every stale paying invoice when more than 100 are stuck', async () => {
    const stale = Array.from({ length: 101 }, (_, index) =>
      invoice({
        paymentHash: `stale-${index.toString().padStart(3, '0')}`,
        status: PeeringInvoiceStatus.PAYING,
        paymentActivityAt: new Date(now.getTime() - 3_600_000 - index * 1_000),
      }),
    )
    invoiceRepository.listStalePaying.onFirstCall().resolves(stale.slice(0, 100))
    invoiceRepository.listStalePaying.onSecondCall().resolves(stale.slice(100))
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'expired' })

    expect(await service.recover(now)).to.equal(101)

    expect(invoiceRepository.listStalePaying).to.have.been.calledTwice
    expect(invoiceRepository.listStalePaying.secondCall.args[2]).to.deep.equal({
      paymentActivityAt: stale[99].paymentActivityAt,
      paymentHash: stale[99].paymentHash,
    })
  })

  it('runs one recovery pass at a time', async () => {
    let resolvePage!: (rows: PeeringInvoice[]) => void
    const page = new Promise<PeeringInvoice[]>((resolve) => {
      resolvePage = resolve
    })
    invoiceRepository.listStalePaying.onFirstCall().returns(page)

    const first = service.recover(now)
    const second = service.recover(now)
    resolvePage([])

    expect(await Promise.all([first, second])).to.deep.equal([0, 0])
    expect(invoiceRepository.listStalePaying).to.have.been.calledOnce
  })

  it('waits for a slow NWC reply inside its configured window', async () => {
    settings.payments!.processor = 'nwc'
    settings.paymentsProcessors = { nwc: { replyTimeoutMs: 30_000, invoiceExpirySeconds: 3_600 } }
    const clock = sandbox.useFakeTimers({ now: now.getTime() })
    invoiceRepository.listStalePaying.resolves([invoice({ status: PeeringInvoiceStatus.PAYING })])
    let resolveLookup!: (result: { status: string }) => void
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().returns(
      new Promise((resolve) => {
        resolveLookup = resolve
      }),
    )

    const recovering = service.recover(now)
    await clock.tickAsync(12_000)
    resolveLookup({ status: 'pending' })

    expect(await recovering).to.equal(0)
    expect(invoiceRepository.transitionStale).not.to.have.been.called
    expect(invoiceRepository.update).not.to.have.been.called
  })

  it('continues the pass when a wallet lookup never answers', async () => {
    const clock = sandbox.useFakeTimers({ now: now.getTime() })
    invoiceRepository.listStalePaying.resolves([
      invoice({ status: PeeringInvoiceStatus.PAYING }),
    ])
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().returns(new Promise(() => undefined))

    const recovering = service.recover(now)
    await clock.tickAsync(10_000)

    expect(await recovering).to.equal(0)
    expect(invoiceRepository.transitionStale).not.to.have.been.called
    expect(invoiceRepository.update).not.to.have.been.called
  })

  it('still records a payment when the notification outbox fails', async () => {
    notificationOutboxRepository.enqueue.rejects(new Error('outbox down'))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
  })

  it('throws when approving an unknown or already-decided invoice', async () => {
    invoiceRepository.findByHash.resolves(undefined)
    await expect(service.approve(PAYMENT_HASH, now)).to.be.rejectedWith('not found')

    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.PAID }))
    expect((await service.approve(PAYMENT_HASH, now)).status).to.equal(PeeringInvoiceStatus.PAID)

    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    invoiceRepository.claimForAttempt.resolves(undefined)
    await expect(service.approve(PAYMENT_HASH, now)).to.be.rejectedWith('not awaiting approval')
    invoiceRepository.claim.resolves(undefined)
    await expect(service.reject(PAYMENT_HASH)).to.be.rejectedWith('not awaiting a decision')
  })


  it('records a malformed invoice instead of dropping it', async () => {
    event.tags = event.tags.filter((tag) => tag[0] !== 'bolt11')

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.reason).to.equal(PeeringInvoiceReason.INVALID_INVOICE)
    expect(invoiceRepository.insertIfNew).to.have.been.calledWith(
      Sinon.match({ paymentHash: Sinon.match(/^invalid:/), amountMsats: 0n }),
    )
  })

  it('persists the known period when holding an invoice', async () => {
    settings.peering!.autoPay!.enabled = false

    await service.handleInvoice(peer, advertisement, event, now)

    expect(invoiceRepository.update).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({ status: PeeringInvoiceStatus.HELD, termPeriodSeconds: 2592000 }),
    )
  })

  it('checks the global budget when the peer has no budget', async () => {
    peer.budget = undefined
    const held = await service.handleInvoice(peer, advertisement, event, now)
    expect(held.reason).to.equal(PeeringInvoiceReason.BUDGET_NOT_CONFIGURED)

    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    await service.approve(PAYMENT_HASH, now)

    expect(invoiceRepository.reserveBudget).to.have.been.calledOnceWith(
      'global',
      Sinon.match.any,
      Sinon.match.any,
      250_000_000n,
      10_000_000_000n,
      Sinon.match.any,
    )
    expect(paymentsService.payInvoice).to.have.been.calledOnce
  })


  it('does not pay a manual invoice when reserving spend fails', async () => {
    peer.budget = undefined
    const held = await service.handleInvoice(peer, advertisement, event, now)
    expect(held.reason).to.equal(PeeringInvoiceReason.BUDGET_NOT_CONFIGURED)

    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))
    invoiceRepository.claimForAttempt.resolves(
      invoice({ status: PeeringInvoiceStatus.PAYING, paymentAttemptId: 'attempt-1' }),
    )
    invoiceRepository.reserveBudget.rejects(new Error('budget store down'))

    const result = await service.approve(PAYMENT_HASH, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(result.reason).to.equal(PeeringInvoiceReason.BUDGET_EXCEEDED)
  })

  it('keeps a failed payment recoverable when the refund also fails', async () => {
    paymentsService.payInvoice.rejects(new Error('wallet down'))
    invoiceRepository.releaseBudget.rejects(new Error('budget store down'))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
    expect(result.reason).to.equal(PeeringInvoiceReason.PAYMENT_FAILED)
    expect(invoiceRepository.update).not.to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({ status: PeeringInvoiceStatus.HELD }),
    )
  })


  it('recovers a paying invoice when the peer redelivers it', async () => {
    invoiceRepository.insertIfNew.resolves({
      inserted: false,
      invoice: invoice({ status: PeeringInvoiceStatus.PAYING }),
    })
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'completed' })

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
    expect(invoiceRepository.update).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match({ status: PeeringInvoiceStatus.PAID }),
    )
  })

  it('recovers a paying invoice before an operator approval', async () => {
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'completed' })

    const result = await service.approve(PAYMENT_HASH, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
    expect(paymentsService.payInvoice).not.to.have.been.called
  })


  it('recovers a PAYING row when the claim is lost to a restart', async () => {
    invoiceRepository.claimForAttempt.resolves(undefined)
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
    paymentsService.getInvoiceFromPaymentsProcessor = sandbox.stub().resolves({ status: 'completed' })

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAID)
    expect(paymentsService.payInvoice).not.to.have.been.called
  })


  it('refuses to approve a malformed invoice', async () => {
    invoiceRepository.findByHash.resolves(
      invoice({ paymentHash: 'invalid:abc', amountMsats: 0n, status: PeeringInvoiceStatus.HELD }),
    )

    await expect(service.approve('invalid:abc', now)).to.be.rejectedWith('no decodable payment')
    expect(paymentsService.payInvoice).not.to.have.been.called
  })


  it('does not submit after recovery took the attempt', async () => {
    invoiceRepository.transitionAttempt
      .onFirstCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING, paymentAttemptId: 'attempt-1' }))
      .onSecondCall()
      .resolves(undefined)
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).not.to.have.been.called
    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
  })

  it('does not report paid when the paid transition loses the row', async () => {
    invoiceRepository.transitionAttempt
      .onFirstCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING, paymentAttemptId: 'attempt-1' }))
      .onSecondCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING, paymentAttemptId: 'attempt-1' }))
      .onThirdCall()
      .resolves(undefined)
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(paymentsService.payInvoice).to.have.been.calledOnce
    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
    expect(notificationOutboxRepository.enqueue).not.to.have.been.calledWith(
      OperatorNotificationEventType.PEERING_INVOICE_PAID,
    )
  })

  it('returns the current row when the failed-payment claim is lost', async () => {
    invoiceRepository.transitionAttempt
      .onFirstCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
      .onSecondCall()
      .resolves(invoice({ status: PeeringInvoiceStatus.PAYING }))
      .onThirdCall()
      .resolves(undefined)
    paymentsService.payInvoice.rejects(new Error('wallet down'))
    invoiceRepository.findByHash.resolves(invoice({ status: PeeringInvoiceStatus.HELD }))

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.HELD)
    expect(invoiceRepository.releaseBudget).not.to.have.been.called
  })


  it('keeps a pending wallet payment reserved for recovery', async () => {
    paymentsService.payInvoice.resolves({ paymentHash: PAYMENT_HASH, settled: false })

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
    expect(invoiceRepository.releaseBudget).not.to.have.been.called
  })

  it('keeps an unknown wallet outcome reserved for recovery', async () => {
    paymentsService.payInvoice.rejects(new PaymentsProcessorOutcomeUnknownError())

    const result = await service.handleInvoice(peer, advertisement, event, now)

    expect(result.status).to.equal(PeeringInvoiceStatus.PAYING)
    expect(invoiceRepository.releaseBudget).not.to.have.been.called
    expect(invoiceRepository.transitionAttempt).to.have.been.calledWith(
      PAYMENT_HASH,
      Sinon.match.any,
      [PeeringInvoiceStatus.PAYING],
      PeeringInvoiceStatus.PAYING,
      Sinon.match({ autoPaid: true }),
    )
  })

  it('returns no summaries when no budget is configured', async () => {
    settings.peering!.autoPay!.globalBudget = undefined
    settings.peering!.peers![0].budget = undefined

    expect(await service.budgetSummary(now)).to.deep.equal([])
    expect(invoiceRepository.listBudgets).not.to.have.been.called
    expect(invoiceRepository.countInWindows).not.to.have.been.called
  })

  it('uses zeros when a grouped count has no row for a window', async () => {
    invoiceRepository.countInWindows.resolves(new Map())
    invoiceRepository.listBudgets.resolves([])

    const [summary] = await service.budgetSummary(now)

    expect(summary).to.include({ received: 0, paid: 0, held: 0, spentMsats: 0n })
  })

  it('summarizes peers with different periods in one grouped count', async () => {
    const monthly = peeringBudgetWindow(now, 2592000)
    const daily = peeringBudgetWindow(now, 86_400)
    const otherPeer = 'c'.repeat(64)
    settings.peering!.peers!.push({
      pubkey: otherPeer,
      relayUrl: 'wss://other.example.com',
      budget: { amount: 500_000, unit: 'msats', period: 86_400 },
    })
    invoiceRepository.countInWindows.resolves(
      new Map([
        ['global', { received: 4, paid: 2, held: 1 }],
        [`peer:${PEER}`, { received: 3, paid: 1, held: 1 }],
        [`peer:${otherPeer}`, { received: 1, paid: 1, held: 0 }],
      ]),
    )
    invoiceRepository.listBudgets.resolves([
      { scope: 'global', periodStart: monthly.start, periodEnd: monthly.end, spentMsats: 200_000_000n },
      { scope: `peer:${PEER}`, periodStart: monthly.start, periodEnd: monthly.end, spentMsats: 250_000_000n },
      { scope: `peer:${otherPeer}`, periodStart: daily.start, periodEnd: daily.end, spentMsats: 100_000n },
    ])

    const summaries = await service.budgetSummary(now)

    expect(invoiceRepository.countInWindows).to.have.been.calledOnce
    expect(invoiceRepository.listBudgets).to.have.been.calledWith([
      { scope: 'global', periodStart: monthly.start },
      { scope: `peer:${PEER}`, periodStart: monthly.start },
      { scope: `peer:${otherPeer}`, periodStart: daily.start },
    ])
    expect(summaries.find((summary) => summary.peerPubkey === otherPeer)).to.include({
      received: 1,
      paid: 1,
      held: 0,
      spentMsats: 100_000n,
    })
  })

  it('summarizes per-peer and global budget spend', async () => {
    const window = peeringBudgetWindow(now, 2592000)
    invoiceRepository.countInWindows.resolves(
      new Map([
        [`peer:${PEER}`, { received: 2, paid: 1, held: 1 }],
        ['global', { received: 2, paid: 1, held: 1 }],
      ]),
    )
    invoiceRepository.listBudgets.resolves([
      { scope: `peer:${PEER}`, periodStart: window.start, periodEnd: window.end, spentMsats: 250_000_000n },
      { scope: 'global', periodStart: window.start, periodEnd: window.end, spentMsats: 250_000_000n },
    ])

    const summaries = await service.budgetSummary(now)
    const peerSummary = summaries.find((summary) => summary.scope === 'peer')
    const globalSummary = summaries.find((summary) => summary.scope === 'global')

    expect(peerSummary).to.include({
      peerPubkey: PEER,
      spentMsats: 250_000_000n,
      remainingMsats: 750_000_000n,
      received: 2,
      paid: 1,
      held: 1,
    })
    expect(globalSummary?.remainingMsats).to.equal(9_750_000_000n)
    expect(invoiceRepository.countInWindows).to.have.been.calledOnce
    expect(invoiceRepository.listBudgets).to.have.been.calledWith([
      { scope: 'global', periodStart: window.start },
      { scope: `peer:${PEER}`, periodStart: window.start },
    ])
  })
})
