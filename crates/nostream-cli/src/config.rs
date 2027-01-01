//! The config subcommands' shared logic, on top of `nostream-config`.
//!
//! Defaults resolve from the process working directory (`resources/default-settings.yaml`),
//! exactly as `src/utils/settings-paths.ts` does; `--config-dir` overrides `NOSTR_CONFIG_DIR`.
//!
//! Mirrors `src/cli/commands/config.ts`: `list` dumps the merged settings, `get` reads one
//! dot-path, `set` validates the path against the defaults, parses the value, validates the
//! merged result and saves with a backup. Validation findings are reported with the capture's
//! bytes and its class (`Config update rejected by validation:` bare on stderr, exit 1).

use std::path::Path;
use std::process::ExitCode;

use chrono::{DateTime, Utc};
use nostream_config::path::{get_by_path, parse_typed_json, parse_value, set_by_path};
use nostream_config::store::save_with_backup;
use nostream_config::{
    SettingsPaths, fit, load, load_defaults, load_user_settings, merge, validate_document_and_fit,
};
use nostream_core::{Clock, SystemClock};
use nostream_storage::error::EscapedStr;
use serde_yaml::{Number, Value};

use crate::env_file;
use crate::env_file::Environment;
use crate::error::CliError;

/// Resolves the paths, honouring `--config-dir` over the CLI's environment.
///
/// The environment is the `.env`-layered one ([`env_file::Environment`]), not the process's
/// alone: the capture runs under `node --env-file-if-exists=.env`, so a `NOSTR_CONFIG_DIR` that
/// lives only in that file **is** in its process environment and is honoured there. Every
/// command therefore reaches settings through here rather than `SettingsPaths::resolve`, which
/// stays process-only because the daemon reads it too and must not gain a second environment.
pub fn resolve_paths(cwd: &Path, config_dir: Option<&Path>, env: &Environment) -> SettingsPaths {
    let from_env = env.get("NOSTR_CONFIG_DIR");
    match config_dir.or_else(|| from_env.as_deref().map(Path::new)) {
        Some(dir) => SettingsPaths::from_config_dir(cwd, dir),
        None => SettingsPaths::resolve(cwd),
    }
}

/// The outcome of one command: lines to print and the process exit code.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOutput {
    pub lines: Vec<String>,
    pub exit_code: u8,
}

impl CommandOutput {
    pub fn exit_code(&self) -> ExitCode {
        ExitCode::from(self.exit_code)
    }

    /// Lines on stdout, exit 0.
    pub fn print(lines: Vec<String>) -> Self {
        Self {
            lines,
            exit_code: 0,
        }
    }

    /// Lines on stdout, the given code: the capture's `logInfo` then `return N`.
    pub fn with_code(lines: Vec<String>, exit_code: u8) -> Self {
        Self { lines, exit_code }
    }
}

/// The defaults document and the merged effective document, without validation.
///
/// The capture's `loadMergedSettings` merges and does **not** validate: a document the validator
/// dislikes still loads, which is what lets `info`, `invite` and `export` read a store the
/// operator has not finished configuring. `config validate` is the command that says so.
pub fn merged_documents(paths: &SettingsPaths) -> Result<(Value, Value), CliError> {
    let defaults = load_defaults(&paths.default_settings_file).map_err(settings_failure)?;
    let user = load_user_settings(&paths.config_base_dir).map_err(settings_failure)?;
    let merged = match &user {
        Some(user) => merge(&defaults, user),
        None => defaults.clone(),
    };
    Ok((defaults, merged))
}

