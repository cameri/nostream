//! Run with `cargo kani -p nostream-kinds`. The expected bounds and the SQL
//! predicate are specified independently of the production code.

use super::{Class, classify, supersedes};

/// A single class makes the families disjoint. Check both directions for
/// every family so dropping kind 41 or including 6000 in DVM fails.
#[kani::proof]
fn kind_families_match_the_capture() {
    let kind: u64 = kani::any();
    let class = classify(kind);

    assert_eq!(
        class == Class::Replaceable,
        matches!(kind, 0 | 3 | 41) || (10_000..20_000).contains(&kind)
    );
    assert_eq!(class == Class::Ephemeral, (20_000..30_000).contains(&kind));
    assert_eq!(
        class == Class::ParameterizedReplaceable,
        (30_000..40_000).contains(&kind)
    );
    assert_eq!(
        class == Class::DvmJobRequest,
        (5_000..6_000).contains(&kind)
    );
}

/// The signed storage path must cover exactly the PostgreSQL conflict
/// target. Dropping parameterized events from the index or including
/// ephemeral events breaks this even if the wire classification is right.
#[kani::proof]
fn storage_matches_the_conflict_target() {
    let kind: i32 = kani::any();
    let class = classify(kind);
    let parameterized = (30_000..40_000).contains(&kind);
    let replaceable = matches!(kind, 0 | 3 | 41) || (10_000..20_000).contains(&kind);

    assert_eq!(class.has_replacement_key(), replaceable || parameterized);
    assert_eq!(class == Class::ParameterizedReplaceable, parameterized);
    if kind < 0 {
        assert_eq!(class, Class::Other);
    } else {
        assert_eq!(class, classify(kind as u64));
    }
}

/// A tie must lose in both directions. Using `<=` for the ID breaks
/// irreflexivity. Distinct pairs must have exactly one winner, including
/// equal IDs with different timestamps. Allow 32 bytes plus the loop exit.
#[kani::proof]
#[kani::unwind(33)]
fn distinct_replacements_have_exactly_one_winner() {
    let a: (i64, [u8; 32]) = kani::any();
    let b: (i64, [u8; 32]) = kani::any();

    assert!(!supersedes(a.0, &a.1, a.0, &a.1));
    let ab = supersedes(a.0, &a.1, b.0, &b.1);
    let ba = supersedes(b.0, &b.1, a.0, &a.1);
    assert!(!(ab && ba));
    assert_eq!(ab || ba, a != b);
}

/// Restate the SQL WHERE from the stored row's side. Reversing the ID
/// comparison still gives a strict order but fails this check. Allow all
/// 32 bytes of each ID comparison plus the loop exit.
#[kani::proof]
#[kani::unwind(33)]
fn replacement_matches_sql() {
    let stored_at: i64 = kani::any();
    let stored_id: [u8; 32] = kani::any();
    let incoming_at: i64 = kani::any();
    let incoming_id: [u8; 32] = kani::any();

    let sql = stored_at < incoming_at || (stored_at == incoming_at && stored_id > incoming_id);
    assert_eq!(
        supersedes(incoming_at, &incoming_id, stored_at, &stored_id),
        sql
    );
}
