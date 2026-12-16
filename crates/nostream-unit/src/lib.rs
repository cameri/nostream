//! One surface's declaration, checked against the four things that drift apart:
//! its tests, the layers its code imports, the paths it must not reach, and the
//! preview fragment it deploys.
//!
//! The declaration is a `*.unit.toml` beside the code. `unit-check` enforces, in
//! this order and stopping at the first failure:
//!
//! 1. story ↔ test — every `[[story]]` names a test in the list for its `target`,
//!    and every test in every supplied list is named by a story;
//! 2. capability ↔ code — the surface's imports and path expressions are classified
//!    into the egress, db and config layers, and a use of a layer the declaration does
//!    not cover fails (a declared capability that nothing uses warns);
//! 3. deny ↔ code — a `[[deny]]` path fails when the source imports it or names it
//!    as a path expression, so a call, an import and a bare reference are one rule;
//! 4. capability ↔ preview — the compose fragment is generated from
//!    `[capabilities]`, never written by hand, and a difference fails.
//!
//! Nothing here reads the network, shells out, or needs a running crate: the test
//! list is a file the caller produced with `cargo test -- --list`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

mod imports;

/// One `*.unit.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    pub surface: Surface,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub story: Vec<Story>,
    pub proof: Proof,
    #[serde(default)]
    pub deny: Vec<Deny>,
}

/// The seam the unit describes: one crate's module and its public symbol.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Surface {
    pub name: String,
    #[serde(rename = "crate")]
    pub krate: String,
    pub module: String,
    pub symbol: String,
}

/// What the surface may reach. Each entry is an import path, or a prefix of one,
/// so `[capabilities].egress` and a `use` line can be compared without a second
/// place that maps a name to a crate.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    #[serde(default)]
    pub egress: Vec<String>,
    #[serde(default)]
    pub db: Vec<String>,
    #[serde(default)]
    pub config: Vec<String>,
}

/// One path the surface must not reach, and the message a match carries. The rule is
/// the path expression: importing it, calling it and naming it are one occurrence.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deny {
    pub path: String,
    pub message: String,
}

/// One given/when/then, bound to the test that proves it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Story {
    pub name: String,
    /// The cargo test target the test lives in: a lib target's name, or the
    /// file stem of an integration test (`nip05_verify` for `tests/nip05_verify.rs`).
    pub target: String,
    /// The test's name exactly as `cargo test -- --list` prints it.
    pub test: String,
    pub given: String,
    #[serde(rename = "when")]
    pub when_text: String,
    pub then: String,
}

/// The command that proves the stories, and the line that proves it ran.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub command: String,
    pub expect: String,
}

/// Why a check did not pass.
#[derive(Debug)]
pub enum Failure {
    /// The declaration or an input file cannot be used (exit 2).
    Invalid(String),
    /// A comparison failed (exit 1).
    Check(String),
}

