import { Then, When, World } from '@cucumber/cucumber'
import { expect } from 'chai'
import { WebSocket } from 'ws'

import { getMasterDbClient } from '../../../../src/database/client'

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

/**
 * The abort storm behind #1243: every aborted read used to cost the worker a pooled connection,
 * and a pool of 2 (the integration stack's) is full after a couple of them. Aborts are spread
 * across two positions — a CLOSE sent straight after the REQ, and one sent a tick later — because
 * the connection was lost in different windows depending on how far the read had got.
 */
When(
  /^(\w+) opens and closes (\d+) subscriptions at once$/,
  async function (this: World<Record<string, any>>, name: string, count: string) {
    const ws = this.parameters.clients[name] as WebSocket
    const total = Number(count)

    for (let index = 0; index < total; index += 1) {
      const subscription = `abort-${index}`
      ws.send(JSON.stringify(['REQ', subscription, { kinds: [1] }]))
      if (index % 2 === 0) {
        ws.send(JSON.stringify(['CLOSE', subscription]))
      } else {
        await new Promise((resolve) => setImmediate(resolve))
        ws.send(JSON.stringify(['CLOSE', subscription]))
      }
    }

    // Give the aborted reads time to finish; a stranded connection stays stranded.
    await sleep(250)
  },
)

Then(/^no pooled database connection is in use$/, async function (this: World<Record<string, any>>) {
  const dbClient = getMasterDbClient()

  // The integration stack leaves READ_REPLICA_ENABLED unset, so the repository's read client
  // is this one and its pool is what a REQ's stored-events read runs on. A run that enables a
  // replica has to assert on that pool as well.
  const pool = (dbClient as any).client.pool
  expect(pool.numUsed()).to.equal(0)

  // And the pool still works: a stranded connection showed up as a query that never answered.
  const result: any = await dbClient.raw('SELECT 1 AS ok')
  expect(result.rows[0].ok).to.equal(1)
})

Then(/^no database backend is left active$/, async function (this: World<Record<string, any>>) {
  const dbClient = getMasterDbClient()

  const result: any = await dbClient.raw(
    `SELECT count(*)::int AS active
       FROM pg_stat_activity
      WHERE datname = current_database()
        AND pid <> pg_backend_pid()
        AND state = 'active'`,
  )

  expect(result.rows[0].active).to.equal(0)
})
