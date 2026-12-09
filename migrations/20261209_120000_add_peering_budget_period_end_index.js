/**
 * Retention deletes old budget windows by `period_end`, so an active window
 * with a long period is never pruned. CREATE INDEX CONCURRENTLY cannot run
 * inside a transaction, so this migration opts out of Knex's wrapper.
 */

exports.config = { transaction: false }

const INDEX_NAME = 'peering_budgets_period_end_idx'

const dropInvalidIndex = async (knex) => {
  const result = await knex.raw(
    `
      SELECT 1
      FROM pg_index
      WHERE indexrelid = to_regclass(?)
        AND NOT indisvalid
    `,
    [INDEX_NAME],
  )

  if (result.rows.length > 0) {
    await knex.raw('DROP INDEX CONCURRENTLY IF EXISTS ??', [INDEX_NAME])
  }
}

exports.up = async function (knex) {
  await dropInvalidIndex(knex)
  await knex.raw(`CREATE INDEX CONCURRENTLY IF NOT EXISTS ${INDEX_NAME} ON peering_budgets (period_end)`)
}

exports.down = async function (knex) {
  await knex.raw('DROP INDEX CONCURRENTLY IF EXISTS ??', [INDEX_NAME])
}
