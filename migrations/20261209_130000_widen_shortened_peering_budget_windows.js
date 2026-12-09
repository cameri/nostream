/**
 * Rows written before `reserveBudget` preserved the greatest `period_end` may
 * have been shortened when a later reservation used a shorter period for the
 * same (scope, period_start). Retention now deletes by `period_end`, so widen
 * those existing rows to at least one year from their start before pruning is
 * enabled. New reservations keep their exact period.
 *
 * One year covers the long annual period the settings validator accepts. The
 * repair is intentionally one-way; it is a data fix, not a schema change.
 */

exports.up = async function (knex) {
  await knex.raw(`
    UPDATE peering_budgets
    SET period_end = period_start + interval '1 year'
    WHERE period_end < period_start + interval '1 year'
  `)
}

exports.down = async function () {
  // The previous end values cannot be reconstructed; the repair is one-way.
}
