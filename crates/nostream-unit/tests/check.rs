//! The three negative cases the plan requires, each asserting its own reason,
//! plus the passing case and the check order.
//!
//! These fixtures are compiled by nothing: `unit-check` reads them as data, which
//! is the point — the checker is tested without building a real crate.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nostream_unit::{Failure, Report, Unit, check, load_unit, read_test_list};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(name: &str) -> Result<Report, Failure> {
    run_with_source(name, &fixture(name).join("src/m.rs"))
}

fn run_with_source(name: &str, source: &Path) -> Result<Report, Failure> {
    let directory = fixture(name);
    let unit = load_unit(&directory.join("unit.toml"))?;
    run_with_unit(&directory, &unit, source)
}

fn run_with_unit(directory: &Path, unit: &Unit, source: &Path) -> Result<Report, Failure> {
    let lists = BTreeMap::from([(
        "fixture".to_owned(),
        read_test_list(&directory.join("tests.txt"))?,
    )]);

    check(
        unit,
        &directory.join("unit.toml"),
        &lists,
        source,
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

#[test]
fn a_forbidden_path_call_fails_naming_the_file_and_the_line() {
    let message = reason("forbidden_call");

    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("nostream_config::validate_document(merged, defaults)"),
        "{message}"
    );
    assert!(
        message.contains("use nostream_config::validate_document_and_fit"),
        "{message}"
    );

    // The rule is the path expression, not a call: a bare reference is an occurrence.
    let message = reason("forbidden_reference");
    assert!(message.contains("m.rs:2"), "{message}");

    // A path split across two lines is one occurrence, reported on the line it starts.
    let message = reason("split_call");
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("nostream_config::"),
        "the reported line is the one the match starts on: {message}"
    );
}

#[test]
fn a_forbidden_import_fails_naming_the_file_and_the_line() {
    let message = reason("forbidden_import");
    assert!(message.contains("m.rs:1"), "{message}");
    assert!(
        message.contains("use nostream_config::validate_document"),
        "{message}"
    );

    let message = reason("forbidden_group_import");
    assert!(message.contains("m.rs:1"), "{message}");
    assert!(
        message.contains("use nostream_config::{merge, validate_document}"),
        "{message}"
    );
}