impl Failure {
    /// The exit code this failure maps to.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Invalid(_) => 2,
            Self::Check(_) => 1,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Check(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for Failure {}

/// What a passing check measured.
#[derive(Debug)]
pub struct Report {
    pub stories: usize,
    pub tests: usize,
    pub targets: usize,
    pub capabilities: usize,
    pub denials: usize,
    pub warnings: Vec<String>,
}

impl Report {
    /// The line a passing run prints.
    pub fn ok_line(&self, unit: &Unit, preview: &Path) -> String {
        format!(
            "unit \"{}\": ok — {} stories / {} tests across {} target{}; {} capabilities; {} forbidden path{}; {} matches",
            unit.surface.name,
            self.stories,
            self.tests,
            self.targets,
            if self.targets == 1 { "" } else { "s" },
            self.capabilities,
            self.denials,
            if self.denials == 1 { "" } else { "s" },
            preview.display(),
        )
    }
}

/// Read and validate one declaration.
pub fn load_unit(path: &Path) -> Result<Unit, Failure> {
    let text = fs::read_to_string(path)
        .map_err(|error| Failure::Invalid(format!("cannot read {}: {error}", path.display())))?;
    let unit: Unit = toml::from_str(&text)
        .map_err(|error| Failure::Invalid(format!("cannot parse {}: {error}", path.display())))?;
    validate(&unit, path)?;
    Ok(unit)
}

fn validate(unit: &Unit, path: &Path) -> Result<(), Failure> {
    let invalid = |message: String| Failure::Invalid(format!("{}: {message}", path.display()));

    for (field, value) in [
        ("surface.name", &unit.surface.name),
        ("surface.crate", &unit.surface.krate),
        ("surface.module", &unit.surface.module),
        ("surface.symbol", &unit.surface.symbol),
        ("proof.command", &unit.proof.command),
        ("proof.expect", &unit.proof.expect),
    ] {
        if value.trim().is_empty() {
            return Err(invalid(format!("{field} is empty")));
        }
    }

    if unit.story.is_empty() {
        return Err(invalid(
            "no [[story]] entries: a unit with no story declares nothing to check".to_owned(),
        ));
    }

    let mut names = BTreeSet::new();
    let mut bound = BTreeSet::new();

    for story in &unit.story {
        for (field, value) in [
            ("name", &story.name),
            ("target", &story.target),
            ("test", &story.test),
            ("given", &story.given),
            ("when", &story.when_text),
            ("then", &story.then),
        ] {
            if value.trim().is_empty() {
                return Err(invalid(format!(
                    "story \"{}\": {field} is empty",
                    story.name
                )));
            }
        }

        if !names.insert(story.name.as_str()) {
            return Err(invalid(format!("two stories are named \"{}\"", story.name)));
        }

        if !bound.insert((story.target.as_str(), story.test.as_str())) {
            return Err(invalid(format!(
                "two stories claim the test \"{}\" in target \"{}\"",
                story.test, story.target
            )));
        }
    }

    let mut declared = BTreeSet::new();

    for (layer, entries) in layers_of(&unit.capabilities) {
        for entry in entries {
            if entry.trim().is_empty() {
                return Err(invalid(format!(
                    "[capabilities].{layer} contains an empty entry"
                )));
            }
            if entry.contains(char::is_whitespace) {
                return Err(invalid(format!(
                    "[capabilities].{layer} entry \"{entry}\" contains whitespace; an entry is an import path, not prose"
                )));
            }
            if !declared.insert((layer, entry.as_str())) {
                return Err(invalid(format!(
                    "[capabilities].{layer} declares \"{entry}\" twice"
                )));
            }
        }
    }

    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
    for (layer, entries) in layers_of(&unit.capabilities) {
        for entry in entries {
            if let Some(other) = seen.insert(entry.as_str(), layer) {
                return Err(invalid(format!(
                    "\"{entry}\" is declared under both [capabilities].{other} and [capabilities].{layer}"
                )));
            }
        }
    }

    let mut denied = BTreeSet::new();

    for entry in &unit.deny {
        if entry.path.trim().is_empty() {
            return Err(invalid("a [[deny]] entry has an empty path".to_owned()));
        }

        if entry.path.contains(char::is_whitespace) {
            return Err(invalid(format!(
                "[[deny]] path \"{}\" contains whitespace; a path is written without it",
                entry.path
            )));
        }

        if entry.message.trim().is_empty() {
            return Err(invalid(format!(
                "[[deny]] entry \"{}\" has an empty message",
                entry.path
            )));
        }

        if !denied.insert(entry.path.as_str()) {
            return Err(invalid(format!(
                "[[deny]] declares \"{}\" twice",
                entry.path
            )));
        }
    }

    Ok(())
}

fn layers_of(capabilities: &Capabilities) -> [(&'static str, &[String]); 3] {
    [
        ("egress", capabilities.egress.as_slice()),
        ("db", capabilities.db.as_slice()),
        ("config", capabilities.config.as_slice()),
    ]
}

/// Read a `cargo test -- --list` capture. Blank lines and the summary line
/// (`7 tests, 0 benchmarks`) are ignored; a line that is neither a `: test` entry
/// nor a summary is an error, so a list produced by the wrong command cannot pass.
pub fn read_test_list(path: &Path) -> Result<Vec<String>, Failure> {
    let text = fs::read_to_string(path)
        .map_err(|error| Failure::Invalid(format!("cannot read {}: {error}", path.display())))?;
    let mut tests = Vec::new();

    for (index, line) in text.lines().enumerate() {
        let line = line.trim();

        if line.is_empty() || is_cargo_summary(line) || line.ends_with(": benchmark") {
            continue;
        }

        match line.strip_suffix(": test") {
            Some(test) if !test.is_empty() => tests.push(test.to_owned()),
            _ => {
                return Err(Failure::Invalid(format!(
                    "{}:{}: not a `cargo test -- --list` line: \"{line}\"",
                    path.display(),
                    index + 1
                )));
            }
        }
    }

    Ok(tests)
}

fn is_cargo_summary(line: &str) -> bool {
    let Some((tests, benchmarks)) = line.split_once(", ") else {
        return false;
    };

    let tests = tests
        .strip_suffix(" tests")
        .or_else(|| tests.strip_suffix(" test"));
    let benchmarks = benchmarks
        .strip_suffix(" benchmarks")
        .or_else(|| benchmarks.strip_suffix(" benchmark"));

    match (tests, benchmarks) {
        (Some(tests), Some(benchmarks)) => {
            tests.chars().all(|character| character.is_ascii_digit())
                && benchmarks
                    .chars()
                    .all(|character| character.is_ascii_digit())
        }
        _ => false,
    }
}

/// Run the four checks in order, stopping at the first failure.
pub fn check(
    unit: &Unit,
    unit_path: &Path,
    test_lists: &BTreeMap<String, Vec<String>>,
    source: &Path,
    preview: &Path,
) -> Result<Report, Failure> {
    let tests = check_stories(unit, test_lists)?;
    let sources = load_sources(source)?;
    let expressions = scan_path_expressions(&sources);
    let (capabilities, warnings) = check_capabilities(unit, &sources, &expressions, source)?;
    let denials = check_denials(unit, &sources, &expressions)?;
    check_preview(unit, unit_path, preview)?;

    Ok(Report {
        stories: unit.story.len(),
        tests,
        targets: test_lists.len(),
        capabilities,
        denials,
        warnings,
    })
}

fn check_stories(
    unit: &Unit,
    test_lists: &BTreeMap<String, Vec<String>>,
) -> Result<usize, Failure> {
    let mut listed: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();

    for (target, tests) in test_lists {
        listed
            .entry(target.as_str())
            .or_default()
            .extend(tests.iter().map(String::as_str));
    }

    for story in &unit.story {
        let Some(tests) = listed.get(story.target.as_str()) else {
            return Err(Failure::Check(format!(
                "story \"{}\" names target \"{}\", but no --test-list was supplied for it; pass --test-list {}=<file>",
                story.name, story.target, story.target
            )));
        };

        if !tests.contains(story.test.as_str()) {
            return Err(Failure::Check(format!(
                "story \"{}\" names \"{}\", which target \"{}\" does not list",
                story.name, story.test, story.target
            )));
        }
    }

    let mut tests = 0;

    for (target, names) in &listed {
        tests += names.len();

        for name in names {
            let claimed = unit
                .story
                .iter()
                .any(|story| story.target == *target && story.test == *name);

            if !claimed {
                return Err(Failure::Check(format!(
                    "test \"{name}\" in target \"{target}\" has no story; add a [[story]] whose test is \"{name}\""
                )));
            }
        }
    }

    Ok(tests)
}

fn check_capabilities(
    unit: &Unit,
    sources: &[SourceFile],
    expressions: &[PathExpression],
    source: &Path,
) -> Result<(usize, Vec<String>), Failure> {
    let imports = scan_imports(sources, false);
    let mut warnings = Vec::new();

    for (layer, entries) in layers_of(&unit.capabilities) {
        for entry in entries {
            let used = imports
                .iter()
                .any(|import| import.layer == Some(layer) && path_starts_with(&import.path, entry))
                || expressions.iter().any(|expression| {
                    expression.path.len() > 1
                        && expression.path.first().and_then(|root| layer_of(root)) == Some(layer)
                        && path_starts_with(&expression.path, entry)
                });

            if !used {
                warnings.push(format!(
                    "[capabilities].{layer} declares \"{entry}\", which no import or path expression in {} uses (warning)",
                    source.display()
                ));
            }
        }
    }

    for import in &imports {
        let Some(layer) = import.layer else {
            continue;
        };

        let Some((_, entries)) = layers_of(&unit.capabilities)
            .into_iter()
            .find(|(name, _)| *name == layer)
        else {
            continue;
        };

        let covered = entries
            .iter()
            .any(|entry| path_starts_with(&import.path, entry));

        if !covered {
            let root = import.path.first().map(String::as_str).unwrap_or_default();
            return Err(Failure::Check(format!(
                "capability \"{layer}\" is used but not declared: {}:{} imports {} (`{}`); declare \"{root}\" under [capabilities].{layer}",
                import.file.display(),
                import.line,
                import.path.join("::"),
                import.text,
            )));
        }
    }

    for expression in expressions {
        if expression.path.len() < 2 {
            continue;
        }

        let Some(root) = expression.path.first() else {
            continue;
        };
        let Some(layer) = layer_of(root) else {
            continue;
        };

        let Some((_, entries)) = layers_of(&unit.capabilities)
            .into_iter()
            .find(|(name, _)| *name == layer)
        else {
            continue;
        };

        let covered = entries
            .iter()
            .any(|entry| path_starts_with(&expression.path, entry));

        if !covered {
            let text = source_line_text(sources, &expression.file, expression.line);
            return Err(Failure::Check(format!(
                "capability \"{layer}\" is used but not declared: {}:{} uses {} (`{text}`); declare \"{root}\" under [capabilities].{layer}",
                expression.file.display(),
                expression.line,
                expression.path.join("::"),
            )));
        }
    }

    Ok((
        layers_of(&unit.capabilities)
            .into_iter()
            .map(|(_, entries)| entries.len())
            .sum(),
        warnings,
    ))
}

/// One occurrence of a forbidden path, so the first one can be reported.
struct Denial {
    file: PathBuf,
    line: usize,
    text: String,
    path: String,
    message: String,
}

/// The number of `[[deny]]` entries, or the failure naming the first occurrence in the
/// source: ordered by file path, then by line, so one tree always reports the same one.
///
/// shortcut: the scan reads the files under `--source` only, so a module pulled in by
/// `include!` from outside it, or a macro in another crate that expands to the path, is not
/// seen; upgrade when either form appears in a declared surface's tree.
fn check_denials(
    unit: &Unit,
    sources: &[SourceFile],
    expressions: &[PathExpression],
) -> Result<usize, Failure> {
    if unit.deny.is_empty() {
        return Ok(0);
    }

    // Every expanded path, internal roots included: the import scan drops them because a
    // capability names a crate the surface consumes, while a deny entry prohibits a path
    // expression wherever it is rooted.
    let imports = scan_imports(sources, true);
    let externs: BTreeMap<&Path, Vec<ExternBinding>> = sources
        .iter()
        .map(|source| (source.path.as_path(), extern_crate_bindings(&source.code)))
        .collect();
    let mut found = Vec::new();

    for deny in &unit.deny {
        for import in &imports {
            let resolved = externs
                .get(import.file.as_path())
                .map_or(Cow::Borrowed(import.path.as_slice()), |bindings| {
                    resolve_extern_path(&import.path, bindings, import.position)
                });

            if path_starts_with(&resolved, &deny.path) {
                found.push(Denial {
                    file: import.file.clone(),
                    line: import.line,
                    text: import.text.clone(),
                    path: deny.path.clone(),
                    message: deny.message.clone(),
                });
            }
        }

        for expression in expressions {
            let resolved = externs
                .get(expression.file.as_path())
                .map_or(Cow::Borrowed(expression.path.as_slice()), |bindings| {
                    resolve_extern_path(&expression.path, bindings, expression.position)
                });

            if path_starts_with(&resolved, &deny.path) {
                found.push(Denial {
                    file: expression.file.clone(),
                    line: expression.line,
                    text: source_line_text(sources, &expression.file, expression.line),
                    path: deny.path.clone(),
                    message: deny.message.clone(),
                });
            }
        }
    }

    found.sort_by(|left, right| (&left.file, left.line).cmp(&(&right.file, right.line)));

    let Some(first) = found.into_iter().next() else {
        return Ok(unit.deny.len());
    };

    Err(Failure::Check(format!(
        "forbidden path \"{}\" is used at {}:{}: {} — {}",
        first.path,
        first.file.display(),
        first.line,
        first.text,
        first.message,
    )))
}

/// The compose fragment `[capabilities]` generates: one environment binding per
/// declared capability, naming the variable and carrying no value. Its value comes
/// from the deployment's `.env`.
pub fn preview_fragment(unit: &Unit) -> Result<String, Failure> {
    let mut names = BTreeSet::new();

    for (_, entries) in layers_of(&unit.capabilities) {
        for entry in entries {
            if !names.insert(sanitise(entry)) {
                return Err(Failure::Invalid(format!(
                    "two capabilities generate the same binding \"NOSTREAM_CAP_{}\"; rename one entry",
                    sanitise(entry)
                )));
            }
        }
    }

    if names.is_empty() {
        return Ok(
            "# Generated by `unit-check preview` from [capabilities]. Do not edit by hand.\nservices:\n  nostreamd:\n    environment: {}\n"
                .to_owned(),
        );
    }

    let mut fragment = String::from(
        "# Generated by `unit-check preview` from [capabilities]. Do not edit by hand:\n\
         # `unit-check check` regenerates this file and fails on any difference.\n\
         # Each line binds a declared capability to an environment variable; the value\n\
         # comes from the deployment's .env, never from this file.\nservices:\n  nostreamd:\n    environment:\n",
    );

    for (layer, entries) in layers_of(&unit.capabilities) {
        if entries.is_empty() {
            continue;
        }

        fragment.push_str(&format!("      # {layer}\n"));

        for entry in entries {
            let variable = format!("NOSTREAM_CAP_{}", sanitise(entry));
            fragment.push_str(&format!("      {variable}: ${{{variable}}}\n"));
        }
    }

    Ok(fragment)
}

fn sanitise(entry: &str) -> String {
    let mut name = String::new();
    let mut underscore = false;

    for character in entry.chars() {
        if character.is_ascii_alphanumeric() {
            name.push(character.to_ascii_uppercase());
            underscore = false;
        } else if !underscore {
            name.push('_');
            underscore = true;
        }
    }

    name.trim_matches('_').to_owned()
}

fn check_preview(unit: &Unit, unit_path: &Path, preview: &Path) -> Result<(), Failure> {
    let generated = preview_fragment(unit)?;
    let committed = match fs::read_to_string(preview) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Failure::Check(format!(
                "preview fragment is missing: {}; write it with `unit-check preview {} > {}`",
                preview.display(),
                unit_path.display(),
                preview.display()
            )));
        }
        Err(error) => {
            return Err(Failure::Invalid(format!(
                "cannot read {}: {error}",
                preview.display()
            )));
        }
    };

