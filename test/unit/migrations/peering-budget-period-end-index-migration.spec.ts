import { createRequire } from 'node:module'
import { join } from 'node:path'

import { expect } from 'chai'
import Sinon from 'sinon'

const requireFromRepo = createRequire(join(process.cwd(), 'package.json'))
const migration = requireFromRepo('./migrations/20261209_120000_add_peering_budget_period_end_index.js')

describe('migrations/20261209_120000_add_peering_budget_period_end_index', () => {
  it('opts out of a transaction so CREATE INDEX CONCURRENTLY can run', () => {
    expect(migration.config).to.deep.equal({ transaction: false })
  })

  it('creates the retention index on up and drops it on down', async () => {
    const raw = Sinon.stub().resolves({ rows: [] })

    await migration.up({ raw })
    await migration.down({ raw })

    const statements = raw.getCalls().map((call) => String(call.args[0]))
    expect(
      statements.some(
        (sql) =>
          sql.includes('CREATE INDEX CONCURRENTLY IF NOT EXISTS') &&
          sql.includes('ON peering_budgets (period_end)'),
      ),
    ).to.equal(true)
    expect(raw.calledWith('DROP INDEX CONCURRENTLY IF EXISTS ??', ['peering_budgets_period_end_idx'])).to.equal(true)
  })
})
