import { createRequire } from 'node:module'
import { join } from 'node:path'

import { expect } from 'chai'
import Sinon from 'sinon'

const requireFromRepo = createRequire(join(process.cwd(), 'package.json'))
const migration = requireFromRepo('./migrations/20261209_130000_widen_shortened_peering_budget_windows.js')

describe('migrations/20261209_130000_widen_shortened_peering_budget_windows', () => {
  it('restores the longest recorded invoice window in one grouped pass', async () => {
    const raw = Sinon.stub().resolves({ rowCount: 2 })

    await migration.up({ raw })

    const [sql] = raw.firstCall.args
    expect(sql).to.include('WITH recorded AS')
    expect(sql).to.include("'peer:' || encode(peer_pubkey, 'hex')")
    expect(sql).to.include('UNION ALL')
    expect(sql).to.include('MAX(budget_period_end)')
    expect(sql).to.include('MAX(global_budget_period_end)')
    expect(sql).to.include('UPDATE peering_budgets b')
    expect(sql).to.include('FROM recorded')
    expect(sql).to.include('GREATEST(b.period_end, recorded.period_end)')
    expect(sql).not.to.include("interval '1 year'")
  })

  it('exports a no-op down because the old ends cannot be reconstructed', async () => {
    expect(await migration.down()).to.equal(undefined)
  })
})
