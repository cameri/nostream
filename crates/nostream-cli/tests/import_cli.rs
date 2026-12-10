//! The `import` command's surface: its parser, its input checks, its output order and the
//! honest failure when the database is unreachable.
//!
//! Mirrors `src/import-events.ts`. The capture's parser is hand-written, so the messages here
//! are the assertion, not clap's.
//!
//! These targets may unwrap and assert by panicking: a failed assertion is a failed test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use nostream_cli::commands::import::{self, DEFAULT_BATCH_SIZE, ImportFormat, ParsedArgs};
use nostream_core::Kind;
use nostream_services::services::event_import_service::RepositoryEventPersister;
use nostream_services::testing::{InMemoryEventRepository, RecordingPersister, signed_event};

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn cli(values: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .arg("import")
        .args(values)
        .output()
        .expect("the binary runs")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .canonicalize()
        .expect("the workspace root exists")
}

fn an_event_line() -> String {
    let event = signed_event(&[1; 32], Kind::TEXT_NOTE, vec![], "hello");

    serde_json::to_string(&event).expect("serialize")
}

#[test]
fn the_parser_rejects_every_bad_invocation() {
    assert_eq!(
        import::parse_args(&args(&[])).unwrap_err().to_string(),
        "Missing path to .jsonl or .json file"
    );
    assert_eq!(
        import::parse_args(&args(&["--batch-size", "0"]))
            .unwrap_err()
            .to_string(),
        "Invalid --batch-size value: 0"
    );
    assert_eq!(
        import::parse_args(&args(&["--batch-size=abc"]))
            .unwrap_err()
            .to_string(),
        "Invalid --batch-size value: abc"
    );
    assert_eq!(
        import::parse_args(&args(&["--batch-size"]))
            .unwrap_err()
            .to_string(),
        "Missing value for --batch-size"
    );
    // `--file` is the alias R5 adds (`CLI.md` shows it and the capture's parser refused it), so
    // it is a valid invocation here and not a refusal.
    assert_eq!(
        import::parse_args(&args(&["--file", "events.jsonl"])).expect("the alias runs"),
        ParsedArgs::Run {
            file: PathBuf::from("events.jsonl"),
            batch_size: DEFAULT_BATCH_SIZE,
        }
    );
    assert_eq!(
        import::parse_args(&args(&["--help"])).expect("help"),
        ParsedArgs::Help
    );
    assert_eq!(
        import::parse_args(&args(&["events.jsonl", "--batch-size", "25"])).expect("run"),
        ParsedArgs::Run {
            file: PathBuf::from("events.jsonl"),
            batch_size: 25,
        }
    );
}

#[test]
fn the_input_checks_name_what_is_wrong() {
    let directory = tempfile::tempdir().expect("tempdir");

    let missing = directory.path().join("nope.jsonl");
    assert_eq!(
        import::validate_input(directory.path(), Path::new("nope.jsonl"))
            .unwrap_err()
            .to_string(),
        format!("Input file does not exist: {}", missing.display())
    );

    fs::create_dir(directory.path().join("directory.jsonl")).expect("mkdir");
    assert_eq!(
        import::validate_input(directory.path(), Path::new("directory.jsonl"))
            .unwrap_err()
            .to_string(),
        format!(
            "Input path is not a file: {}",
            directory.path().join("directory.jsonl").display()
        )
    );

    fs::write(directory.path().join("events.txt"), "").expect("write");
    assert_eq!(
        import::validate_input(directory.path(), Path::new("events.txt"))
            .unwrap_err()
            .to_string(),
        "Input file must have a .jsonl or .json extension"
    );

    fs::write(directory.path().join("events.JSON"), "[]").expect("write");
    assert_eq!(
        import::validate_input(directory.path(), Path::new("events.JSON"))
            .expect("the extension is case-insensitive")
            .1,
        ImportFormat::Json
    );
}

