/**
 * Rows written before `reserveBudget` preserved the greatest `period_end` may
 * have been shortened when a later reservation used a shorter period for the
 * same (scope, period_start).
 *
 * Every reservation also records its window on the invoice. Recover the longest
 * end ever recorded for that counter from those invoice windows, so a multi-year
 * budget is not mistaken for a one-year one. Rows with no invoice history keep
 * their stored end.
 */

exports.up = async function (knex) {
  await knex.raw(`
    UPDATE peering_budgets b
    SET period_end = GREATEST(
      b.period_end,
      COALESCE((
        SELECT MAX(
          CASE
            WHEN b.scope = 'global' THEN i.global_budget_period_end
            ELSE i.budget_period_end
          END
        )
        FROM peering_invoices i
        WHERE (
          b.scope = 'global'
          AND i.global_budget_period_start = b.period_start
        ) OR (
          b.scope <> 'global'
          AND b.scope = 'peer:' || encode(i.peer_pubkey, 'hex')
          AND i.budget_period_start = b.period_start
        )
      ), b.period_end)
    )
  `)
}

exports.down = async function () {
  // The previous end values cannot be reconstructed; the repair is one-way.
}
