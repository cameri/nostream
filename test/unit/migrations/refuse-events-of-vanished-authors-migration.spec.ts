import { createRequire } from 'node:module'

import { expect } from 'chai'

const requireFromHere = createRequire(__filename)
const migration = requireFromHere('../../../migrations/20261207_120000_refuse_events_of_vanished_authors.js')

const run = async (direction: 'up' | 'down'): Promise<string[]> => {
  const statements: string[] = []
  await migration[direction]({ raw: async (sql: string) => void statements.push(sql.replace(/\s+/g, ' ').trim()) })
  return statements
}

describe('migrations/20261207_120000_refuse_events_of_vanished_authors', () => {
  it('refuses an insert from a vanished author, and always locks the row of the author while it checks', async () => {
    const [fn] = await run('up')

    // FOR SHARE has to apply whatever the flag is, or a flag change would not wait for an insert in flight.
    expect(fn).to.contain('SELECT is_vanished INTO author_vanished FROM users WHERE pubkey = NEW.event_pubkey FOR SHARE')
    expect(fn).not.to.match(/is_vanished\s+FOR SHARE/i)
    expect(fn).to.contain('IF author_vanished IS TRUE THEN RETURN NULL')
  })

  it('lets the request to vanish itself through', async () => {
    const [fn] = await run('up')

    expect(fn).to.match(/IF NEW\.event_kind = 62 THEN RETURN NEW/)
  })

  it('runs before every row inserted into events', async () => {
    const [, trigger] = await run('up')

    expect(trigger).to.contain('CREATE TRIGGER refuse_event_of_vanished_author BEFORE INSERT ON events FOR EACH ROW')
  })

  it('drops the trigger and then the function', async () => {
    const [trigger, fn] = await run('down')

    expect(trigger).to.equal('DROP TRIGGER IF EXISTS refuse_event_of_vanished_author ON events')
    expect(fn).to.equal('DROP FUNCTION IF EXISTS refuse_event_of_vanished_author()')
  })
})