#[test]
fn the_binary_exits_one_and_says_why() {
    let output = cli(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("Missing path to .jsonl or .json file"),
        "{}",
        stderr(&output)
    );

    let output = cli(&["--batch-size", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Invalid --batch-size value: 0"));

    let output = cli(&["--batch-size=abc"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Invalid --batch-size value: abc"));

    let output = cli(&["--batch-size"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("Missing value for --batch-size"));

    // `--file` is the alias R5 adds; with no such file it fails on the missing input, not on the
    // option.
    let output = cli(&["--file", "events.jsonl"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("Input file does not exist"),
        "{}",
        stderr(&output)
    );

    let directory = tempfile::tempdir().expect("tempdir");
    let missing = directory.path().join("gone.jsonl");
    let output = cli(&[missing.to_str().expect("utf-8")]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(&format!("Input file does not exist: {}", missing.display())),
        "{}",
        stderr(&output)
    );

    fs::write(directory.path().join("events.txt"), "").expect("write");
    let output = cli(&[directory.path().join("events.txt").to_str().expect("utf-8")]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("Input file must have a .jsonl or .json extension"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn help_exits_zero_and_names_the_file_and_the_batch_flag() {
    let output = cli(&["--help"]);

    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--batch-size"), "{stdout}");
    assert!(stdout.contains(".jsonl"), "{stdout}");
    assert!(
        stdout.contains("The .jsonl or .json file to import"),
        "{stdout}"
    );
}

/// `import` parses its own arguments, so clap cannot render a correct page for it through a
/// `help` subcommand; the route is gone and `import --help` is the only one.
#[test]
fn the_help_route_does_not_print_a_second_import_page() {
    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["help", "import"])
        .output()
        .expect("the binary runs");

    // The port answers every word that is no command with the capture's marker, so `help` is
    // refused before any parser runs and no second import page can be rendered.
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert_eq!(stderr(&output), "Unknown command: help");
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains("The .jsonl or .json file to import"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// `import` reaches Postgres through the one assembly and the CLI's own environment, so a
/// `DB_*` value in `.env` is configured for it exactly as it is for every other store command.
/// Before this the command called `PostgresBackend::from_env` (since deleted), which read the
/// process environment alone: the file layer was invisible and the run dialled the default host
/// (round 2, the architecture review's note).
#[test]
fn the_database_settings_are_read_from_the_env_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join(".env"),
        "DB_HOST=127.0.0.1\nDB_PORT=abc\n",
    )
    .expect("the env file writes");
    fs::write(
        directory.path().join("events.jsonl"),
        format!("{}\n", an_event_line()),
    )
    .expect("the events write");

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["import", "events.jsonl"])
        .current_dir(directory.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        stderr(&output),
        "Import failed: invalid argument: a database port must be a valid TCP port"
    );
}

#[tokio::test]
async fn a_successful_import_prints_progress_then_the_summary() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    let line = an_event_line();
    fs::write(&path, format!("{line}\n{line}\n")).expect("write");
    let persister = RecordingPersister::new();

    let mut out: Vec<u8> = Vec::new();
    let output = import::import_with(&path, ImportFormat::Jsonl, 1, persister, &mut out)
        .await
        .expect("import");

    assert_eq!(output.exit_code, 0);
    let printed = String::from_utf8(out).expect("utf-8");
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(
        lines[0],
        "[Processed: 1 | Inserted: 1 | Skipped: 0 | Errors: 0]"
    );
    assert_eq!(
        lines[1],
        "[Processed: 2 | Inserted: 2 | Skipped: 0 | Errors: 0]"
    );
    assert!(
        lines[2].starts_with("Import completed in ") && lines[2].ends_with('s'),
        "{}",
        lines[2]
    );
    assert_eq!(
        lines[3],
        "[Processed: 2 | Inserted: 2 | Skipped: 0 | Errors: 0]"
    );
    assert_eq!(lines.len(), 4);
    assert!(output.lines.is_empty(), "main's stream carries the output");
}

#[tokio::test]
async fn the_counters_use_en_us_separators() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    let line = an_event_line();
    fs::write(&path, vec![line.as_str(); 1_000].join("\n")).expect("write");
    let persister = RecordingPersister::new();

    let mut out: Vec<u8> = Vec::new();
    import::import_with(&path, ImportFormat::Jsonl, 1_000, persister, &mut out)
        .await
        .expect("import");

    assert_eq!(
        String::from_utf8(out).expect("utf-8").lines().next(),
        Some("[Processed: 1,000 | Inserted: 1,000 | Skipped: 0 | Errors: 0]")
    );
}

/// A deletion request refused for naming more than 100 event ids is one of the skipped rows, and
/// the summary says so on a line of its own, after the capture's totals (#1202). An import with
/// no refusal prints no such line (`a_successful_import_prints_progress_then_the_summary`).
#[tokio::test]
async fn a_refused_deletion_is_named_after_the_summary() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    let tags: Vec<Vec<String>> = (0..101)
        .map(|index| vec!["e".to_owned(), format!("{index:064x}")])
        .collect();
    let delete = signed_event(&[1; 32], Kind::DELETE, tags, "");
    let delete = serde_json::to_string(&delete).expect("serialize");
    fs::write(&path, format!("{}\n{delete}\n", an_event_line())).expect("write");
    let persister =
        std::sync::Arc::new(RepositoryEventPersister::new(InMemoryEventRepository::new()));

    let mut out: Vec<u8> = Vec::new();
    import::import_with(&path, ImportFormat::Jsonl, 1_000, persister, &mut out)
        .await
        .expect("a refused deletion is not an import failure");

    let printed = String::from_utf8(out).expect("utf-8");
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines.len(), 4, "{printed}");
    assert_eq!(
        lines[2],
        "[Processed: 2 | Inserted: 1 | Skipped: 1 | Errors: 0]"
    );
    assert_eq!(
        lines[3],
        "Deletion requests refused over the per-request cap: 1 (counted as skipped)"
    );
}

/// `import big.jsonl | head` closes the pipe. Reporting success with nothing delivered hides a
/// failed import behind a clean exit code.
#[tokio::test]
async fn a_broken_output_stream_is_a_failure() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    fs::write(&path, an_event_line()).expect("write");

    struct Head(Vec<u8>);

    impl std::io::Write for Head {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                self.0.extend_from_slice(bytes);

                return Ok(bytes.len());
            }

            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the reader went away",
            ))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let error = import::import_with(
        &path,
        ImportFormat::Jsonl,
        1,
        RecordingPersister::new(),
        &mut Head(Vec::new()),
    )
    .await
    .expect_err("a closed stream is an error");

    assert!(
        error
            .to_string()
            .contains("unable to write the import's output"),
        "{error}"
    );
}

// shortcut: the refused port costs the pool's 60 s acquire timeout before the failure is
// reported; upgrade when `PoolBounds` becomes injectable for the CLI.
#[test]
fn an_unreachable_database_fails_and_claims_no_success() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    fs::write(&path, an_event_line()).expect("write");

    let output = Command::new(env!("CARGO_BIN_EXE_nostream-cli"))
        .args(["import", path.to_str().expect("utf-8")])
        .current_dir(workspace_root())
        .env("DB_URI", "postgres://postgres@127.0.0.1:1/none")
        .env_remove("DB_HOST")
        .env_remove("DB_PORT")
        .env_remove("DB_USER")
        .env_remove("DB_PASSWORD")
        .env_remove("DB_NAME")
        .output()
        .expect("the binary runs");

    assert_eq!(output.status.code(), Some(1));
    assert!(!stderr(&output).is_empty(), "the failure is explained");
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains("Import completed"),
        "no success line without a completed import"
    );
}
