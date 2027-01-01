//! End-to-end tests for the `config` subcommands.

// This integration-test target may unwrap: a failing assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use nostream_cli::commands::config;
use nostream_cli::config::resolve_paths;
use nostream_cli::env_file::Environment;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .canonicalize()
        .expect("the workspace root exists")
}

/// No `.env` layer, which is what these cases want: each one names its config directory or
/// reads the workspace's own.
fn no_env() -> Environment {
    Environment::empty()
}

#[test]
fn config_get_prints_the_relay_url() {
    let output =
        config::get(&workspace_root(), None, "info.relay_url", false, &no_env()).expect("get");
    assert_eq!(output.lines, ["wss://nostream.your-domain.com"]);
    assert_eq!(output.exit_code, 0);
}

#[test]
fn config_get_json_round_trips() {
    let output = config::get(&workspace_root(), None, "info.pubkey", true, &no_env()).expect("get");
    assert_eq!(output.lines, ["\"replace-with-your-pubkey-in-hex\""]);
}

#[test]
fn config_validate_reports_the_clean_document() {
    let output = config::validate(&workspace_root(), None, None, &no_env()).expect("validate");
    assert_eq!(output.lines, ["settings valid: 0 issues"]);
    assert_eq!(output.exit_code, 0);
}

#[test]
fn config_validate_accepts_empty_overrides_by_file_and_directory() {
    let root = workspace_root();
    for (name, contents) in [
        ("settings.yaml", ""),
        ("settings.yaml", "# Use the defaults\n"),
        ("settings.yaml", "null"),
        ("settings.yaml", "!tag\n"),
        ("settings.json", "null"),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(name);
        fs::write(&file, contents).expect("write");
        let by_dir = config::validate(&root, Some(dir.path()), None, &no_env()).expect("directory");
        let by_file = config::validate(&root, None, Some(&file), &no_env()).expect("file");
        assert_eq!(by_file, by_dir, "{name} with {contents:?}");
        assert_eq!(by_file.exit_code, 0);
        assert_eq!(by_file.lines, ["settings valid: 0 issues"]);
    }
}

#[test]
fn config_validate_reports_issues_from_the_config_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  rateLimiter:\n    strategy: random\n",
    )
    .expect("write");
    let output = config::validate(&workspace_root(), Some(directory.path()), None, &no_env())
        .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert!(output.lines[0].starts_with("limits.rateLimiter.strategy: "));
    assert_eq!(
        output.lines[1], "$: settings do not fit the typed schema",
        "the unknown strategy also defeats the typed parse (ADR 0032 D37)"
    );
    assert_eq!(
        output.lines.last().map(String::as_str),
        Some("settings invalid: 2 issues")
    );
}

#[test]
fn the_paths_resolver_honours_the_config_dir() {
    let directory = tempfile::tempdir().expect("tempdir");
    let paths = resolve_paths(&workspace_root(), Some(directory.path()), &no_env());
    assert_eq!(
        paths.default_settings_file,
        workspace_root().join("resources/default-settings.yaml")
    );
    assert_eq!(paths.config_base_dir, directory.path().to_path_buf());
}

#[test]
fn config_validate_refuses_a_zero_bound() {
    // The CLI door and `nostreamd --check` are the two read-only ways onto the same validator; a
    // zero is an issue on both, and the document that carries one is not blessed (#996, ADR 0008).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "network:\n  frameMemoryBudgetBytes: 0\nlimits:\n  connection:\n    maxConnectionsPerIp: 0\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines,
        [
            "network.frameMemoryBudgetBytes: frameMemoryBudgetBytes must be greater than 0",
            "limits.connection.maxConnectionsPerIp: maxConnectionsPerIp must be greater than 0",
            "settings invalid: 2 issues",
        ]
    );
}

#[test]
fn config_validate_refuses_an_over_ceiling_bound() {
    // Both keys one step over their own ceiling: two issues, one line each, and the invalid
    // verdict with no bound report spliced into it (#998, ADR 0009).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "network:\n  frameMemoryBudgetBytes: 1099511627777\nlimits:\n  connection:\n    maxConnectionsPerIp: 131073\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines,
        [
            "network.frameMemoryBudgetBytes: the file states 1099511627777; frameMemoryBudgetBytes must be at most 1099511627776",
            "limits.connection.maxConnectionsPerIp: the file states 131073; maxConnectionsPerIp must be at most 131072",
            "settings invalid: 2 issues",
        ]
    );
}

#[test]
fn config_validate_accepts_both_bounds_at_their_ceilings() {
    // The valid verdict is one line with no suffix: the ceiling is not a report any more, and an
    // at-ceiling document is the operator's, run as written (#998, ADR 0009).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "network:\n  frameMemoryBudgetBytes: 1099511627776\nlimits:\n  connection:\n    maxConnectionsPerIp: 131072\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 0);
    assert_eq!(output.lines, ["settings valid: 0 issues"]);
}