    let expected: Vec<&str> = generated.lines().collect();
    let found: Vec<&str> = committed.lines().collect();

    for index in 0..expected.len().max(found.len()) {
        let want = expected.get(index);
        let have = found.get(index);

        if want != have {
            return Err(Failure::Check(format!(
                "preview fragment is out of date: {}: line {} expected {:?}, found {:?}; regenerate it with `unit-check preview {} > {}`",
                preview.display(),
                index + 1,
                want.map_or("(end of file)".to_owned(), |line| (*line).to_owned()),
                have.map_or("(end of file)".to_owned(), |line| (*line).to_owned()),
                unit_path.display(),
                preview.display()
            )));
        }
    }

    Ok(())
}

/// One `use` line, with the layer it belongs to when its root is a layer root.
#[derive(Debug)]
pub struct Import {
    pub file: PathBuf,
    pub line: usize,
    pub text: String,
    pub path: Vec<String>,
    pub layer: Option<&'static str>,
    pub position: usize,
}

struct Layer {
    name: &'static str,
    roots: &'static [&'static str],
}

/// The roots that belong to each layer. A `use` whose first segment is one of
/// these is a capability the declaration must cover; anything else (serde, tokio,
/// `nostream_core`) is an ordinary dependency.
const LAYERS: [Layer; 3] = [
    Layer {
        name: "egress",
        roots: &[
            "http_body_util",
            "hyper",
            "hyper_util",
            "hickory_resolver",
            "reqwest",
            "rustls",
            "tokio_rustls",
            "tokio_tungstenite",
            "trust_dns_resolver",
            "webpki_roots",
        ],
    },
    Layer {
        name: "db",
        roots: &[
            "diesel",
            "heed",
            "nostream_storage",
            "redis",
            "rusqlite",
            "sqlx",
            "tokio_postgres",
        ],
    },
    Layer {
        name: "config",
        roots: &["nostream_config"],
    },
];

