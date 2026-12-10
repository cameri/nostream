//! `import-events.ts`: the `import` command.
//!
//! The capture's parser is hand-written (it rejects `--file` even though `CLI.md` shows it),
//! so this module parses the same way, renders clap's help for `--help`, and streams the
//! file through [`EventImportService`].
//!
//! Progress and line errors are written as they happen, as the capture's `console.log` does:
//! an import of a large file that shows nothing until it finishes looks hung, and any later
//! failure would discard the lines it had already collected. The stream is the one `main`
//! hands in, so `main` stays the only place that opens a process stream; a write failure is an
//! error, not a success with nothing delivered.

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use clap::CommandFactory;
use nostream_services::services::event_import_service::{
    EventBatchPersister, EventImportLineError, EventImportService, EventImportStats, LineErrorSink,
    RepositoryEventPersister,
};
use tokio::io::BufReader;

use crate::config::CommandOutput;
use crate::error::CliError;

/// The default batch (`DEFAULT_BATCH_SIZE`, `src/import-events.ts:33`).
pub const DEFAULT_BATCH_SIZE: u64 = 1_000;

/// The input shape the extension selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Jsonl,
    Json,
}

/// The parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedArgs {
    Help,
    Run { file: PathBuf, batch_size: u64 },
}

/// `--help` as clap renders it for this subcommand. The program name is `nostream`, as on every
/// other page (R4): `nostream-cli` is the binary's file name only.
#[derive(Debug, clap::Parser)]
#[command(
    name = "nostream import",
    about = "Import events from a .jsonl or .json file"
)]
struct ImportHelp {
    /// The .jsonl or .json file to import.
    file: Option<PathBuf>,
    /// Path to .jsonl/.json file.
    #[arg(long = "file", value_name = "file")]
    file_option: Option<PathBuf>,
    /// Events per insert batch.
    #[arg(long, value_name = "N")]
    batch_size: Option<u64>,
}

/// The capture's `printUsage`, rendered by clap.
pub fn help_lines() -> Vec<String> {
    ImportHelp::command()
        .render_help()
        .to_string()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// `parseCliArgs` (`src/import-events.ts:60-111`).
pub fn parse_args(args: &[String]) -> Result<ParsedArgs, CliError> {
    let mut batch_size = DEFAULT_BATCH_SIZE;
    let mut file: Option<PathBuf> = None;

    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return Ok(ParsedArgs::Help);
    }

    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];

        if arg == "--file" {
            let Some(value) = args.get(index + 1) else {
                return Err(CliError::Import("Missing value for --file".to_owned()));
            };
            if file.is_some() {
                return Err(CliError::Import(format!(
                    "Unexpected extra argument: {value}"
                )));
            }
            file = Some(PathBuf::from(value));
            index += 2;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--file=") {
            if file.is_some() {
                return Err(CliError::Import(format!(
                    "Unexpected extra argument: {value}"
                )));
            }
            file = Some(PathBuf::from(value));
            index += 1;
            continue;
        }

        if arg == "--batch-size" {
            let Some(value) = args.get(index + 1) else {
                return Err(CliError::Import(
                    "Missing value for --batch-size".to_owned(),
                ));
            };
            batch_size = parse_batch_size(value)?;
            index += 2;
            continue;
        }

        if let Some(value) = arg.strip_prefix("--batch-size=") {
            batch_size = parse_batch_size(value)?;
            index += 1;
            continue;
        }

        if arg.starts_with('-') {
            return Err(CliError::Import(format!("Unknown option: {arg}")));
        }

        if file.is_some() {
            return Err(CliError::Import(format!(
                "Unexpected extra argument: {arg}"
            )));
        }

        file = Some(PathBuf::from(arg));
        index += 1;
    }

    let Some(file) = file else {
        return Err(CliError::Import(
            "Missing path to .jsonl or .json file".to_owned(),
        ));
    };

    Ok(ParsedArgs::Run { file, batch_size })
}

/// `parseBatchSize`: `Number(value)` must be a positive integer.
fn parse_batch_size(value: &str) -> Result<u64, CliError> {
    let parsed = value.trim().parse::<f64>();

    match parsed {
        Ok(number) if number.is_finite() && number.fract() == 0.0 && number > 0.0 => {
            Ok(number as u64)
        }
        _ => Err(CliError::Import(format!(
            "Invalid --batch-size value: {value}"
        ))),
    }
}

/// `ensureValidInputFile`: the absolute path and the format the extension names.
pub fn validate_input(cwd: &Path, file: &Path) -> Result<(PathBuf, ImportFormat), CliError> {
    let absolute = std::path::absolute(cwd.join(file)).unwrap_or_else(|_| cwd.join(file));

    if !absolute.exists() {
        return Err(CliError::Import(format!(
            "Input file does not exist: {}",
            absolute.display()
        )));
    }

    if !absolute.is_file() {
        return Err(CliError::Import(format!(
            "Input path is not a file: {}",
            absolute.display()
        )));
    }

    let extension = absolute
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_lowercase);

    match extension.as_deref() {
        Some("jsonl") => Ok((absolute, ImportFormat::Jsonl)),
        Some("json") => Ok((absolute, ImportFormat::Json)),
        _ => Err(CliError::Import(
            "Input file must have a .jsonl or .json extension".to_owned(),
        )),
    }
}

