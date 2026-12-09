import { After, Then, When, World } from '@cucumber/cucumber'
import { expect } from 'chai'
import { randomBytes } from 'node:crypto'
import { PeeringInvoiceStatus } from '../../../../src/@types/peering'
import { getMasterDbClient } from '../../../../src/database/client'
import { PeeringInvoiceRepository } from '../../../../src/repositories/peering-invoice-repository'
import { decodeBolt11 } from '../../../../src/utils/bolt11'

const INVOICE =
  'lnbc2500u1pvjluezsp5zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zyg3zygspp5qqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqqqsyqcyq5rqwzqfqypqdq5xysxxatsyp3k7enxv4jsxqzpu9qrsgquk0rl77nj30yxdy8j9vdx85fkpmdla2087ne0xh8nhedh8w27kyke0lp53ut353s06fv3qfegext0eh0ymjpf39tuven09sam30g4vgpfna3rh'
const now = new Date('2026-11-18T12:00:00.000Z')
When(
  'the buyer ingests one invoice twice and reserves against a {int} msat budget',
  async function (this: World<Record<string, any>>, limit: number) {
    const db = getMasterDbClient()
    const repository = new PeeringInvoiceRepository(db)
    const peerPubkey = randomBytes(32).toString('hex')
    const paymentHash = randomBytes(32).toString('hex')
    const scope = `peer:${peerPubkey}`
    this.parameters.ledgerPaymentHash = paymentHash
    this.parameters.ledgerDb = db
    this.parameters.ledgerScopes = [scope]
    this.parameters.ledgerInvoice = {
      paymentHash,
      eventId: `event-${peerPubkey}`,
      peerPubkey,
      bolt11: INVOICE,
      amountMsats: 250_000_000n,
      status: PeeringInvoiceStatus.RECEIVED,
      reason: null,
      autoPaid: false,
      budgetPeriodStart: null,
      budgetPeriodEnd: null,
      termPeriodSeconds: null,
      expiresAt: null,
      seenCount: 1,
      paidAt: null,
      createdAt: now,
      updatedAt: now,
    }

    const first = await repository.insertIfNew(this.parameters.ledgerInvoice)
    const second = await repository.insertIfNew(this.parameters.ledgerInvoice)
    this.parameters.ledgerInserted = [first.inserted, second.inserted]
    this.parameters.ledgerSeen = second.invoice.seenCount
    this.parameters.ledgerFirst = await repository.reserveBudget(scope, now, new Date(now.getTime() + 60_000), 600n, BigInt(limit), db)
    this.parameters.ledgerSecond = await repository.reserveBudget(scope, now, new Date(now.getTime() + 60_000), 600n, BigInt(limit), db)
  },
)
When(
  'the buyer ingests one invoice and then the same hash from a different peer',
  async function (this: World<Record<string, any>>) {
    const db = getMasterDbClient()
    const repository = new PeeringInvoiceRepository(db)
    const peerPubkey = randomBytes(32).toString('hex')
    const otherPeerPubkey = randomBytes(32).toString('hex')
    const paymentHash = randomBytes(32).toString('hex')

    this.parameters.ledgerDb = db
    this.parameters.ledgerPaymentHash = paymentHash
    this.parameters.ledgerPeerPubkey = peerPubkey
    this.parameters.ledgerInvoice = {
      paymentHash,
      eventId: `event-${peerPubkey}`,
      peerPubkey,
      bolt11: INVOICE,
      amountMsats: 250_000_000n,
      status: PeeringInvoiceStatus.RECEIVED,
      reason: null,
      autoPaid: false,
      budgetPeriodStart: null,
      budgetPeriodEnd: null,
      termPeriodSeconds: null,
      expiresAt: null,
      seenCount: 1,
      paidAt: null,
      createdAt: now,
      updatedAt: now,
    }

    const first = await repository.insertIfNew(this.parameters.ledgerInvoice)
    const second = await repository.insertIfNew({ ...this.parameters.ledgerInvoice, peerPubkey: otherPeerPubkey })
    this.parameters.ledgerInserted = [first.inserted, second.inserted]
    this.parameters.ledgerPeerMismatch = second.peerMismatch
    this.parameters.ledgerSeen = second.invoice.seenCount
  },
)

When('the retention sweep runs with an active long budget window', async function (this: World<Record<string, any>>) {
  const db = getMasterDbClient()
  const repository = new PeeringInvoiceRepository(db)
  const suffix = randomBytes(8).toString('hex')
  const activeScope = `peer:active-${suffix}`
  const endedScope = `peer:ended-${suffix}`
  const day = 86_400_000

  this.parameters.ledgerDb = db
  this.parameters.ledgerScopes = [activeScope, endedScope]

  await db('peering_budgets').insert([
    {
      scope: activeScope,
      period_start: new Date(now.getTime() - 100 * day),
      period_end: new Date(now.getTime() + 80 * day),
      spent_msats: '500000000',
    },
    {
      scope: endedScope,
      period_start: new Date(now.getTime() - 200 * day),
      period_end: new Date(now.getTime() - 91 * day),
      spent_msats: '500000000',
    },
  ])

  await repository.pruneBudgets(new Date(now.getTime() - 90 * day))
  this.parameters.ledgerActiveBudget = await db('peering_budgets').where('scope', activeScope).first()
  this.parameters.ledgerEndedBudget = await db('peering_budgets').where('scope', endedScope).first()
})