#[test]
fn config_validate_reports_a_ceiling_and_a_schema_fault_together() {
    // A rejected document is still the operator's: `load`'s issue list is what this door prints,
    // so the schema fault and the ceiling both appear, in the validator's order (#998, ADR 0009).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "network:\n  frameMemoryBudgetBytes: 1099511627777\nlimits:\n  rateLimiter:\n    strategy: random\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines,
        [
            "limits.rateLimiter.strategy: strategy must be ewma or sliding_window",
            "network.frameMemoryBudgetBytes: the file states 1099511627777; frameMemoryBudgetBytes must be at most 1099511627776",
            "$: settings do not fit the typed schema",
            "settings invalid: 3 issues",
        ]
    );
}

#[test]
fn config_validate_reports_a_typed_fault_beside_a_walk_fault() {
    // The CLI door shares the composition `load` uses, so the walk's line and the typed line
    // both reach stdout and the verdict counts both (job 075, ADR 0032).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "admin:\n  notifications:\n    deliveryLogRetentionDays: 0\nnetwork:\n  maxPayloadSize: -1\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines,
        [
            "admin.notifications.deliveryLogRetentionDays: deliveryLogRetentionDays must be at least 1",
            "network.maxPayloadSize: must not be negative",
            "settings invalid: 2 issues",
        ]
    );
}

#[test]
fn config_validate_reports_a_zero_bound_and_a_retention_fault_together() {
    // The issue's original pair, on the CLI door: both bounds are walk rules, so both lines
    // print and the verdict counts two (#994, ADR 0032).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "network:\n  frameMemoryBudgetBytes: 0\nadmin:\n  notifications:\n    deliveryLogRetentionDays: 0\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines,
        [
            "network.frameMemoryBudgetBytes: frameMemoryBudgetBytes must be greater than 0",
            "admin.notifications.deliveryLogRetentionDays: deliveryLogRetentionDays must be at least 1",
            "settings invalid: 2 issues",
        ]
    );
}

#[test]
fn config_validate_refuses_a_value_the_typed_schema_cannot_hold() {
    // The walk-clean typed arm, on the CLI door: unchanged by the composition and pinned here
    // so a later filter cannot drop it (ADR 0032 D36).
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("settings.yaml");
    fs::write(
        &path,
        "limits:\n  event:\n    pow:\n      periodMs: 1000.5\n",
    )
    .expect("write");

    let output = config::validate(
        &workspace_root(),
        Some(directory.path()),
        Some(&path),
        &no_env(),
    )
    .expect("validate");
    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines,
        [
            "limits.event.pow.periodMs: must be a whole number",
            "settings invalid: 1 issues",
        ]
    );
}

/// An over-ceiling document is discarded by `load`, so the relay serves the shipped default:
/// `config get` prints that served value and names the file's in one further line (#1048).
#[test]
fn config_get_prints_the_served_default_over_a_discarded_document() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "network:\n  frameMemoryBudgetBytes: 1099511627777\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "network.frameMemoryBudgetBytes",
        false,
        &no_env(),
    )
    .expect("get");
    assert_eq!(
        output.lines,
        [
            "268435456",
            "note: the file states 1099511627777; the served settings are the shipped defaults",
        ]
    );
    assert_eq!(output.exit_code, 0);
}

/// The same discarded document under `--json`: one success line carrying both values, so the
/// envelope contract keeps a single JSON object on stdout (#1048).
#[test]
fn config_get_json_prints_both_values_over_a_discarded_document() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "network:\n  frameMemoryBudgetBytes: 1099511627777\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "network.frameMemoryBudgetBytes",
        true,
        &no_env(),
    )
    .expect("get");
    assert_eq!(
        output.lines,
        ["{\n  \"value\": 268435456,\n  \"file\": 1099511627777\n}"]
    );
    assert_eq!(output.exit_code, 0);
}

/// A discarded document still states most keys exactly as the shipped defaults do — through
/// the merge, an unstated key carries the default — so the note names only the path whose
/// value the substitution actually changed: an untouched key prints bare (#1048).
#[test]
fn config_get_stays_bare_for_an_untouched_key_in_a_discarded_document() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  connection:\n    maxConnectionsPerIp: 999999999\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "network.frameMemoryBudgetBytes",
        false,
        &no_env(),
    )
    .expect("get");
    assert_eq!(output.lines, ["268435456"]);
    assert_eq!(output.exit_code, 0);
}