fn layer_of(root: &str) -> Option<&'static str> {
    LAYERS
        .iter()
        .find(|layer| layer.roots.contains(&root))
        .map(|layer| layer.name)
}

fn path_starts_with(path: &[String], entry: &str) -> bool {
    let mut segments = entry.split("::");

    let Some(first) = segments.next() else {
        return false;
    };

    if path
        .first()
        .is_none_or(|actual| !identifiers_equal(actual, first))
    {
        return false;
    }

    let mut index = 1;

    for segment in segments {
        match path.get(index) {
            Some(actual) if identifiers_equal(actual, segment) => index += 1,
            _ => return false,
        }
    }

    true
}

fn strip_raw(identifier: &str) -> &str {
    identifier.strip_prefix("r#").unwrap_or(identifier)
}

fn identifiers_equal(left: &str, right: &str) -> bool {
    strip_raw(left) == strip_raw(right)
}

fn source_line_text(sources: &[SourceFile], file: &Path, line: usize) -> String {
    sources
        .iter()
        .find(|source| source.path.as_path() == file)
        .and_then(|source| source.text.lines().nth(line - 1))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// One path expression in the blanked source: every `::`-joined segment of a maximal
/// identifier chain, on the line the first segment starts. A `use` statement is not a
/// path expression here: the expanded-import scan already classifies every path it
/// imports, at item granularity, so skipping its span keeps `use` trees from failing as
/// their bare group prefix. Deny coverage of `use` statements is likewise carried by the
/// expanded-import scan, which reads the same statement anywhere in the source.
///
/// The deny check and the capability check share this one scan. Both compare a
/// declaration entry against a path prefix, so reading the text once keeps the two arms
/// from disagreeing about `::` whitespace, identifier boundaries, raw identifiers or the
/// line a split path starts on. Each arm applies its own root rule afterwards: deny keeps
/// every root, while capability classifies only a layer root and ignores a single-segment
/// path. The line text is looked up only when a match is reported, so a large file does
/// not pay a line scan per identifier.
struct PathExpression {
    file: PathBuf,
    line: usize,
    position: usize,
    path: Vec<String>,
}

/// Every path expression outside `use` statements in the tree, in file and character
/// order. Comments and string contents are already blanked in `source.code`; a raw
/// identifier is normalised by [`parse_segment`] before it reaches any comparison.
fn scan_path_expressions(sources: &[SourceFile]) -> Vec<PathExpression> {
    let mut found = Vec::new();

    for source in sources {
        let characters: Vec<char> = source.code.chars().collect();
        let line_starts = line_starts(&characters);
        let statements = scan_use_statements(source);
        let mut statement_index = 0;
        let mut index = 0;

        while index < characters.len() {
            while statement_index < statements.len() && statements[statement_index].end < index {
                statement_index += 1;
            }

            if let Some(statement) = statements.get(statement_index)
                && statement.start <= index
                && index <= statement.end
            {
                index = statement.end.saturating_add(1);
                continue;
            }

            if index > 0 && imports::is_identifier_character(characters[index - 1]) {
                index += 1;
                continue;
            }

            let Some((path, end)) = parse_path(&characters, index) else {
                index += 1;
                continue;
            };

            found.push(PathExpression {
                file: source.path.clone(),
                line: line_of(&line_starts, index),
                position: index,
                path,
            });
            index = end.max(index + 1);
        }
    }

    found
}

/// One identifier-led path at `index`: its first segment and every `::`-joined segment
/// after it, allowing whitespace around each `::`.
fn parse_path(characters: &[char], index: usize) -> Option<(Vec<String>, usize)> {
    let (first, mut end) = parse_segment(characters, index)?;
    let mut path = vec![first];

    loop {
        let separator = skip_whitespace(characters, end);

        if characters.get(separator) != Some(&':') || characters.get(separator + 1) != Some(&':') {
            break;
        }

        let next = skip_whitespace(characters, separator + 2);

        let Some((segment, segment_end)) = parse_segment(characters, next) else {
            break;
        };

        path.push(segment);
        end = segment_end;
    }

    Some((path, end))
}

/// One identifier segment, with a leading `r#` stripped so `r#validate_document` compares
/// as `validate_document`.
fn parse_segment(characters: &[char], index: usize) -> Option<(String, usize)> {
    let mut position = index;

    if characters.get(position) == Some(&'r')
        && characters.get(position + 1) == Some(&'#')
        && characters
            .get(position + 2)
            .is_some_and(|character| imports::is_identifier_character(*character))
    {
        position += 2;
    }

    let start = position;

    while characters
        .get(position)
        .is_some_and(|character| imports::is_identifier_character(*character))
    {
        position += 1;
    }

    (position > start).then(|| (characters[start..position].iter().collect(), position))
}

fn skip_whitespace(characters: &[char], mut index: usize) -> usize {
    while characters
        .get(index)
        .is_some_and(|character| character.is_whitespace())
    {
        index += 1;
    }

    index
}

/// One `extern crate name as alias;` binding, scoped to the brace block that contains it.
struct ExternBinding {
    alias: String,
    krate: String,
    scope_start: usize,
    scope_end: usize,
}

/// The innermost enclosing `{` for each character position, and the matching `}` for
/// each `{`. Unmatched braces stay `usize::MAX` and are treated as end-of-file.
fn brace_scopes(characters: &[char]) -> (Vec<usize>, Vec<usize>) {
    let mut enclosing = vec![usize::MAX; characters.len()];
    let mut closing = vec![usize::MAX; characters.len()];
    let mut stack = Vec::new();

    for (index, character) in characters.iter().enumerate() {
        enclosing[index] = stack.last().copied().unwrap_or(usize::MAX);

        match character {
            '{' => stack.push(index),
            '}' => {
                if let Some(open) = stack.pop() {
                    closing[open] = index;
                }
            }
            _ => {}
        }
    }

    (enclosing, closing)
}

/// `extern crate name as alias;` bindings in one blanked source, each kept inside the
/// module/block braces that declare it. Only `extern crate` items are read; an
/// `extern "C"` block has no `crate` keyword after it, so it binds nothing.
fn extern_crate_bindings(code: &str) -> Vec<ExternBinding> {
    let characters: Vec<char> = code.chars().collect();
    let (enclosing, closing) = brace_scopes(&characters);
    let mut bindings = Vec::new();
    let mut index = 0;

    while index < characters.len() {
        if !keyword_at(&characters, index, "extern") {
            index += 1;
            continue;
        }

        let after_extern = skip_whitespace(&characters, index + "extern".len());

        if !keyword_at(&characters, after_extern, "crate") {
            index += 1;
            continue;
        }

        let name_start = skip_whitespace(&characters, after_extern + "crate".len());

        let Some((name, name_end)) = parse_segment(&characters, name_start) else {
            index += 1;
            continue;
        };

        let mut cursor = skip_whitespace(&characters, name_end);
        let mut binding = name.clone();

        if keyword_at(&characters, cursor, "as") {
            let alias_start = skip_whitespace(&characters, cursor + "as".len());

            if let Some((alias, alias_end)) = parse_segment(&characters, alias_start) {
                binding = alias;
                cursor = skip_whitespace(&characters, alias_end);
            }
        }

        if characters.get(cursor) == Some(&';') {
            if binding != name {
                let open = enclosing[index];
                let (scope_start, scope_end) = if open == usize::MAX {
                    (0, characters.len())
                } else {
                    let close = closing[open];
                    (
                        open,
                        if close == usize::MAX {
                            characters.len()
                        } else {
                            close
                        },
                    )
                };

                bindings.push(ExternBinding {
                    alias: binding,
                    krate: name,
                    scope_start,
                    scope_end,
                });
            }

            index = cursor + 1;
        } else {
            index += 1;
        }
    }

    bindings
}

fn keyword_at(characters: &[char], index: usize, keyword: &str) -> bool {
    let length = keyword.chars().count();
    let end = index + length;

    end <= characters.len()
        && characters[index..end].iter().copied().eq(keyword.chars())
        && (index == 0 || !imports::is_identifier_character(characters[index - 1]))
        && !characters
            .get(end)
            .is_some_and(|character| imports::is_identifier_character(*character))
}

/// A path with the innermost `extern crate` alias enclosing `position` resolved at its
/// first segment. A nested module's alias never applies to a path outside its braces,
/// so it cannot shadow or erase a direct match in an outer scope.
fn resolve_extern_path<'a>(
    path: &'a [String],
    bindings: &[ExternBinding],
    position: usize,
) -> Cow<'a, [String]> {
    let Some(first) = path.first() else {
        return Cow::Borrowed(path);
    };

    let Some(binding) = bindings
        .iter()
        .filter(|binding| {
            binding.alias.as_str() == first.as_str()
                && binding.scope_start <= position
                && position <= binding.scope_end
        })
        .max_by_key(|binding| binding.scope_start)
    else {
        return Cow::Borrowed(path);
    };

    let mut resolved = Vec::with_capacity(path.len());
    resolved.push(binding.krate.clone());
    resolved.extend(path[1..].iter().cloned());
    Cow::Owned(resolved)
}