/// A settings file that could not be read or parsed is the **thrown** class:
/// `Error: <message>` on stderr at exit 1, the shape the capture's own handler gives a failure
/// thrown out of an action (`src/cli/index.ts:40-42`, C3's fourth row). Round 2's ux finding 2
/// measured `config list` and `config set` reporting it bare while `info`, `export`, `seed`,
/// `invite` and `clean-db` prefixed the same failure; one class, one shape.
///
/// Only the file's own failure moves: a document that loads but fails validation stays the
/// reported class (`Config update rejected by validation:`, D9's exit 2 for `config validate`).
///
/// The rendered message is escaped once here, at the writer: `ConfigError` interpolates its
/// `PathBuf` fields raw, so a `--config-dir` carrying a newline would otherwise forge a second
/// stderr line (`ConfigError`'s `Display` stays verbatim, ADR 0022 D4, #1473).
fn settings_failure(error: nostream_config::ConfigError) -> CliError {
    CliError::command(EscapedStr(&error.to_string()).to_string())
}

/// A fit failure as the CLI's bare class, escaped once at the writer.
///
/// `fit`'s finding is rendered first and escaped here, never in `Issue::Display`: the class
/// text is schema-spelled today, but the renderer is what keeps that true if it ever is not
/// (ADR 0022 D4, #1473).
fn fit_failure(issue: nostream_config::Issue) -> CliError {
    CliError::Config(EscapedStr(&issue.to_string()).to_string())
}

/// A config write failure as the captured bare line, escaped once at the writer.
///
/// `save` reports the document's write failure without the thrown `Error: ` prefix, and the
/// `ConfigError` can carry a path with control or bidi characters
/// (`ConfigError`'s `Display` stays verbatim, ADR 0022 D4, #1536).
fn config_failure(error: nostream_config::ConfigError) -> CliError {
    CliError::Config(EscapedStr(&error.to_string()).to_string())
}

/// A path error as the captured bare line, escaped once at the writer.
///
/// `PathError` interpolates the operator's path argument, so a newline in it must not forge a
/// second stderr line (`PathError`'s `Display` stays verbatim, ADR 0022 D4, #1536).
fn path_failure(error: nostream_config::path::PathError) -> CliError {
    CliError::Config(EscapedStr(&error.to_string()).to_string())
}

/// The merged document as typed settings, which is what a command that opens a store needs.
pub fn effective_settings(paths: &SettingsPaths) -> Result<nostream_config::Settings, CliError> {
    let (defaults, merged) = merged_documents(paths)?;
    fit(&merged, &defaults).map_err(fit_failure)
}

/// `config validate`: print one `path: message` line per issue and exit 2, or confirm a clean
/// document and exit 0.
///
/// **Exit 2 is deliberately not the capture's 1** (`docs/rewrite/decisions/0015-cli-surface.md`
/// D9): the command's exit 2 and `settings valid: N issues` are shipped, tested and agreed with
/// the daemon's `DaemonError::InvalidSettings` → 2 mapping.
pub fn validate(
    paths: &SettingsPaths,
    config_file: Option<&Path>,
) -> Result<CommandOutput, CliError> {
    let defaults = load_defaults(&paths.default_settings_file).map_err(settings_failure)?;
    let user = match config_file {
        Some(file) => Some(nostream_config::load_user_document(file).map_err(settings_failure)?),
        None => load_user_settings(&paths.config_base_dir).map_err(settings_failure)?,
    };
    let merged = match user {
        Some(user) => merge(&defaults, &user),
        None => defaults.clone(),
    };

    let issues = validate_document_and_fit(&merged, &defaults);

    if issues.is_empty() {
        return Ok(CommandOutput {
            lines: vec!["settings valid: 0 issues".to_owned()],
            exit_code: 0,
        });
    }

    // The finding is the operator's text rendered escaped: a newline in a document's key must
    // not forge a second line here (`Issue::Display` stays verbatim, ADR 0022 D4).
    let mut lines: Vec<String> = issues
        .iter()
        .map(|issue| EscapedStr(&issue.to_string()).to_string())
        .collect();
    lines.push(format!("settings invalid: {} issues", issues.len()));

    Ok(CommandOutput {
        lines,
        exit_code: 2,
    })
}

