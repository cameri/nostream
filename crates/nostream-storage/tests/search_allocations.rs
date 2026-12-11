//! Allocation regression check for [`SearchQuery::verdict`], kept in its own integration test
//! binary so the process-wide [`stats_alloc::StatsAlloc`] counter observes only this test
//! without adding an `#[allow(unsafe_code)]` exception.

#![cfg(feature = "lmdb")]

use std::alloc::System;

use nostream_storage::lmdb::{SearchQuery, search_terms};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
fn verdict_allocates_once_per_query() {
    let query = SearchQuery::new(search_terms("bitcoin lightning"));
    let bodies: Vec<String> = (0..100)
        .map(|index| {
            if index % 2 == 0 {
                format!(
                    "Bitcoin note {index} alpha beta gamma delta epsilon zeta eta theta lightning network"
                )
            } else {
                format!(
                    "Other note {index} alpha beta gamma delta epsilon zeta eta theta bitcoininveniice"
                )
            }
        })
        .collect();

    // Warm one call so any pre-sized hit buffer growth doesn't skew row-count scaling.
    assert_eq!(query.verdict(&bodies[0]), Some(12));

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

    assert_eq!(allocs_10, 0, "10-row search should not allocate per row");
    assert_eq!(
        allocs_100, allocs_10,
        "allocation count must not grow with row count"
    );
}