/// One source file, read once: its text and the text with comments and string contents
/// blanked, which is the form the import scan and the deny scan both read.
struct SourceFile {
    path: PathBuf,
    text: String,
    code: String,
}

/// Every `.rs` under `source` — or `source` itself — read and blanked once, in the walk's
/// order. `check` calls this once and hands the same text to the import scan and to every
/// `[[deny]]` entry, so the cost of a check does not grow with the number of entries.
fn load_sources(source: &Path) -> Result<Vec<SourceFile>, Failure> {
    let mut files = Vec::new();

    if source.is_dir() {
        collect_rust_files(source, &mut files)?;
        files.sort();
    } else {
        files.push(source.to_path_buf());
    }

    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).map_err(|error| {
                Failure::Invalid(format!("cannot read {}: {error}", path.display()))
            })?;
            // Comments and string contents are blanked before any scan, so a path that is
            // not code neither fails a prohibition nor satisfies a declaration.
            let code = imports::blank(&text);
            Ok(SourceFile { path, text, code })
        })
        .collect()
}

/// One `use` statement's characters, line, source text and tree body. The character span
/// is used by the expression scan to skip the whole statement: its tree paths are
/// classified by the expanded-import scan instead.
struct UseStatement {
    start: usize,
    end: usize,
    line: usize,
    text: String,
    body: String,
}