/// `config list`: the merged settings as YAML, or as JSON with `--json`.
pub fn list(paths: &SettingsPaths, json: bool) -> Result<CommandOutput, CliError> {
    let (_, merged) = merged_documents(paths)?;

    if json {
        return Ok(CommandOutput::print(vec![to_json(&merged)?]));
    }

    let rendered =
        serde_yaml::to_string(&merged).map_err(|error| CliError::Config(error.to_string()))?;
    Ok(CommandOutput::print(vec![rendered.trim_end().to_owned()]))
}

/// `config get`: print the value at a dot-path from the effective settings.
///
/// The value is the one the relay would serve: resolved through [`nostream_config::load`], so a
/// document the validator discards answers from the shipped defaults, and a discarded document
/// whose file value at the path differs from the served one also prints one line naming the
/// file's (#1048). A missing path is
/// the capture's `Path not found: <path>`, reported bare (`logError`) or as the JSON envelope
/// when the caller asked for `--json`.
pub fn get(paths: &SettingsPaths, path: &str, json: bool) -> Result<CommandOutput, CliError> {
    let outcome = load(paths).map_err(settings_failure)?;

    // `LoadOutcome` carries the typed settings, not a document, so the served value is the
    // settings serialized back — the same round-trip `fit`'s projection uses
    // (`nostream-config/src/load.rs:243-249`). `merged_documents` stays the first read so an
    // unreadable user file still fails here rather than inside `load`.
    let (_, merged) = merged_documents(paths)?;
    let served = serde_yaml::to_value(&outcome.settings)
        .map_err(|error| CliError::Config(error.to_string()))?;

    let path_error = |error: nostream_config::path::PathError| {
        if json {
            CliError::Config(error.to_string())
        } else {
            path_failure(error)
        }
    };
    let Some(value) = get_by_path(&served, path).map_err(path_error)? else {
        return Err(if json {
            // The `--json` envelope is its own escaping layer: `serde_json` escapes the path's
            // control bytes in the wire message, so the text stays raw here (ADR 0022 D4).
            CliError::json(format!("Path not found: {path}"), 1)
        } else {
            CliError::reported_line(format!("Path not found: {}", EscapedStr(path)))
        });
    };

    // Only a difference needs the note: a clean document's served value is the file's, and a
    // discarded document still states an unstated key at the merged default, so the note
    // names only the paths the substitution actually changed. The file's value must exist
    // for the comparison — a path the merged document never reaches leaves no note — and the
    // comparison is the numeric [`same_value`], not `serde_yaml`'s structural `!=`.
    let note = if outcome.used_defaults
        && let Some(file) = get_by_path(&merged, path).map_err(path_error)?
        && !same_value(file, value)
    {
        Some(file)
    } else {
        None
    };
    match (json, note.as_ref()) {
        (true, Some(file)) => {
            // `serde_json`'s map is sorted, not insertion-ordered, and the object's shape is
            // `{"value": …, "file": …}`: the served value first, so the differ object is
            // rendered by hand with each value serialized the way `to_json` would.
            let rendered = serde_json::to_string(
                &serde_json::to_value(value)
                    .map_err(|error| CliError::Config(error.to_string()))?,
            )
            .map_err(|error| CliError::Config(error.to_string()))?;
            let file = serde_json::to_string(
                &serde_json::to_value(file).map_err(|error| CliError::Config(error.to_string()))?,
            )
            .map_err(|error| CliError::Config(error.to_string()))?;
            Ok(CommandOutput::print(vec![format!(
                "{{\n  \"value\": {rendered},\n  \"file\": {file}\n}}"
            )]))
        }
        (true, None) => Ok(CommandOutput::print(vec![to_json(value)?])),
        (false, Some(file)) => {
            let rendered = serialize(value)?;
            let file = serialize(file)?;
            Ok(CommandOutput::print(vec![
                rendered,
                format!(
                    "note: the file states {file}; the served settings are the shipped defaults"
                ),
            ]))
        }
        (false, None) => Ok(CommandOutput::print(vec![serialize(value)?])),
    }
}