/// `runImportEvents` over Postgres, through the one assembly the workspace has
/// (`PostgresBackend::from_lookup`) and the CLI's own environment, so a `DB_*` value in `.env`
/// is configured for `import` exactly as it is for every other store command.
///
/// Import is Postgres-only and does not take the settings' `eventStore.backend`: it is the
/// command that fills a relay's database, and the capture's own has no LMDB route.
///
/// `out` is the stream `main` owns and hands down. Help lines still come back through
/// [`CommandOutput`], because they exist before the import starts and `main` prints them like
/// every other command's.
pub fn run(
    args: &[String],
    cwd: &Path,
    env: &crate::env_file::Environment,
    out: &mut dyn Write,
) -> Result<CommandOutput, CliError> {
    let parsed = parse_args(args)?;

    let ParsedArgs::Run { file, batch_size } = parsed else {
        return Ok(CommandOutput {
            lines: help_lines(),
            exit_code: 0,
        });
    };

    let (path, format) = validate_input(cwd, &file)?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| CliError::Config(format!("tokio runtime: {error}")))?;

    runtime.block_on(async move {
        let backend = nostream_storage::PostgresBackend::from_lookup(&|key: &str| env.get(key))
            .await
            .map_err(|error| CliError::Import(error.to_string()))?;
        let persister: Arc<dyn EventBatchPersister> =
            Arc::new(RepositoryEventPersister::new(Arc::new(backend)));

        import_with(&path, format, batch_size, persister, out).await
    })
}

/// The import over an injected persister and writer, which is how the output contract is
/// tested.
///
/// Every line is written as it happens, and nothing is returned in [`CommandOutput`]: the
/// summary is written here too, after the last batch, so an import that fails part-way leaves
/// the progress it did reach on the stream.
pub async fn import_with(
    path: &Path,
    format: ImportFormat,
    batch_size: u64,
    persister: Arc<dyn EventBatchPersister>,
    out: &mut dyn Write,
) -> Result<CommandOutput, CliError> {
    let service = EventImportService::new(persister);
    let out = RefCell::new(out);
    let sink: RefCell<LineErrorSink> = RefCell::new(LineErrorSink::default());
    // The first write failure is kept: `import big.jsonl | head` must not report success with
    // nothing delivered. Later lines are dropped once the stream is known bad.
    let failure: RefCell<Option<std::io::Error>> = RefCell::new(None);
    let write = |line: String| {
        if failure.borrow().is_some() {
            return;
        }

        if let Err(error) = writeln!(&mut *out.borrow_mut(), "{line}") {
            *failure.borrow_mut() = Some(error);
        }
    };

    let on_line_error = |error: &EventImportLineError| {
        if sink.borrow_mut().record(error) {
            write(format!("[line {}] {}", error.line_number, error.reason));
        }
    };
    let on_progress = |stats: &EventImportStats| write(format_progress(stats));

    let options = nostream_services::services::event_import_service::ImportOptions {
        batch_size,
        on_line_error: Some(&on_line_error),
        on_progress: Some(&on_progress),
    };

    let started = Instant::now();
    let reader = tokio::fs::File::open(path)
        .await
        .map_err(|error| CliError::Import(error.to_string()))?;

    let stats = match format {
        ImportFormat::Jsonl => service.import_jsonl(BufReader::new(reader), &options).await,
        ImportFormat::Json => service.import_json_array(reader, &options).await,
    }
    .map_err(|error| CliError::Import(error.to_string()))?;

    let suppressed = sink.borrow().suppressed;

    if suppressed > 0 {
        write(format!(
            "Suppressed {} additional line errors",
            format_number(suppressed)
        ));
    }

    let elapsed = started.elapsed().as_secs_f64();
    write(format!("Import completed in {elapsed:.2}s"));
    write(format_progress(&stats));

    // The capture has no such line. The totals above stay its own, and a refused deletion is
    // one of their skipped rows, so this says which ones were not duplicates (#1202).
    if stats.refused_deletions > 0 {
        write(format!(
            "Deletion requests refused over the per-request cap: {} (counted as skipped)",
            format_number(stats.refused_deletions)
        ));
    }

    if let Some(error) = failure.into_inner() {
        return Err(CliError::Import(format!(
            "unable to write the import's output: {error}"
        )));
    }

    Ok(CommandOutput::default())
}

/// `[Processed: N | Inserted: N | Skipped: N | Errors: N]` with `en-US` separators.
fn format_progress(stats: &EventImportStats) -> String {
    format!(
        "[Processed: {} | Inserted: {} | Skipped: {} | Errors: {}]",
        format_number(stats.processed),
        format_number(stats.inserted),
        format_number(stats.skipped),
        format_number(stats.errors)
    )
}

/// `toLocaleString('en-US')` for a non-negative count.
fn format_number(value: u64) -> String {
    let digits = value.to_string();
    let mut formatted = String::with_capacity(digits.len() + digits.len() / 3);

    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            formatted.push(',');
        }

        formatted.push(digit);
    }

    formatted
}