/// Every `use` statement in one source, in character order. A statement is found by its
/// `use` keyword rather than by the line it starts on, so the visibility in front of the
/// keyword may span lines like any other whitespace, and the statement ends at the next
/// `;` wherever that lands.
fn scan_use_statements(source: &SourceFile) -> Vec<UseStatement> {
    let characters: Vec<char> = source.code.chars().collect();
    let original: Vec<char> = source.text.chars().collect();
    let line_starts = line_starts(&characters);
    let mut found = Vec::new();
    let mut index = 0;

    while index < characters.len() {
        if !starts_use_keyword(&characters, index) {
            index += 1;
            continue;
        }

        // A keyword with no tree after it — `noop! { use }` — is a token, not a
        // statement: reading to the next `;` from it would swallow the import after it.
        let tree = characters[index + 3..]
            .iter()
            .position(|character| !character.is_whitespace())
            .map(|offset| index + 3 + offset);

        if !tree.is_some_and(|tree| starts_use_tree(characters[tree])) {
            index += 1;
            continue;
        }

        let start = statement_start(&characters, index);
        let end = characters[index..]
            .iter()
            .position(|character| *character == ';')
            .map_or(characters.len(), |offset| index + offset);

        // A `use` token inside a macro's input (or any other non-item context) can sit
        // before a later statement's semicolon; reading to that `;` would skip the code
        // between them. Only a span whose tree looks like a `use` tree — balanced braces
        // and no expression tokens — is a statement.
        if !is_use_tree_shaped(&characters[index + 3..end]) {
            index += 1;
            continue;
        }

        let body: String = characters[index + 3..end].iter().collect();
        let text = statement_text(&original, start, end);

        found.push(UseStatement {
            start,
            end,
            line: line_of(&line_starts, start),
            text,
            body,
        });
        index = end + 1;
    }

    found
}

