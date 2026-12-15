//! `unit-check` — the command over [`nostream_unit`].
//!
//! `check` exits 0 when the declaration and its four outputs agree, 1 when a
//! comparison fails, and 2 when a declaration or an input file cannot be used.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use nostream_unit::{Failure, check, load_unit, preview_fragment, read_test_list};

#[derive(Parser)]
#[command(
    name = "unit-check",
    version,
    about = "Check a *.unit.toml declaration against its tests, its imports, its forbidden paths and its preview fragment"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the four checks over one unit, stopping at the first failure.
    Check {
        /// The `*.unit.toml` file.
        unit: PathBuf,
        /// A `cargo test -- --list` capture for one test target, as `TARGET=PATH`.
        /// Pass one for every target a story names.
        #[arg(long = "test-list", value_name = "TARGET=PATH")]
        test_list: Vec<String>,
        /// The surface's source: a `.rs` file or a directory of them.
        #[arg(long)]
        source: PathBuf,
        /// The committed preview fragment the unit generates.
        #[arg(long)]
        preview: PathBuf,
    },
    /// Print the compose fragment `[capabilities]` generates.
    Preview {
        /// The `*.unit.toml` file.
        unit: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("unit-check: {failure}");
            ExitCode::from(failure.exit_code())
        }
    }
}

fn run(cli: Cli) -> Result<(), Failure> {
    match cli.command {
        Command::Check {
            unit: unit_path,
            test_list,
            source,
            preview,
        } => {
            let unit = load_unit(&unit_path)?;
            let lists = parse_lists(&test_list)?;
            let report = check(&unit, &unit_path, &lists, &source, &preview)?;

            for warning in &report.warnings {
                eprintln!("unit-check: {warning}");
            }

            println!("{}", report.ok_line(&unit, &preview));
            Ok(())
        }
        Command::Preview { unit } => {
            let unit = load_unit(&unit)?;
            print!("{}", preview_fragment(&unit)?);
            Ok(())
        }
    }
}

fn parse_lists(raw: &[String]) -> Result<BTreeMap<String, Vec<String>>, Failure> {
    let mut lists = BTreeMap::new();

    for item in raw {
        let Some((target, path)) = item.split_once('=') else {
            return Err(Failure::Invalid(format!(
                "--test-list expects TARGET=PATH, got \"{item}\""
            )));
        };

        if target.is_empty() || path.is_empty() {
            return Err(Failure::Invalid(format!(
                "--test-list expects a non-empty TARGET and PATH, got \"{item}\""
            )));
        }

        if lists.contains_key(target) {
            return Err(Failure::Invalid(format!(
                "--test-list target \"{target}\" was given twice"
            )));
        }

        lists.insert(target.to_owned(), read_test_list(Path::new(path))?);
    }

    if lists.is_empty() {
        return Err(Failure::Invalid(
            "at least one --test-list TARGET=PATH is required".to_owned(),
        ));
    }

    Ok(lists)
}
