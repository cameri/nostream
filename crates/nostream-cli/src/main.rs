//! `nostream-cli` — the operator command line.
//!
//! The surface lives in the library (`nostream_cli::app`); this file is the binary's `anyhow`
//! boundary, decoding its arguments to UTF-8 and reporting a failure as one `Error: ` line.

use std::process::ExitCode;

fn main() -> ExitCode {
    match parse_argv() {
        Ok(argv) => nostream_cli::app::run(argv),
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(1)
        }
    }
}

fn parse_argv() -> anyhow::Result<Vec<String>> {
    std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|arg| anyhow::anyhow!("argument is not valid UTF-8: {arg:?}"))
        })
        .collect()
}
