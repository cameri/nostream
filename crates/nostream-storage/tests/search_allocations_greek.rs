//! Allocation regression check for the whole-text casing path of [`SearchQuery::verdict`]: a
//! body carrying Greek capital sigma takes the context-sensitive lowercasing path, kept in its
//! own integration test binary so the process-wide allocator counter observes only this test
//! (#1557).

#![cfg(feature = "lmdb")]

use std::alloc::System;

use nostream_storage::lmdb::{SearchQuery, search_terms};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn verdict_allocates_once_per_query_for_greek_bodies() {
    // Bodies carrying a Greek capital sigma take the whole-text casing path; the final-sigma
    // rule writes into the reusable buffer instead of a fresh String per body (#1557). All the
    // bodies have the same length so the warmed buffer covers every row.
    let query = SearchQuery::new(search_terms("ος bitcoin"));
    let bodies: Vec<String> = (0..100)
        .map(|index| {
            if index % 2 == 0 {
                format!("ΟΣ bitcoin note {index:04} alpha beta gamma delta epsilon lightning")
            } else {
                format!("ΟΣ bitcoin note {index:04} alpha beta gamma delta epsilon otherword")
            }
        })
        .collect();

    assert_eq!(query.verdict(&bodies[0]), Some(2));

    let region_10 = Region::new(GLOBAL);
    for body in &bodies[..10] {
        let _ = query.verdict(body);
    }
    let allocs_10 = region_10.change().allocations;

    let region_100 = Region::new(GLOBAL);
    for body in &bodies {
        let _ = query.verdict(body);
    }
    let allocs_100 = region_100.change().allocations;

    assert_eq!(allocs_10, 0, "10 Greek rows should not allocate per row");
    assert_eq!(
        allocs_100, allocs_10,
        "Greek allocation count must not grow with row count"
    );
}
