exports.up = async function (knex) {
  // The primary key already covers exact (scope, period_start) lookups. This
  // index lets retention delete old windows by period_start without scanning
  // the whole table.
  await knex.schema.alterTable('peering_budgets', (table) => {
    table.index(['period_start'], 'idx_peering_budgets_period_start')
  })
}

exports.down = async function (knex) {
  await knex.schema.alterTable('peering_budgets', (table) => {
    table.dropIndex(['period_start'], 'idx_peering_budgets_period_start')
  })
}
