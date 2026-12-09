/**
 * Rows written before `reserveBudget` preserved the greatest `period_end` may
 * have been shortened when a later reservation used a shorter period for the
 * same (scope, period_start).
 *
 * Every reservation records its window on the invoice. Group those windows once
 * per counter, then restore the longest end ever recorded. There is no assumed
 * maximum period: a 730-day window is restored even if a later 365-day one
 * reused the same start. Rows without invoice history are left unchanged.
 */

exports.up = async function (knex) {
  await knex.raw(`
    WITH recorded AS (
      SELECT
        'peer:' || encode(peer_pubkey, 'hex') AS scope,
        budget_period_start AS period_start,
        MAX(budget_period_end) AS period_end
      FROM peering_invoices
      WHERE budget_period_start IS NOT NULL
        AND budget_period_end IS NOT NULL
      GROUP BY peer_pubkey, budget_period_start

      UNION ALL

      SELECT
        'global' AS scope,
        global_budget_period_start AS period_start,
        MAX(global_budget_period_end) AS period_end
      FROM peering_invoices
      WHERE global_budget_period_start IS NOT NULL
        AND global_budget_period_end IS NOT NULL
      GROUP BY global_budget_period_start
    )
    UPDATE peering_budgets b
    SET period_end = GREATEST(b.period_end, recorded.period_end)
    FROM recorded
    WHERE b.scope = recorded.scope
      AND b.period_start = recorded.period_start
      AND recorded.period_end > b.period_end
  `)
}

exports.down = async function () {
  // The previous end values cannot be reconstructed; the repair is one-way.
}