/// Whether `characters` is the body of a `use` tree: identifiers (raw ones included),
/// `::`, `{}` balanced, `,`, `*` and whitespace, with no expression token or unmatched
/// brace. A macro's closing delimiter after `use harmless` leaves an unmatched `}` and a
/// later call brings `(`/`=`, so neither is mistaken for an import ending at the call's `;`.
fn is_use_tree_shaped(characters: &[char]) -> bool {
    let mut depth = 0usize;
    let mut index = 0;

    while index < characters.len() {
        let character = characters[index];

        if character.is_whitespace() || imports::is_identifier_character(character) {
            index += 1;
            continue;
        }

        match character {
            ':' | ',' | '*' => index += 1,
            '{' => {
                depth += 1;
                index += 1;
            }
            '}' => {
                if depth == 0 {
                    return false;
                }

                depth -= 1;
                index += 1;
            }
            '#' if index > 0
                && characters[index - 1] == 'r'
                && characters
                    .get(index + 1)
                    .is_some_and(|next| imports::is_identifier_character(*next)) =>
            {
                index += 1;
            }
            _ => return false,
        }
    }

    depth == 0
}

/// Every expanded `use` path in the tree. A path rooted at `crate`, `self`, `super`, `std`,
/// `core` or `alloc` is kept only when `include_internal` is set, which is the deny scan's
/// rule and not the capability scan's.
fn scan_imports(sources: &[SourceFile], include_internal: bool) -> Vec<Import> {
    let mut found = Vec::new();

    for source in sources {
        for statement in scan_use_statements(source) {
            for path in imports::expand(&statement.body) {
                if path.is_empty() || (!include_internal && is_internal(&path[0])) {
                    continue;
                }

                found.push(Import {
                    file: source.path.clone(),
                    line: statement.line,
                    text: statement.text.clone(),
                    layer: layer_of(&path[0]),
                    path,
                    position: statement.start,
                });
            }
        }
    }

    found
}

