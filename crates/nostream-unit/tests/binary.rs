//! The shipped binary, not just the library: a `main` that returned success for
//! every failure would pass every test that calls `check` directly.
//!
//! `CARGO_BIN_EXE_unit-check` is the path cargo built for this test run.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn check(name: &str) -> Output {
    let directory = fixture(name);

    Command::new(env!("CARGO_BIN_EXE_unit-check"))
        .arg("check")
        .arg(directory.join("unit.toml"))
        .arg("--test-list")
        .arg(format!("fixture={}", directory.join("tests.txt").display()))
        .arg("--source")
        .arg(directory.join("src/m.rs"))
        .arg("--preview")
        .arg(directory.join("preview.yml"))
        .output()
        .expect("run unit-check")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn the_binary_exits_one_for_a_story_without_a_test() {
    let output = check("story_without_test");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("story \"a_story_with_no_test\""),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_binary_exits_one_for_an_undeclared_capability() {
    let output = check("undeclared_capability");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("capability \"egress\" is used but not declared"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_binary_exits_one_for_a_hand_edited_preview() {
    let output = check("hand_edited_preview");

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("preview fragment is out of date"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn the_binary_exits_one_for_a_forbidden_path_call() {
    let output = check("forbidden_call");
    let stderr = stderr(&output);

    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr.contains("forbidden path \"nostream_config::validate_document\""),
        "{stderr}"
    );
    assert!(stderr.contains("m.rs:2"), "{stderr}");
    assert!(
        stderr.contains("use nostream_config::validate_document_and_fit"),
        "{stderr}"
    );
}

#[test]
fn the_binary_exits_zero_and_prints_the_green_line() {
    let output = check("green");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout.starts_with("unit \"fixture-green\": ok"), "{stdout}");
}