/// Two values are "the same" for the differ note when a reader cannot tell them apart.
///
/// `serde_yaml::Value`'s `PartialEq` compares `Number` variants structurally, so an integral
/// `50` and a float `50.0` are unequal even though they name the same number. The note needs
/// the numeric reading: the served side is a typed projection (`serialize_js_number` collapses
/// an integral `f64` to an integer) while the file side keeps the document's spelling, so
/// `targetEventsPerSecond: 50.0` beside an unrelated discard must not read as a change.
/// Numbers compare as numbers; everything else compares structurally.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => same_number(x, y),
        _ => a == b,
    }
}

/// Two numbers are the same when they name the same value. Integers compare exactly through
/// `u64`/`i64`, so a large integer is never rounded the way an `as f64` cast would; a float on
/// either side falls back to the `f64` reading, where `50.0 == 50` holds.
fn same_number(a: &Number, b: &Number) -> bool {
    if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
        return x == y;
    }
    a.as_f64() == b.as_f64()
}

/// The value type `config set --type` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    /// `parseValue`: booleans, null, integers, bigints and JSON literals, else the raw string.
    Inferred,
    /// `JSON.parse`.
    Json,
}

impl ValueType {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "inferred" => Some(Self::Inferred),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// `config set <path> <value>`: validate the path against the defaults, parse the value,
/// validate the merged result unless told not to, save with a backup, print `Updated <path>`.
pub fn set(
    paths: &SettingsPaths,
    path: &str,
    raw_value: &str,
    value_type: ValueType,
    validate_before_write: bool,
) -> Result<CommandOutput, CliError> {
    let defaults = load_defaults(&paths.default_settings_file).map_err(settings_failure)?;

    let path_issues = nostream_config::path::validate_path_against_defaults(&defaults, path)
        .map_err(path_failure)?;
    if let Some(issue) = path_issues.first() {
        return Err(CliError::reported_line(issue.message.clone()));
    }

    let value = match value_type {
        ValueType::Inferred => parse_value(raw_value).to_value(),
        ValueType::Json => parse_typed_json(raw_value)
            .map_err(|error| CliError::reported_line(error.to_string()))?,
    };

    let user = load_user_settings(&paths.config_base_dir)
        .map_err(settings_failure)?
        .unwrap_or(Value::Mapping(Default::default()));
    let next = set_by_path(&user, path, value).map_err(path_failure)?;

    if validate_before_write {
        let (_, merged) = merged_documents(paths)?;
        let introduced = get_by_path(&next, path)
            .map_err(path_failure)?
            .cloned()
            .unwrap_or(Value::Null);
        let merged_next = set_by_path(&merged, path, introduced).map_err(path_failure)?;
        let issues = validate_document_and_fit(&merged_next, &defaults);

        if !issues.is_empty() {
            // Each rejection is the rendered finding escaped once, so a key carrying a newline
            // stays one physical line (`Issue::Display` stays verbatim, ADR 0022 D4, #1473).
            let mut lines = vec!["Config update rejected by validation:".to_owned()];
            lines.extend(
                issues
                    .iter()
                    .map(|issue| format!("- {}", EscapedStr(&issue.to_string()))),
            );
            return Err(CliError::Reported {
                lines,
                exit_code: 1,
            });
        }
    }

    save(paths, &next)?;

    Ok(CommandOutput::print(vec![format!("Updated {path}")]))
}

/// Writes the settings document with a timestamped backup of the previous file.
pub fn save(paths: &SettingsPaths, document: &Value) -> Result<(), CliError> {
    let now = DateTime::<Utc>::from_timestamp_millis(
        i64::try_from(SystemClock.now_ms()).unwrap_or(i64::MAX),
    )
    .unwrap_or(DateTime::UNIX_EPOCH);
    save_with_backup(paths, document, now).map_err(config_failure)
}

/// `config env list`: the `.env` table, sorted by key, secrets masked unless `--show-secrets`.
pub fn env_list(
    env: &env_file::Environment,
    show_secrets: bool,
) -> Result<CommandOutput, CliError> {
    let values = env.file_values();

    if values.is_empty() {
        return Ok(CommandOutput::print(vec![
            "No .env entries found".to_owned(),
        ]));
    }

    let lines = values
        .iter()
        .map(|(key, value)| {
            let display = if show_secrets || !env_file::is_secret_key(key) {
                value.clone()
            } else {
                env_file::mask_secret_value(value)
            };
            format!("{key}={display}")
        })
        .collect();

    Ok(CommandOutput::print(lines))
}

/// `config env get <key>`: one masked value, or the capture's two refusals.
pub fn env_get(
    env: &env_file::Environment,
    key: &str,
    show_secrets: bool,
) -> Result<CommandOutput, CliError> {
    let key = key.trim();

    if !env_file::is_supported_key(key) {
        return Err(CliError::reported_line(format!(
            "Unsupported env key: {key}"
        )));
    }

    let Some(value) = env.file(key) else {
        return Err(CliError::reported_line(format!("Env key not set: {key}")));
    };

    let display = if show_secrets || !env_file::is_secret_key(key) {
        value.to_owned()
    } else {
        env_file::mask_secret_value(value)
    };

    Ok(CommandOutput::print(vec![display]))
}

/// `config env set <key> <value>`: validate the pair, then replace or append the line.
pub fn env_set(cwd: &Path, key: &str, value: &str) -> Result<CommandOutput, CliError> {
    let key = key.trim();

    if !env_file::is_supported_key(key) {
        return Err(CliError::reported_line(format!(
            "Unsupported env key: {key}"
        )));
    }

    if let Some(issue) = env_file::validate_pair(key, value) {
        return Err(CliError::reported_line(issue));
    }

    let path = cwd.join(".env");
    let content = std::fs::read_to_string(&path).unwrap_or_default();
    let next = env_file::upsert_value(&content, key, value);
    std::fs::write(&path, next).map_err(|error| {
        CliError::Config(format!("unable to write {}: {error}", path.display()))
    })?;

    Ok(CommandOutput::print(vec![format!("Updated {key}")]))
}

/// `config env validate`: the label-form finding lines, or the confirmation.
pub fn env_validate(env: &env_file::Environment) -> Result<CommandOutput, CliError> {
    let issues = env_file::validate_values(env.file_values());

    if issues.is_empty() {
        return Ok(CommandOutput::print(vec![
            "Environment settings are valid".to_owned(),
        ]));
    }

    let mut lines = vec!["Environment validation failed:".to_owned()];
    lines.extend(
        issues.iter().map(|(key, message)| {
            format!("- {} ({key}): {message}", env_file::category_label(key))
        }),
    );

    Err(CliError::Reported {
        lines,
        exit_code: 1,
    })
}

/// `JSON.stringify(value, null, 2)`, with a bigint rendered as its digits.
pub fn to_json(value: &Value) -> Result<String, CliError> {
    let json = serde_json::to_value(value).map_err(|error| CliError::Config(error.to_string()))?;
    serde_json::to_string_pretty(&json).map_err(|error| CliError::Config(error.to_string()))
}

/// The capture's `serialize`: a string verbatim, `null` as `null`, everything else as YAML with
/// the trailing newline trimmed.
pub fn serialize(value: &Value) -> Result<String, CliError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Null => Ok("null".to_owned()),
        other => {
            let rendered = serde_yaml::to_string(other)
                .map_err(|error| CliError::Config(error.to_string()))?;
            Ok(rendered.trim_end().to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn a_string_serialises_verbatim_and_null_as_null() {
        assert_eq!(serialize(&Value::String("abc".to_owned())).unwrap(), "abc");
        assert_eq!(serialize(&Value::Null).unwrap(), "null");
    }

    #[test]
    fn a_number_serialises_as_yaml() {
        let value: Value = serde_yaml::from_str("2048").unwrap();
        assert_eq!(serialize(&value).unwrap(), "2048");
    }

    #[test]
    fn numbers_compare_by_value_not_variant() {
        let fifty: Value = serde_yaml::from_str("50").unwrap();
        let fifty_float: Value = serde_yaml::from_str("50.0").unwrap();
        assert!(same_value(&fifty, &fifty_float));
        assert!(same_value(&fifty_float, &fifty));
        let sixty: Value = serde_yaml::from_str("60.0").unwrap();
        assert!(!same_value(&fifty, &sixty));
        // A large integer compares exactly through `u64`, never rounded the way an `as f64`
        // cast would: `2^53 + 1` and `2^53 + 2` both round to `9007199254740992.0` as f64.
        let big: Value = serde_yaml::from_str("9007199254740993").unwrap();
        let big_plus: Value = serde_yaml::from_str("9007199254740994").unwrap();
        assert!(!same_value(&big, &big_plus));
    }

    #[test]
    fn the_value_types_parse_by_their_names() {
        assert_eq!(ValueType::parse("inferred"), Some(ValueType::Inferred));
        assert_eq!(ValueType::parse("json"), Some(ValueType::Json));
        assert_eq!(ValueType::parse("yaml"), None);
    }

    /// The three `config env` readers answer the `Environment` they are handed, never a fresh read
    /// of `<cwd>/.env`. Each assertion fails differently when a reader reloads:
    ///
    /// - `env_list` prints the empty table's `No .env entries found` instead of the two lines;
    /// - `env_get` answers `Env key not set: SECRET`, which the `unwrap` turns into a panic;
    /// - `env_validate` answers `Environment settings are valid` for an empty file, so the table
    ///   carries a line only a real parse would refuse — `WORKER_COUNT=notanumber` — and a reload
    ///   would return `Ok` where the assertion demands the `Reported` refusal.
    #[test]
    fn the_env_readers_answer_the_environment_they_are_handed() {
        let env = env_file::Environment::from_values(std::collections::BTreeMap::from([
            ("SECRET".to_owned(), "abcdef".to_owned()),
            ("WORKER_COUNT".to_owned(), "notanumber".to_owned()),
        ]));

        assert_eq!(
            env_list(&env, true).unwrap().lines,
            vec!["SECRET=abcdef", "WORKER_COUNT=notanumber"]
        );
        assert_eq!(
            env_list(&env, false).unwrap().lines,
            vec!["SECRET=ab***ef", "WORKER_COUNT=notanumber"]
        );
        assert_eq!(env_get(&env, "SECRET", true).unwrap().lines, vec!["abcdef"]);
        // A refused environment is the error arm, whose lines are the finding the capture prints.
        let CliError::Reported { lines, exit_code } = env_validate(&env).unwrap_err() else {
            panic!("a refused environment is Reported");
        };
        assert_eq!(exit_code, 1);
        assert_eq!(
            lines,
            vec![
                "Environment validation failed:",
                "- WORKER COUNT (WORKER_COUNT): WORKER_COUNT must be an integer"
            ]
        );
    }

    /// `effective_settings` renders a fit finding through `fit_failure`, which escapes it once:
    /// a message carrying a newline stays one physical line with the escape spelled, not
    /// doubled (`Issue::Display` stays verbatim, ADR 0022 D4, #1473).
    #[test]
    fn effective_settings_escapes_a_fit_issue_that_carries_a_newline() {
        let issue =
            nostream_config::Issue::new("network.maxPayloadSize", "must not be negative\nforged");
        let rendered = fit_failure(issue).to_string();

        assert_eq!(
            rendered.lines().count(),
            1,
            "one physical line: {rendered:?}"
        );
        assert!(
            rendered.contains("must not be negative\\nforged"),
            "the newline is spelled: {rendered:?}"
        );
        assert!(
            !rendered.chars().any(char::is_control),
            "no raw control character: {rendered:?}"
        );
        assert!(
            !rendered.contains("must not be negative\\\\nforged"),
            "the escape is not doubled: {rendered:?}"
        );
    }
}