/// Whether the `use` keyword starts at `index`: the whole word, with an
/// identifier character neither before it nor after it.
///
/// shortcut: the keyword must be followed by whitespace, so the tight
/// `use::nostream_config::{…}` spelling is not read as a statement (rustc accepts
/// `use::std::fmt;`); upgrade when a declared surface spells a grouped import that
/// way.
fn starts_use_keyword(characters: &[char], index: usize) -> bool {
    characters[index..].starts_with(&['u', 's', 'e'])
        && (index == 0 || !imports::is_identifier_character(characters[index - 1]))
        && characters
            .get(index + 3)
            .is_none_or(|character| character.is_whitespace())
}

/// Whether `character` can begin a `use` tree: a path segment, an absolute
/// path's `::`, a group's `{` or a glob's `*`. A closing brace or a `;` after
/// the keyword means the keyword starts no statement.
fn starts_use_tree(character: char) -> bool {
    matches!(character, ':' | '{' | '*') || imports::is_identifier_character(character)
}

/// Where the statement whose `use` keyword is at `keyword` begins: the keyword
/// itself, or the visibility in front of it.
///
/// The visibility is parsed as the grammar Rust defines rather than matched as a
/// list of spellings: an optional `pub`, an optional parenthesised restriction
/// whose contents are opaque here (`crate`, `super`, `self`, `in path`), and any
/// whitespace between the parts. The walk reads characters, not lines, so a part
/// a newline separates is still part of the statement.
fn statement_start(characters: &[char], keyword: usize) -> usize {
    let mut index = before_whitespace(characters, keyword);

    if characters.get(index.wrapping_sub(1)) == Some(&')')
        && let Some(open) = matching_open_paren(characters, index - 1)
    {
        index = before_whitespace(characters, open);
    }

    if identifier_ends_at(characters, index, "pub") {
        index - "pub".len()
    } else {
        keyword
    }
}

/// `index` moved left over whitespace, so that `characters[index - 1]` is not.
fn before_whitespace(characters: &[char], mut index: usize) -> usize {
    while index > 0 && characters[index - 1].is_whitespace() {
        index -= 1;
    }

    index
}

/// Whether `identifier` ends at `index` as a whole word.
fn identifier_ends_at(characters: &[char], index: usize, identifier: &str) -> bool {
    let length = identifier.chars().count();

    index >= length
        && characters[index - length..index]
            .iter()
            .copied()
            .eq(identifier.chars())
        && (index == length || !imports::is_identifier_character(characters[index - length - 1]))
}

/// The `(` that matches the `)` at `close`, or `None` when the parenthesis is
/// unbalanced.
fn matching_open_paren(characters: &[char], close: usize) -> Option<usize> {
    let mut depth = 0;

    for index in (0..=close).rev() {
        match characters[index] {
            ')' => depth += 1,
            '(' => {
                depth -= 1;

                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }

    None
}

/// The character index at which each line begins.
fn line_starts(characters: &[char]) -> Vec<usize> {
    let mut starts = vec![0];

    for (index, character) in characters.iter().enumerate() {
        if *character == '\n' {
            starts.push(index + 1);
        }
    }

    starts
}

/// The one-based line that `index` falls on.
fn line_of(starts: &[usize], index: usize) -> usize {
    starts.partition_point(|start| *start <= index)
}

/// A statement as a reader writes it: the text from its first character to its
/// terminator, trimmed, with the lines it spans joined by one space.
fn statement_text(original: &[char], start: usize, end: usize) -> String {
    original
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .collect::<String>()
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned()
}

fn is_internal(root: &str) -> bool {
    matches!(root, "crate" | "self" | "super" | "std" | "core" | "alloc")
}

fn collect_rust_files(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), Failure> {
    let entries = fs::read_dir(directory).map_err(|error| {
        Failure::Invalid(format!("cannot read {}: {error}", directory.display()))
    })?;

    for entry in entries {
        let entry = entry.map_err(|error| {
            Failure::Invalid(format!("cannot read {}: {error}", directory.display()))
        })?;
        let path = entry.path();

        if path.is_dir() {
            collect_rust_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }

    Ok(())
}