/// An `f64` field spelled as a float that equals the integral default is the same value:
/// `serde_yaml` compares `Number` variants structurally, so `50.0` beside the served `50`
/// must not read as a change the substitution made. The unrelated discard keeps
/// `used_defaults` true, and the note stays off (#1048).
#[test]
fn config_get_stays_bare_for_a_float_spelling_of_the_integral_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  connection:\n    maxConnectionsPerIp: 999999999\n  event:\n    pow:\n      targetEventsPerSecond: 50.0\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "limits.event.pow.targetEventsPerSecond",
        false,
        &no_env(),
    )
    .expect("get");
    assert_eq!(output.lines, ["50"]);
    assert_eq!(output.exit_code, 0);
}

/// The same float spelling under `--json`: the scalar alone, not the `{value, file}` object —
/// `50.0` is the served `50` written differently, not a change (#1048).
#[test]
fn config_get_json_stays_a_scalar_for_a_float_spelling_of_the_integral_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  connection:\n    maxConnectionsPerIp: 999999999\n  event:\n    pow:\n      targetEventsPerSecond: 50.0\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "limits.event.pow.targetEventsPerSecond",
        true,
        &no_env(),
    )
    .expect("get");
    assert_eq!(output.lines, ["50"]);
    assert_eq!(output.exit_code, 0);
}

/// A float spelling that genuinely changes the value still names the file's: `60.0` next to
/// the served `50` is a difference the numeric comparison keeps (#1048).
#[test]
fn config_get_notes_a_float_spelling_that_changes_the_default() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  connection:\n    maxConnectionsPerIp: 999999999\n  event:\n    pow:\n      targetEventsPerSecond: 60.0\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "limits.event.pow.targetEventsPerSecond",
        false,
        &no_env(),
    )
    .expect("get");
    assert_eq!(
        output.lines,
        [
            "50",
            "note: the file states 60.0; the served settings are the shipped defaults",
        ]
    );
    assert_eq!(output.exit_code, 0);
}

/// The same untouched key under `--json`: the scalar alone, not the `{value, file}` object —
/// that object appears only where the two values differ (#1048).
#[test]
fn config_get_json_stays_a_scalar_for_an_untouched_key_in_a_discarded_document() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "limits:\n  connection:\n    maxConnectionsPerIp: 999999999\n",
    )
    .expect("write");
    let output = config::get(
        &workspace_root(),
        Some(directory.path()),
        "network.frameMemoryBudgetBytes",
        true,
        &no_env(),
    )
    .expect("get");
    assert_eq!(output.lines, ["268435456"]);
    assert_eq!(output.exit_code, 0);
}

/// A key carrying a newline renders as one physical line: `config validate` writes the finding
/// through `EscapedStr`, so an operator-controlled key cannot forge a second line (#1453,
/// ADR 0022 D4). The vector is two entries at base as well; the join is what a terminal shows.
#[test]
fn config_validate_escapes_a_newline_bearing_key() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "eventStore:\n  \"back\\nend\": lmdb\n",
    )
    .expect("write");
    let output = config::validate(&workspace_root(), Some(directory.path()), None, &no_env())
        .expect("validate");

    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines.join("\n").lines().count(),
        2,
        "one finding plus the summary: {:?}",
        output.lines
    );
    assert!(
        output.lines[0].contains("eventStore.back\\nend"),
        "the key is escaped: {:?}",
        output.lines[0]
    );
    assert!(
        !output.lines[0].contains("eventStore.back\\\\nend"),
        "the escape is not doubled: {:?}",
        output.lines[0]
    );
    assert!(
        !output.lines[0].chars().any(char::is_control),
        "no raw control character: {:?}",
        output.lines[0]
    );
    assert_eq!(output.lines[1], "settings invalid: 1 issues");
}

/// ESC, an OSC-8 hyperlink and a bidi override in a key stay one line and arrive escaped: the
/// predicate already covers them (#1453), so the discriminating assertion is the raw bytes'
/// absence from stdout.
#[test]
fn config_validate_escapes_an_escape_and_bidi_bearing_key() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("settings.yaml"),
        "eventStore:\n  \"back\\e]8;;http://evil.example\\e\\\\x\\u202E\": lmdb\n",
    )
    .expect("write");
    let output = config::validate(&workspace_root(), Some(directory.path()), None, &no_env())
        .expect("validate");

    assert_eq!(output.exit_code, 2);
    assert_eq!(
        output.lines.join("\n").lines().count(),
        2,
        "one finding plus the summary: {:?}",
        output.lines
    );
    let line = &output.lines[0];
    assert!(!line.contains('\u{1b}'), "the ESC is escaped: {line:?}");
    assert!(
        !line.contains('\u{202e}'),
        "the bidi mark is escaped: {line:?}"
    );
    assert!(
        !line.chars().any(char::is_control),
        "no raw control character: {line:?}"
    );
}
