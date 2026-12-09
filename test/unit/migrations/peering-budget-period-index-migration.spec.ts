import { createRequire } from 'node:module'
import { join } from 'node:path'

import { expect } from 'chai'
import Sinon from 'sinon'

const requireFromRepo = createRequire(join(process.cwd(), 'package.json'))
const migration = requireFromRepo('./migrations/20261209_120000_add_peering_budget_period_index.js')

describe('migrations/20261209_120000_add_peering_budget_period_index', () => {
  it('adds the retention index on up and drops it on down', async () => {
    const index = Sinon.stub()
    const dropIndex = Sinon.stub()
    const alterTable = Sinon.stub().callsFake(async (_table: string, callback: (table: any) => void) => {
      callback({ index, dropIndex })
    })

    await migration.up({ schema: { alterTable } })
    await migration.down({ schema: { alterTable } })

    expect(index.calledOnceWithExactly(['period_start'], 'idx_peering_budgets_period_start')).to.equal(true)
    expect(dropIndex.calledOnceWithExactly(['period_start'], 'idx_peering_budgets_period_start')).to.equal(true)
  })
})
