//! The three negative cases the plan requires, each asserting its own reason,
//! plus the passing case and the check order.
//!
//! These fixtures are compiled by nothing: `unit-check` reads them as data, which
//! is the point — the checker is tested without building a real crate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use nostream_unit::{Failure, Report, check, load_unit, read_test_list};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(name: &str) -> Result<Report, Failure> {
    let directory = fixture(name);
    let unit = load_unit(&directory.join("unit.toml"))?;
    let lists = BTreeMap::from([(
        "fixture".to_owned(),
        read_test_list(&directory.join("tests.txt"))?,
    )]);

    check(
        &unit,
        &directory.join("unit.toml"),
        &lists,
        &directory.join("src/m.rs"),
        &directory.join("preview.yml"),
    )
}

fn reason(name: &str) -> String {
    match run(name) {
        Err(Failure::Check(message)) => message,
        other => panic!("expected a check failure, got {other:?}"),
    }
}

#[test]
fn a_story_with_no_test_fails_naming_the_story_and_the_test() {
    let message = reason("story_without_test");

    assert!(
        message.contains("story \"a_story_with_no_test\""),
        "{message}"
    );
    assert!(
        message.contains("m::tests::a_test_nobody_wrote"),
        "{message}"
    );
    assert!(message.contains("does not list"), "{message}");
}

#[test]
fn a_capability_used_but_not_declared_fails_naming_the_import() {
    let message = reason("undeclared_capability");

    assert!(
        message.contains("capability \"egress\" is used but not declared"),
        "{message}"
    );
    assert!(message.contains("reqwest::dns"), "{message}");
    assert!(message.contains("[capabilities].egress"), "{message}");
}

#[test]
fn a_hand_edited_preview_fails_naming_the_line() {
    let message = reason("hand_edited_preview");

    assert!(
        message.contains("preview fragment is out of date"),
        "{message}"
    );
    assert!(message.contains("line 9"), "{message}");
    assert!(message.contains("http://proxy:3128"), "{message}");
    assert!(message.contains("NOSTREAM_CAP_REQWEST"), "{message}");
}

#[test]
fn the_first_failure_wins() {
    let message = reason("first_failure_wins");

    assert!(
        message.contains("story \"a_story_with_no_test\""),
        "{message}"
    );
    assert!(
        !message.contains("preview fragment"),
        "the check must stop at the story failure: {message}"
    );
    assert!(
        !message.contains("capability \"egress\""),
        "the check must stop at the story failure: {message}"
    );
}

#[test]
fn a_unit_that_agrees_passes_and_reports_what_it_checked() {
    let report = run("green").expect("the green fixture passes");

    assert_eq!(report.stories, 1);
    assert_eq!(report.tests, 1);
    assert_eq!(report.targets, 1);
    assert_eq!(report.capabilities, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let unit = load_unit(&fixture("green").join("unit.toml")).expect("the unit parses");
    let line = report.ok_line(&unit, &fixture("green").join("preview.yml"));

    assert!(line.starts_with("unit \"fixture-green\": ok"), "{line}");
}

#[test]
fn a_declared_capability_that_no_import_uses_warns_without_failing() {
    let report = run("unused_capability").expect("an unused capability is not a failure");

    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(
        report.warnings[0].contains("[capabilities].egress declares \"reqwest\""),
        "{:?}",
        report.warnings
    );
}

#[test]
fn a_test_list_that_is_not_cargo_output_is_refused() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/not-a-cargo-list.txt");

    match read_test_list(&path) {
        Err(Failure::Invalid(message)) => {
            assert!(
                message.contains("not a `cargo test -- --list` line"),
                "{message}"
            );
        }
        other => panic!("expected an invalid list, got {other:?}"),
    }
}

#[test]
fn a_nested_group_is_expanded_and_an_undeclared_capability_fails() {
    let message = reason("nested_group");

    assert!(
        message.contains("capability \"config\" is used but not declared"),
        "{message}"
    );
    assert!(
        message.contains("nostream_config::settings::Nip05Settings"),
        "{message}"
    );
}

#[test]
fn a_leading_group_is_expanded_and_an_undeclared_capability_fails() {
    let message = reason("leading_group");

    assert!(
        message.contains("capability \"egress\" is used but not declared"),
        "{message}"
    );
    assert!(message.contains("reqwest::Client"), "{message}");
}

#[test]
fn a_commented_or_quoted_import_neither_fails_nor_satisfies_a_declaration() {
    let report = run("commented_import").expect("a comment is not a capability use");

    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(
        report.warnings[0].contains("[capabilities].egress declares \"reqwest\""),
        "{:?}",
        report.warnings
    );
}