When(
  'the buyer reserves a longer budget and then a shorter one and counts the window',
  async function (this: World<Record<string, any>>) {
    const db = getMasterDbClient()
    const repository = new PeeringInvoiceRepository(db)
    const suffix = randomBytes(8).toString('hex')
    const peerPubkey = randomBytes(32).toString('hex')
    const otherPeerPubkey = randomBytes(32).toString('hex')
    const scope = `peer:${peerPubkey}`
    // A far-past window keeps the global count isolated from other integration data.
    const windowStart = new Date('2000-01-01T00:00:00.000Z')
    const annualEnd = new Date(windowStart.getTime() + 365 * 86_400_000)
    const windowEnd = new Date(windowStart.getTime() + 60 * 60_000)
    const paymentHashes = [randomBytes(32).toString('hex'), randomBytes(32).toString('hex'), randomBytes(32).toString('hex'), randomBytes(32).toString('hex')]

    this.parameters.ledgerDb = db
    this.parameters.ledgerScopes = [scope]
    this.parameters.ledgerPaymentHashes = paymentHashes

    await db('peering_invoices').insert(
      paymentHashes.map((paymentHash, index) => ({
        payment_hash: paymentHash,
        event_id: `event-${suffix}-${index}`,
        peer_pubkey: Buffer.from(index === 3 ? otherPeerPubkey : peerPubkey, 'hex'),
        bolt11: INVOICE,
        amount_msats: '1000',
        status: index === 0 || index === 3 ? PeeringInvoiceStatus.PAID : index === 1 ? PeeringInvoiceStatus.HELD : PeeringInvoiceStatus.RECEIVED,
        created_at: new Date(windowStart.getTime() + 1_000 + index),
      })),
    )

    await repository.reserveBudget(scope, windowStart, annualEnd, 600n, 10_000n, db)
    await repository.reserveBudget(scope, windowStart, new Date(windowStart.getTime() + 86_400_000), 100n, 10_000n, db)

    const [budget] = await repository.listBudgets([{ scope, periodStart: windowStart }])
    const counts = await repository.countInWindows([
      { scope, peerPubkey, periodStart: windowStart, periodEnd: windowEnd },
      { scope: 'global', periodStart: windowStart, periodEnd: windowEnd },
    ])

    this.parameters.ledgerBudget = budget
    this.parameters.ledgerWindowCounts = counts.get(scope)
    this.parameters.ledgerGlobalCounts = counts.get('global')
    this.parameters.ledgerAnnualEnd = annualEnd
  },
)

Then('the budget keeps its annual end and the grouped counts are correct', function (this: World<Record<string, any>>) {
  expect(this.parameters.ledgerBudget.spentMsats).to.equal(700n)
  expect(this.parameters.ledgerBudget.periodEnd.getTime()).to.equal(this.parameters.ledgerAnnualEnd.getTime())
  expect(this.parameters.ledgerWindowCounts).to.deep.equal({ received: 3, paid: 1, held: 1 })
  expect(this.parameters.ledgerGlobalCounts).to.deep.equal({ received: 4, paid: 2, held: 1 })
})

Then('the active window is kept and only ended windows are pruned', function (this: World<Record<string, any>>) {
  expect(this.parameters.ledgerActiveBudget).to.not.equal(undefined)
  expect(String(this.parameters.ledgerActiveBudget.spent_msats)).to.equal('500000000')
  expect(this.parameters.ledgerEndedBudget).to.equal(undefined)
})

Then('the ledger keeps the first peer\'s row with one sighting', async function (this: World<Record<string, any>>) {
  const rows = await this.parameters.ledgerDb('peering_invoices').where(
    'payment_hash',
    this.parameters.ledgerPaymentHash,
  )

  expect(this.parameters.ledgerInserted).to.deep.equal([true, false])
  expect(this.parameters.ledgerPeerMismatch).to.equal(true)
  expect(this.parameters.ledgerSeen).to.equal(1)
  expect(rows).to.have.length(1)
  expect(Buffer.from(rows[0].peer_pubkey).toString('hex')).to.equal(this.parameters.ledgerPeerPubkey)
  expect(rows[0].seen_count).to.equal(1)
})

Then(
  'the ledger has one row with two sightings and the second reservation is refused',
  async function (this: World<Record<string, any>>) {
    const db = this.parameters.ledgerDb
    const scope = this.parameters.ledgerScopes[0]
    const rows = await db('peering_invoices').where('payment_hash', this.parameters.ledgerPaymentHash)
    const budget = await db('peering_budgets').where('scope', scope).first()
    const decoded = decodeBolt11(INVOICE)

    expect(this.parameters.ledgerInserted).to.deep.equal([true, false])
    expect(this.parameters.ledgerSeen).to.equal(2)
    expect(rows).to.have.length(1)
    expect(rows[0].seen_count).to.equal(2)
    expect(this.parameters.ledgerFirst).to.equal(600n)
    expect(this.parameters.ledgerSecond).to.be.undefined
    expect(String(budget.spent_msats)).to.equal('600')
    expect(decoded.paymentHash).to.equal('0001020304050607080900010203040506070809000102030405060708090102')
    expect(decoded.amountMsats).to.equal(250_000_000n)
  },
)

After({ tags: '@peering-buyer-ledger' }, async function (this: World<Record<string, any>>) {
  const db = this.parameters.ledgerDb
  if (!db) return
  if (this.parameters.ledgerPaymentHash) {
    await db('peering_invoices').where('payment_hash', this.parameters.ledgerPaymentHash).delete()
  }
  if (this.parameters.ledgerPaymentHashes?.length) {
    await db('peering_invoices').whereIn('payment_hash', this.parameters.ledgerPaymentHashes).delete()
  }
  if (this.parameters.ledgerScopes?.length) {
    await db('peering_budgets').whereIn('scope', this.parameters.ledgerScopes).delete()
  }
  this.parameters.ledgerDb = undefined
  this.parameters.ledgerScopes = []
  this.parameters.ledgerPaymentHash = undefined
  this.parameters.ledgerPaymentHashes = undefined
})