#[test]
fn a_commented_or_quoted_forbidden_path_neither_fails_nor_satisfies_the_declaration() {
    let report = run("commented_path").expect("a comment or a string is not an occurrence");

    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_permitted_path_that_shares_the_forbidden_prefix_passes() {
    let report = run("permitted_prefix").expect("the composition is not the walk");

    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_forbidden_path_that_a_longer_identifier_continues_is_not_matched() {
    let report = run("longer_identifier").expect("a longer identifier is not the path");

    assert_eq!(report.denials, 1);
}

#[test]
fn a_denied_call_reports_before_a_stale_preview() {
    let message = reason("denied_stale_preview");

    assert!(message.contains("forbidden path"), "{message}");
    assert!(
        !message.contains("preview fragment is out of date"),
        "the deny check runs before the preview comparison: {message}"
    );
}

#[test]
fn a_walk_call_through_the_validate_module_fails_when_the_module_is_denied() {
    // The function entry alone does not see `nostream_config::validate::validate_document`:
    // the segment after the crate is `validate`, not `validate_document`, so a walk call
    // spelled through the module passes a declaration that denies only the function. That is
    // why the admin declaration denies both names.
    let report =
        run("walk_module_undeclared").expect("the function entry does not cover the module path");
    assert_eq!(report.denials, 1);

    let message = reason("walk_module_call");
    assert!(
        message.contains("forbidden path \"nostream_config::validate\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("nostream_config::validate::validate_document"),
        "{message}"
    );
}

#[test]
fn a_grouped_import_of_an_internal_rooted_path_fails_the_deny_rule() {
    // The import scan drops a path rooted at `crate`, `self`, `super`, `std`, `core` or
    // `alloc` for the capability comparison; the deny scan keeps it, because a prohibition
    // is over a path expression wherever it is rooted.
    let message = reason("internal_group");
    assert!(
        message.contains("forbidden path \"std::fs::write\""),
        "{message}"
    );
    assert!(message.contains("m.rs:1"), "{message}");
    assert!(message.contains("use std::{fs::write}"), "{message}");

    // The same source against a neighbouring deny path still passes: an entry matches one
    // path, not any path.
    let report = run("internal_group_permitted").expect("a different path is not the denied one");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_denied_item_is_imported_by_its_parent_glob_or_named_through_its_module() {
    let source = Path::new(env!("CARGO_TARGET_TMPDIR")).join("denied_write.rs");
    for (code, line) in [
        ("use std::fs::*;\nfn f() { write(p, b); }", 1),
        ("use std::{fs::{read, *}};", 1),
        ("use::std::fs::*;", 1),
        ("use ::std::fs as disk;\nfn f() { disk::write(p, b); }", 2),
        ("use std::fs as core;\nuse {::core::fmt, core::write};", 2),
        (
            "use std::fs;\nfn f() { ignore!(mod fs); fs::write(p, b); }",
            2,
        ),
        (
            "use std::fs;\nfn f() { ignore![use other::fs;]; fs::write(p, b); }",
            2,
        ),
        ("fn f() { ignore!(use std::fs; fs::write(p, b)); }", 1),
        ("use{std::fs as disk};\nuse disk::*;", 2),
        ("use std::fs;\nuse self::fs::*;", 2),
        ("use std::fs as disk;\nmod child { use super::disk::*; }", 2),
        (
            "use std::fs;\nmod child { fn f() { crate::fs::write(p, b); } }",
            2,
        ),
        (
            "use std::fs;\nfn f() { use other::fs; self::fs::write(p, b); }",
            2,
        ),
        (
            "use std::fs;\nmod a { mod b { use super::super::fs::write; } }",
            2,
        ),
        ("fn f() { use std::{fs::write}; }", 1),
        ("use std::fs::r#write;", 1),
        ("use std::fs;\nfn f() { fs::write(p, b); }", 2),
        (
            "use std::fs as Disk;\ntrait T { type Disk; fn f() { let _ = Disk::write(\"p\", b\"\"); } }",
            2,
        ),
        (
            "use std::fs as Disk; trait T { type Disk; fn f(); }\nimpl T for () { type Disk = (); fn f() { let _ = Disk::write(\"p\", b\"\"); } }",
            2,
        ),
        (
            "use std::fs as Disk;\nimpl T for S<{ 1 + 1 }> { type Disk = (); fn f() { Disk::write(p, b); } }",
            2,
        ),
        (
            "use std::fs as Disk; fn f<Disk: Writer>() { Disk::write(); }\nfn g() { Disk::write(p, b); }",
            2,
        ),
        ("use std::fs as disk;\nfn f() { let w = disk::r#write; }", 2),
        ("use std::fs as disk;\nuse disk::write as disk;", 2),
        (
            "fn f() { use disk::write as disk;\nuse std::fs as disk; }",
            1,
        ),
        (
            "use std::fs as disk; fn f() { use core::write as disk;\nlet _ = disk::write(\"p\", b\"\"); }",
            2,
        ),
        (
            "use std::fs as disk; use core as c; fn f() { use c::write as disk;\nlet _ = disk::write(\"p\", b\"\"); }",
            2,
        ),
        (
            "use std::fs as disk; fn f() { use ::core::write as core; use core::write as disk;\nlet _ = disk::write(\"p\", b\"\"); }",
            2,
        ),
        (
            "use std::fs as disk; fn f() { use core::write as disk; use core::write as core;\nlet _ = disk::write(\"p\", b\"\"); }",
            2,
        ),
        (
            "#[cfg(unix)] use std::fs as disk; #[cfg(not(unix))] use std::fmt as disk;\nuse disk::write;",
            2,
        ),
        (
            "#[cfg(unix)] use std::fmt as disk; #[cfg(not(unix))] use std::fs as disk;\nuse disk::write;",
            2,
        ),
        (
            "use std::fs as disk; fn f() { use std::fmt::write as disk;\nlet _ = disk::write(\"p\", b\"\"); }",
            2,
        ),
        (
            "use std::fs as Disk; type X<Disk: Source> = Disk::write;\nfn f() { Disk::write(p, b); }",
            2,
        ),
        ("use std::fs::{self as disk};\nuse disk::write;", 2),
        (
            "use std as s; use s::fs;\nfn f() { fs ::\n write(p, b); }",
            2,
        ),
        ("mod inner { use std::fs; fn f() { fs::write(p, b); } }", 1),
        ("fn f() { let w = fs::write; use std::fs; }", 1),
    ] {
        std::fs::write(&source, code).expect("write the scratch source");
        let Err(Failure::Check(message)) = run_with_source("internal_group", &source) else {
            panic!("expected a denied write in {code}");
        };
        assert!(
            message.contains("forbidden path \"std::fs::write\""),
            "{message}"
        );
        assert!(
            message.contains(&format!("denied_write.rs:{line}:")),
            "{message}"
        );
        assert!(message.contains("write through the store"), "{message}");
    }

    for code in [
        "use std::fs; fn f() { fs::read(p); }",
        "use std::fs::{self}; fn f() { fs::write_all(); }",
        "use std::{io::*, fs::read};",
        "use std::*;",
        "use std::fs as disk; fn f() { fs::write(); }",
        "use std::fs as _; fn f() { fs::write(); }",
        "use std::fs as core; fn f() { ::core::write!(&mut s, \"ok\"); }",
        "use std::fs as core; use ::core::{write, fmt};",
        "use std::fs as core; use ::core as c; use c::write;",
        "use std::fmt as fs; fn f() { ignore!(use std::fs;); let _ = fs::write; }",
        "use a as b; use b as a; fn f() { a::write(); }",
        "fn f() { use std::fs; } fn g() { fs::write(); }",
        "use std::fs; mod other { fn f() { fs::write(); } }",
        "use std::fs; fn f() { use other::fs; fs::write(); }",
        "use std::fs as Disk; fn f() { struct Disk; impl Disk { fn write() {} } Disk::write(); }",
        "use std::fs as disk; fn f() { mod disk { pub fn write() {} } disk::write(); }",
        "use std::fs as Disk; fn f() { Disk::write(); type Disk = Local; }",
        "use std::fs as Disk; fn f(_: impl Clone) { type Disk = Local; Disk::write(); }",
        "use std::fs as Disk; trait T { type Disk; fn f() { type Disk = Local; Disk::write(); } }",
        "use std::fs as Disk; impl S<{ type Disk = Local; Disk::write() }> {}",
        "use std::fs as Disk; fn f<Disk: Writer>() -> ! { Disk::write(); loop {} }",
        "use std::fs as Disk; impl<Disk: Writer> S<Disk> { fn f() { Disk::write(); } }",
        "use std::fs as Disk; fn f<Disk: Source>(_: Disk::write) where Disk::write: Copy {}",
        "use std::fs as Disk; struct S<Disk: Source>(Disk::write);",
        "use std::fs as Disk; trait T { fn f<Disk: Source>(_: Disk::write); }",
        "use std::fs as disk; fn f() { use std::fmt as disk; let _ = disk::write; }",
        "use std::fmt as disk; use disk::write as disk;",
        "#[cfg(unix)] use std::fmt as disk; #[cfg(not(unix))] use core::fmt as disk; use disk::write;",
        "fn f() { use std::fs; self::fs::write(); }",
        "use std::fs; mod child { use self::fs::*; mod fs {} }",
        "use std::fs; // fs::write()\nconst S: &str = \"use std::fs::*;\";",
    ] {
        std::fs::write(&source, code).expect("write the scratch source");
        run_with_source("internal_group", &source)
            .unwrap_or_else(|error| panic!("{code}: {error}"));
    }
}

#[test]
fn the_resolved_crate_decides_whether_an_import_names_a_module() {
    let source = Path::new(env!("CARGO_TARGET_TMPDIR")).join("aliased_env.rs");
    let directory = fixture("internal_group");
    let mut unit = load_unit(&directory.join("unit.toml")).expect("fixture");
    unit.deny[0].path = "std::env::var".to_owned();
    std::fs::write(
        &source,
        "use std as core; use core::env; fn f() { let _ = env::var(\"HOME\"); }",
    )
    .expect("write the scratch source");
    let Err(Failure::Check(message)) = run_with_unit(&directory, &unit, &source) else {
        panic!("the alias names std::env, not the core::env macro");
    };
    assert!(
        message.contains("forbidden path \"std::env::var\""),
        "{message}"
    );
}

#[test]
fn a_use_split_after_the_keyword_is_still_one_statement() {
    // `use` and its tree on separate lines is valid Rust; the reader joins the
    // continuation, so the import is seen like the joined form.
    let message = reason("split_use");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:1"), "{message}");

    let report = run("split_use_permitted").expect("a permitted split import is not the walk");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_unicode_identifier_is_not_the_path_it_extends() {
    // `targeté` is one identifier, not `target` followed by a boundary; the delimiter
    // test and the import parser use the same predicate.
    let report = run("unicode_identifier_permitted").expect("targeté is not target");
    assert_eq!(report.denials, 1);

    let message = reason("unicode_identifier");
    assert!(
        message.contains("forbidden path \"crate::foo::target\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
}

#[test]
fn a_use_separated_by_any_whitespace_is_still_one_statement() {
    // A tab between the keyword and its tree is valid Rust; the statement start
    // accepts any whitespace, as the expression scan does around `::`.
    let message = reason("tab_use");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:1"), "{message}");

    let report = run("tab_use_permitted").expect("a permitted tabbed import is not the walk");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_split_use_behind_a_visibility_is_still_one_statement() {
    let message = reason("split_visibility_use");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:1"), "{message}");

    let report = run("split_visibility_permitted")
        .expect("a permitted split behind a visibility is not the walk");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

/// Every spelling of the visibility grammar, each with the tree inline and on the
/// next line: an optional `pub`, an optional parenthesised restriction, any
/// whitespace between the parts including a newline inside the restriction, then
/// `use`. Each row is run twice — the denied path and a permitted neighbour — so a
/// rule that widens into matching anything fails its own pair. The three
/// placements below put the statement off the file's first token.
const STATEMENT_FORMS: [(&str, &str); 24] = [
    ("use_below", "use\n"),
    ("use_tab", "use\t"),
    ("pub_use_inline", "pub use "),
    ("pub_use_below", "pub use\n"),
    ("pub_crate_inline", "pub(crate) use "),
    ("pub_crate_below", "pub(crate) use\n"),
    ("pub_space_crate_inline", "pub (crate) use "),
    ("pub_space_crate_below", "pub (crate) use\n"),
    ("pub_in_use_inline", "pub(in crate::m) use "),
    ("pub_in_use_below", "pub(in crate::m) use\n"),
    ("pub_in_tight_inline", "pub(in crate::m)use "),
    ("pub_in_tight_below", "pub(in crate::m)use\n"),
    ("pub_in_tab_inline", "pub(in crate::m)\tuse "),
    ("pub_in_tab_below", "pub(in crate::m)\tuse\n"),
    ("pub_restriction_line_inline", "pub\n(crate) use "),
    ("pub_restriction_line_below", "pub\n(crate) use\n"),
    ("pub_restriction_below_inline", "pub\n(crate)\nuse "),
    ("pub_restriction_below_below", "pub\n(crate)\nuse\n"),
    ("pub_paren_break_inline", "pub(\ncrate) use "),
    ("pub_paren_break_below", "pub(\ncrate) use\n"),
    ("pub_paren_span_inline", "pub(\ncrate\n) use "),
    ("pub_paren_span_below", "pub(\ncrate\n) use\n"),
    ("pub_in_span_inline", "pub(in\ncrate::m) use "),
    ("pub_in_span_below", "pub(in\ncrate::m) use\n"),
];

/// Statements placed off the file's first token: after a program item, so the
/// `pub` boundary conjunct is evaluated instead of short-circuited at index 0;
/// behind an attribute; and inside a block, which the line-start scan missed.
/// Each row is `(label, before, spelling, after, line)` where `line` is the line
/// the visibility starts on.
const STATEMENT_PLACEMENTS: [(&str, &str, &str, &str, usize); 3] = [
    (
        "after_statement",
        "pub(crate) struct S;\n",
        "pub\n(crate) use ",
        "\n\npub fn s() {}\n",
        2,
    ),
    (
        "attribute_inline",
        "",
        "#[allow(unused_imports)] use ",
        "\n\npub fn s() {}\n",
        1,
    ),
    ("block_scoped", "pub fn s() { ", "use ", " }\n", 1),
];

#[test]
fn every_visibility_spelling_is_read_in_both_tree_positions() {
    // The fixture's declaration is fixed; only the source varies, written under
    // Cargo's per-target scratch directory so the row table is the whole matrix.
    // Every row is reported, not just the first, so one run names each spelling a
    // predicate misses.
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("statement_forms");
    let mut failures = Vec::new();

    for (label, opening) in STATEMENT_FORMS {
        check_statement_row(
            &scratch,
            label,
            "",
            opening,
            "\n\npub fn s() {}\n",
            1,
            &mut failures,
        );
    }

    for (label, before, spelling, after, line) in STATEMENT_PLACEMENTS {
        check_statement_row(
            &scratch,
            label,
            before,
            spelling,
            after,
            line,
            &mut failures,
        );
    }

    assert!(failures.is_empty(), "{failures:#?}");
}

/// Runs one `(denied, permitted)` pair of a matrix row and records each side that
/// does not answer as the grammar says: the denied path fails naming `m.rs:{line}`,
/// the permitted neighbour passes with one deny entry and no warning.
fn check_statement_row(
    scratch: &Path,
    label: &str,
    before: &str,
    spelling: &str,
    after: &str,
    line: usize,
    failures: &mut Vec<String>,
) {
    for (side, item) in [("denied", "validate_document"), ("permitted", "merge")] {
        let source = scratch.join(label).join(side).join("m.rs");
        std::fs::create_dir_all(source.parent().expect("a scratch parent"))
            .expect("a scratch directory");
        std::fs::write(
            &source,
            format!("{before}{spelling}nostream_config::{{{item}}};{after}"),
        )
        .expect("the scratch source");

        match (run_with_source("statement_forms", &source), side) {
            (Err(Failure::Check(message)), "denied")
                if message.contains("forbidden path \"nostream_config::validate_document\"")
                    && message.contains(&format!("m.rs:{line}")) => {}
            (Ok(report), "permitted") if report.denials == 1 && report.warnings.is_empty() => {}
            (other, _) => failures.push(format!("{label} {side}: {other:?}")),
        }
    }
}

#[test]
fn an_inert_use_token_does_not_swallow_the_next_statement() {
    // `noop! { use }` is one token tree, not an import: reading to the next `;` from it
    // swallowed the grouped import after it and the deny rule went silent.
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("swallow");

    let source = scratch.join("denied/m.rs");
    std::fs::create_dir_all(source.parent().expect("a scratch parent"))
        .expect("a scratch directory");
    std::fs::write(
        &source,
        "macro_rules! noop { () => {} }\n\nnoop! { use }\n\nuse nostream_config::{validate_document};\n",
    )
    .expect("the scratch source");

    let message = match run_with_source("statement_forms", &source) {
        Err(Failure::Check(message)) => message,
        other => panic!("expected a check failure, got {other:?}"),
    };
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:5"), "{message}");

    let permitted = scratch.join("permitted/m.rs");
    std::fs::create_dir_all(permitted.parent().expect("a scratch parent"))
        .expect("a scratch directory");
    std::fs::write(
        &permitted,
        "macro_rules! noop { () => {} }\n\nnoop! { use }\n\nuse nostream_config::{merge};\n",
    )
    .expect("the scratch source");

    let report = run_with_source("statement_forms", &permitted)
        .expect("a permitted import after an inert token is not the walk");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_fully_qualified_layer_path_with_no_import_fails_the_capability_check() {
    let message = reason("expression_capability");

    assert!(
        message.contains("capability \"db\" is used but not declared"),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("nostream_storage::repositories::NotificationDeliveryStatus::Success"),
        "{message}"
    );
    assert!(
        message.contains("declare \"nostream_storage\" under [capabilities].db"),
        "{message}"
    );

    let report = run("expression_capability_permitted")
        .expect("a declared expression capability is covered without an import");
    assert_eq!(report.capabilities, 1);
    assert_eq!(report.denials, 0);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_statement_position_or_same_line_grouped_use_fails_the_deny_rule() {
    let message = reason("statement_position_use");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("use nostream_config::{validate_document as walk}"),
        "{message}"
    );
    assert!(
        message.contains("use nostream_config::validate_document_and_fit"),
        "{message}"
    );

    let message = reason("group_after_statement");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("use nostream_config::{validate_document}"),
        "{message}"
    );

    let report = run("statement_position_permitted")
        .expect("the composition and merge stay permitted in statement position");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn an_extern_crate_alias_is_resolved_in_the_deny_scan() {
    let message = reason("extern_crate_alias");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:4"), "{message}");
    assert!(message.contains("nc::validate_document(1, 2)"), "{message}");
    assert!(
        message.contains("use nostream_config::validate_document_and_fit"),
        "{message}"
    );

    let report = run("extern_crate_alias_permitted")
        .expect("a permitted call through an extern crate alias passes");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn raw_identifier_spellings_fail_the_deny_rule() {
    let message = reason("raw_identifier");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(message.contains("r#validate_document"), "{message}");

    let message = reason("raw_validate_module");
    assert!(
        message.contains("forbidden path \"nostream_config::validate\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("r#validate::validate_document"),
        "{message}"
    );

    let report = run("raw_identifier_permitted")
        .expect("validate_document_and_fit stays permitted in raw spelling");
    assert_eq!(report.denials, 2);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_grouped_import_under_a_filtered_root_still_fails_the_deny_rule() {
    let message = reason("filtered_root_group");
    assert!(
        message.contains("forbidden path \"std::fs::write\""),
        "{message}"
    );
    assert!(message.contains("m.rs:1"), "{message}");
    assert!(message.contains("use std::{fs::write}"), "{message}");
    assert!(
        message.contains("write through the store, not a file"),
        "{message}"
    );

    let report = run("filtered_root_group_permitted")
        .expect("a grouped import under a filtered root still permits a neighbour");
    assert_eq!(report.denials, 1);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn a_grouped_import_under_an_item_level_capability_passes_without_widening() {
    let report = run("grouped_item_import")
        .expect("a grouped import covered by its item entry is a capability use");
    assert_eq!(report.capabilities, 1);
    assert_eq!(report.denials, 0);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);

    let message = reason("grouped_item_import_undeclared");
    assert!(
        message.contains("capability \"config\" is used but not declared"),
        "{message}"
    );
    assert!(
        message.contains("nostream_config::settings::Nip05Mode"),
        "{message}"
    );
    assert!(message.contains("imports"), "{message}");
}

#[test]
fn a_nested_extern_crate_alias_stays_in_its_scope() {
    let message = reason("nested_extern_alias");
    assert!(
        message.contains("forbidden path \"std::fs::write\""),
        "{message}"
    );
    assert!(message.contains("m.rs:6"), "{message}");
    assert!(
        message.contains("write through the store, not a file"),
        "{message}"
    );

    let message = reason("nested_extern_alias_shadow");
    assert!(
        message.contains("forbidden path \"nostream_config::validate_document\""),
        "{message}"
    );
    assert!(message.contains("m.rs:8"), "{message}");
    assert!(
        message.contains("use nostream_config::validate_document_and_fit"),
        "{message}"
    );
}

#[test]
fn a_large_source_scans_linearly() {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join("performance_scan");
    let source = scratch.join("m.rs");
    std::fs::create_dir_all(&scratch).expect("a scratch directory");

    let mut text = String::new();

    for index in 0..4000 {
        text.push_str(&format!(
            "pub fn f{index}() {{ let value{index} = {index}; }}\n"
        ));
    }

    std::fs::write(&source, text).expect("the scratch source");

    let started = Instant::now();
    let report =
        run_with_source("performance_scan", &source).expect("a large source is still valid");
    let elapsed = started.elapsed();

    assert_eq!(report.denials, 0);
    assert!(
        elapsed < Duration::from_secs(2),
        "scanning a large source took {elapsed:?}"
    );
}

#[test]
fn a_use_inside_macro_input_does_not_hide_later_code() {
    let message = reason("macro_input_use");
    assert!(
        message.contains("forbidden path \"std::fs::write\""),
        "{message}"
    );
    assert!(message.contains("m.rs:6"), "{message}");
    assert!(
        message.contains("write through the store, not a file"),
        "{message}"
    );

    let message = reason("macro_input_use_capability");
    assert!(
        message.contains("capability \"db\" is used but not declared"),
        "{message}"
    );
    assert!(message.contains("m.rs:6"), "{message}");
    assert!(
        message.contains("nostream_storage::repositories::DeliveryLogFilters::default"),
        "{message}"
    );
}

#[test]
fn a_raw_use_identifier_is_not_the_use_keyword() {
    let message = reason("raw_use_identifier");
    assert!(
        message.contains("forbidden path \"std::mem::size_of\""),
        "{message}"
    );
    assert!(message.contains("m.rs:2"), "{message}");
    assert!(
        message.contains("call size_of through the typed layout seam"),
        "{message}"
    );
}

#[test]
fn a_macro_use_tree_alias_still_expands_the_fixed_path() {
    let message = reason("macro_alias_use");
    assert!(
        message.contains("forbidden path \"std::fs::write\""),
        "{message}"
    );
    assert!(message.contains("m.rs:1"), "{message}");
    assert!(
        message.contains("use std::fs::{write as $name}"),
        "{message}"
    );
}

#[test]
fn a_nested_module_extern_alias_does_not_rewrite_inner_paths() {
    let message = reason("nested_module_extern_alias");
    assert!(
        message.contains("forbidden path \"std::fs::read\""),
        "{message}"
    );
    assert!(message.contains("m.rs:6"), "{message}");
    assert!(
        message.contains("read through the store, not a file"),
        "{message}"
    );
}

#[test]
fn a_macro_alias_in_a_grouped_import_does_not_invent_an_item() {
    let report = run("macro_alias_item").expect("a macro alias exports only the path it aliases");
    assert_eq!(report.capabilities, 1);
    assert_eq!(report.denials, 0);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

fn nested_use_tree(segments: &[&str]) -> String {
    let Some((head, rest)) = segments.split_first() else {
        return String::new();
    };
    if rest.is_empty() {
        (*head).to_owned()
    } else {
        format!("{head}::{{{}}}", nested_use_tree(rest))
    }
}

fn nested_local_modules(segments: &[&str], leaf: &str) -> String {
    let mut text = format!("pub fn {leaf}() {{}}");
    for segment in segments.iter().rev() {
        text = format!("pub mod {segment} {{ {text} }}");
    }
    text
}

fn generated_denials(segments: &[&str]) -> Vec<(String, usize)> {
    let len = segments.len();
    let joined = segments.join("::");
    let raw_joined = segments
        .iter()
        .map(|segment| format!("r#{segment}"))
        .collect::<Vec<_>>()
        .join("::");
    let mut cases = vec![
        (format!("fn f() {{ {joined}(); }}"), 1),
        (format!("fn f() {{\n    {joined}();\n}}"), 2),
        (format!("fn f() {{ ::{joined}(); }}"), 1),
        (format!("fn f() {{ {raw_joined}(); }}"), 1),
        (format!("use {joined};"), 1),
        (format!("use {raw_joined};"), 1),
        (format!("fn f() {{ use {joined}; }}"), 1),
        (format!("fn f() {{ ignore!(use {joined};); }}"), 1),
        (format!("use::{joined};"), 1),
        (format!("use {};", nested_use_tree(segments)), 1),
        (format!("use {joined} as denied;"), 1),
        (
            format!(
                "extern crate {} as ext;\nfn f() {{ ext::{}(); }}",
                segments[0],
                segments[1..].join("::")
            ),
            2,
        ),
    ];
    for split in 1..len {
        let prefix = segments[..split].join("::");
        let suffix = segments[split..].join("::");
        let alias = format!("m{split}");
        if split + 1 == len {
            cases.push((format!("use {prefix}::*;"), 1));
        } else {
            cases.push((format!("use {prefix}::*;\nfn f() {{ {suffix}(); }}"), 2));
            cases.push((
                format!("use {prefix}::*;\nfn f() {{ self::{suffix}(); }}"),
                2,
            ));
            cases.push((
                format!(
                    "use {prefix}::*;\nmod inner {{\n    fn f() {{ super::{suffix}(); }}\n}}"
                ),
                3,
            ));
            cases.push((
                format!(
                    "use {prefix}::*;\nmod inner {{\n    fn f() {{ crate::{suffix}(); }}\n}}"
                ),
                3,
            ));
        }
        cases.push((
            format!("use {prefix} as {alias};\nfn f() {{ {alias}::{suffix}(); }}"),
            2,
        ));
        let binder = segments[split - 1];
        cases.push((
            format!("use {prefix};\nfn f() {{ {binder}::{suffix}(); }}"),
            2,
        ));
        cases.push((
            format!("use {prefix}::{{self as {alias}}};\nfn f() {{ {alias}::{suffix}(); }}"),
            2,
        ));
        if split + 1 == len {
            cases.push((format!("use {prefix} as g{split};\nuse g{split}::*;"), 2));
        } else {
            cases.push((
                format!("use {prefix} as g{split};\nuse g{split}::*;\nfn f() {{ {suffix}(); }}"),
                3,
            ));
        }
        cases.push((
            format!(
                "#[cfg(unix)] use {prefix} as c{split};\n#[cfg(not(unix))] use {prefix} as c{split};\nfn f() {{ c{split}::{suffix}(); }}"
            ),
            3,
        ));
        if split >= 2 {
            let root = segments[0];
            let middle = segments[1..split].join("::");
            cases.push((
                format!("use {root} as r0;\nuse r0::{middle} as r1;\nfn f() {{ r1::{suffix}(); }}"),
                3,
            ));
        }
    }
    if len >= 3 {
        let root = segments[0];
        let first_tail = segments[1];
        let suffix = segments[1..].join("::");
        let tail_parent = segments[1..len - 1].join("::");
        let leaf = segments[len - 1];
        let after_first = segments[2..].join("::");
        cases.push((
            format!("use {root}::*;\nuse {first_tail} as disk;\nfn f() {{ disk::{after_first}(); }}"),
            3,
        ));
        cases.push((format!("use {root}::*;\nuse {suffix};"), 2));
        cases.push((
            format!(
                "use {root}::*;\nmod local {{ pub mod other {{ pub fn {leaf}() {{}} }} }}\nfn f() {{\n    use local::*;\n    {tail_parent}::{leaf}();\n}}"
            ),
            5,
        ));
    }
    cases
}

fn generated_permits(segments: &[&str]) -> Vec<String> {
    let len = segments.len();
    let parent = segments[..len - 1].join("::");
    let last_prefix = segments[len - 2];
    let allowed = format!("{parent}::allowed");
    let parent_tail = segments[1..len - 1].join("::");
    let allowed_tail = if parent_tail.is_empty() {
        "allowed".to_owned()
    } else {
        format!("{parent_tail}::allowed")
    };
    let mut cases = vec![
        format!("fn f() {{ {allowed}(); }}"),
        format!("use {parent};\nfn f() {{ {last_prefix}::allowed(); }}"),
        format!("use {parent} as permitted;\nfn f() {{ permitted::allowed(); }}"),
        format!("use {parent}::{{allowed}};\nfn f() {{ allowed(); }}"),
        format!(
            "extern crate {} as ext;\nfn f() {{ ext::{allowed_tail}(); }}",
            segments[0]
        ),
        format!(
            "use {parent} as shadowed;\nfn f() {{ mod shadowed {{ pub fn write() {{}} }} shadowed::write(); }}"
        ),
    ];
    for split in 1..len - 1 {
        let ancestor = segments[..split].join("::");
        let tail_parent = segments[split..len - 1].join("::");
        let first_tail = segments[split];
        cases.push(format!("use {ancestor}::*;"));
        cases.push(format!(
            "use {ancestor}::*;\nfn f() {{ {tail_parent}::allowed(); }}"
        ));
        cases.push(format!(
            "use {ancestor} as g{split};\nuse g{split}::*;\nfn f() {{ {tail_parent}::allowed(); }}"
        ));
        cases.push(format!(
            "use {ancestor}::*;\nfn f() {{ mod {first_tail} {{ pub fn item() {{}} }} {tail_parent}::allowed(); }}"
        ));
    }
    if len >= 3 {
        let root = segments[0];
        let first_tail = segments[1];
        let suffix = segments[1..].join("::");
        let leaf = segments[len - 1];
        let exports = nested_local_modules(&segments[1..len - 1], leaf);
        cases.push(format!(
            "use {root}::*;\nmod local {{ {exports} }}\nfn f() {{\n    use local::*;\n    {suffix}();\n}}"
        ));
        cases.push(format!(
            "use {root}::*;\nuse other::{first_tail};\nfn f() {{ self::{suffix}(); }}"
        ));
    }
    cases
}

#[test]
fn a_generated_matrix_of_forbidden_path_spellings_is_denied() {
    let directory = fixture("internal_group");
    let source = Path::new(env!("CARGO_TARGET_TMPDIR")).join("denied_matrix.rs");
    for segments in [
        &["acme", "write"][..],
        &["acme", "storage", "write"][..],
        &["acme", "storage", "record", "write"][..],
    ] {
        let path = segments.join("::");
        let mut unit = load_unit(&directory.join("unit.toml")).expect("the fixture unit parses");
        unit.deny[0].path = path.clone();

        for (code, line) in generated_denials(segments) {
            std::fs::write(&source, &code).expect("the generated denied source writes");
            let Err(Failure::Check(message)) = run_with_unit(&directory, &unit, &source) else {
                panic!("expected {path} to be denied in:\n{code}");
            };
            assert!(
                message.contains(&format!("forbidden path \"{path}\"")),
                "{code}: {message}"
            );
            assert!(
                message.contains(&format!("denied_matrix.rs:{line}:")),
                "{code}: {message}"
            );
        }

        for code in generated_permits(segments) {
            std::fs::write(&source, &code).expect("the generated permitted source writes");
            run_with_unit(&directory, &unit, &source)
                .unwrap_or_else(|error| panic!("expected permitted:\n{code}\n{error}"));
        }
    }
}
