import { createRequire } from 'node:module'
import { join } from 'node:path'

import { expect } from 'chai'
import Sinon from 'sinon'

const requireFromRepo = createRequire(join(process.cwd(), 'package.json'))
const migration = requireFromRepo('./migrations/20261209_130000_widen_shortened_peering_budget_windows.js')

describe('migrations/20261209_130000_widen_shortened_peering_budget_windows', () => {
  it('widens existing rows to a full year before retention starts', async () => {
    const raw = Sinon.stub().resolves({ rowCount: 2 })

    await migration.up({ raw })

    const [sql] = raw.firstCall.args
    expect(sql).to.include('UPDATE peering_budgets')
    expect(sql).to.include("period_start + interval '1 year'")
    expect(sql).to.include('WHERE period_end <')
  })

  it('exports a no-op down because the old ends cannot be reconstructed', async () => {
    expect(await migration.down()).to.equal(undefined)
  })
})
