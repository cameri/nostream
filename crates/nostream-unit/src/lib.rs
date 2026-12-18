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
    let paths = scan_paths(&sources);
    let (capabilities, warnings) = check_capabilities(unit, &sources, &paths, source)?;
    let denials = check_denials(unit, &sources, paths)?;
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
    paths: &Paths,
    source: &Path,
) -> Result<(usize, Vec<String>), Failure> {
    let imports = &paths.imports;
    let expressions = &paths.expressions;
    let mut warnings = Vec::new();

    for (layer, entries) in layers_of(&unit.capabilities) {
        for entry in entries {
            let used = imports.iter().any(|item| {
                item.import.layer == Some(layer) && path_starts_with(&item.import.path, entry)
            }) || expressions.iter().any(|expression| {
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

    for ScopedImport { import, .. } in imports {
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
fn check_denials(unit: &Unit, sources: &[SourceFile], mut paths: Paths) -> Result<usize, Failure> {
    if unit.deny.is_empty() {
        return Ok(0);
    }

    paths.retain_type_bindings();
    let externs: BTreeMap<&Path, BTreeMap<String, String>> = sources
        .iter()
        .map(|source| (source.path.as_path(), extern_crate_bindings(&source.code)))
        .collect();
    let mut found = Vec::new();

    for deny in &unit.deny {
        for (index, item) in paths.imports.iter().enumerate() {
            let import = &item.import;
            if paths.denied(
                &import.path,
                item.scope,
                Some(index),
                &externs[import.file.as_path()],
                &deny.path,
            ) {
                found.push(Denial {
                    file: import.file.clone(),
                    line: import.line,
                    text: import.text.clone(),
                    path: deny.path.clone(),
                    message: deny.message.clone(),
                });
            }
        }

        for expression in &paths.expressions {
            if paths.denied(
                &expression.path,
                expression.scope,
                None,
                &externs[expression.file.as_path()],
                &deny.path,
            ) {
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
    path: Vec<String>,
    scope: Option<usize>,
}

struct ScopedImport {
    import: Import,
    scope: Option<usize>,
    glob: bool,
}

#[derive(Default)]
struct Scope {
    parent: Option<usize>,
    module: bool,
    associated_items: bool,
    /// Possible import indices across configurations. A local type has no indices.
    bindings: BTreeMap<String, Vec<usize>>,
    /// Glob imports visible in this scope.
    globs: Vec<usize>,
    /// Local modules declared in this scope, by name, with their body scopes.
    modules: BTreeMap<String, Vec<usize>>,
    /// The module name carried while a module body scope is opened.
    module_name: Option<String>,
}

#[derive(Default)]
struct Paths {
    imports: Vec<ScopedImport>,
    expressions: Vec<PathExpression>,
    scopes: Vec<Scope>,
}

impl Paths {
    fn module(&self, mut scope: usize) -> usize {
        while !self.scopes[scope].module
            && let Some(parent) = self.scopes[scope].parent
        {
            scope = parent;
        }
        scope
    }

    /// Resolve `self`, `super` and `crate` to the scope their path starts in.
    fn strip_prefix<'a>(
        &self,
        mut scope: usize,
        mut path: &'a [String],
    ) -> Option<(usize, &'a [String])> {
        match path.first()?.as_str() {
            "self" => {
                scope = self.module(scope);
                path = &path[1..];
            }
            "crate" => {
                while let Some(parent) = self.scopes[scope].parent {
                    scope = parent;
                }
                path = &path[1..];
            }
            "super" => {
                scope = self.module(scope);
                while path.first().is_some_and(|name| name == "super") {
                    scope = self.module(self.scopes[scope].parent?);
                    path = &path[1..];
                }
            }
            _ => {}
        }
        Some((scope, path))
    }

    /// A qualified path starts in the named module, bypassing block-local bindings.
    fn binding<'a>(
        &self,
        scope: usize,
        path: &'a [String],
        seen: &[usize],
    ) -> Option<(&[usize], &'a [String])> {
        let (mut scope, path) = self.strip_prefix(scope, path)?;
        let (name, suffix) = path.split_first()?;
        loop {
            let current = &self.scopes[scope];
            // Skip the import being resolved, keeping other bindings of the
            // same name. A local type still stops the search.
            if let Some(indices) = current.bindings.get(name)
                && (indices.is_empty() || indices.iter().any(|index| !seen.contains(index)))
            {
                return Some((indices, suffix));
            }
            if current.module {
                return None;
            }
            scope = current.parent?;
        }
    }

    /// Whether a glob import from a local module is known not to export `name`.
    fn local_glob_exports(&self, scope: usize, path: &[String], name: &str) -> Option<bool> {
        let [module_name] = path else {
            return None;
        };
        let mut current = Some(scope);
        while let Some(scope) = current {
            if let Some(modules) = self.scopes[scope].modules.get(module_name) {
                return Some(modules.iter().any(|&module| {
                    let scope = &self.scopes[module];
                    scope.bindings.contains_key(name) || !scope.globs.is_empty()
                }));
            }
            if self.scopes[scope].bindings.contains_key(module_name) || self.scopes[scope].module {
                return None;
            }
            current = self.scopes[scope].parent;
        }
        None
    }

    fn glob_may_supply(&self, index: usize, name: &str) -> bool {
        let item = &self.imports[index];
        let Some(scope) = item.scope else {
            return true;
        };
        self.local_glob_exports(scope, &item.import.path, name) != Some(false)
    }

    /// Globs in the nearest scope that can supply `name`. A closer glob from
    /// the scanned file shadows an outer one; an inner glob known not to export
    /// the name leaves the outer lookup reachable.
    fn glob_candidates(&self, mut scope: usize, name: &str) -> Vec<usize> {
        loop {
            let candidates: Vec<usize> = self.scopes[scope]
                .globs
                .iter()
                .copied()
                .filter(|&index| self.glob_may_supply(index, name))
                .collect();
            if !candidates.is_empty() {
                return candidates;
            }
            if self.scopes[scope].module {
                return Vec::new();
            }
            let Some(parent) = self.scopes[scope].parent else {
                return Vec::new();
            };
            scope = parent;
        }
    }

    /// Follow every alternative at the nearest scope. The scan reads all cfg
    /// branches, so source order cannot choose which import is in effect.
    fn any_path(
        &self,
        path: &[String],
        scope: Option<usize>,
        origin: Option<usize>,
        matches: impl Fn(&[String], Option<&[usize]>) -> bool,
    ) -> bool {
        let mut pending = vec![(
            Cow::Borrowed(path),
            scope,
            origin.into_iter().collect::<Vec<_>>(),
            true,
        )];
        let mut expanded = BTreeSet::new();
        while let Some((path, scope, seen, allow_globs)) = pending.pop() {
            let binding = scope.and_then(|scope| self.binding(scope, &path, &seen));
            if matches(&path, binding.map(|(indices, _)| indices)) {
                return true;
            }
            if let Some((indices, suffix)) = binding {
                for &index in indices {
                    // Conditional aliases can converge on the same path.
                    if seen.contains(&index)
                        || (indices.len() > 1 && !expanded.insert((index, suffix.to_vec())))
                    {
                        continue;
                    }
                    let mut chain = seen.clone();
                    chain.push(index);
                    let item = &self.imports[index];
                    let next = [&item.import.path[..], suffix].concat();
                    pending.push((Cow::Owned(next), item.scope, chain, allow_globs));
                }
                continue;
            }
            if !allow_globs {
                continue;
            }
            let Some(scope) = scope else {
                continue;
            };
            let Some((base_scope, rest)) = self.strip_prefix(scope, &path) else {
                continue;
            };
            let Some(first) = rest.first().map(String::as_str) else {
                continue;
            };
            for index in self.glob_candidates(base_scope, first) {
                if seen.contains(&index) {
                    continue;
                }
                let item = &self.imports[index];
                let mut expanded = item.import.path.clone();
                expanded.extend_from_slice(rest);
                let mut chain = seen.clone();
                chain.push(index);
                pending.push((Cow::Owned(expanded), item.scope, chain, false));
            }
        }
        false
    }

    /// Only classify a library export after resolving its root. For example,
    /// after `use std as core`, `core::env` names the standard environment module.
    fn retain_type_bindings(&mut self) {
        // Removing a macro can expose the root of another import. Each pass
        // either removes at least one binding or finishes.
        loop {
            let keep: Vec<bool> = self
                .imports
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    self.any_path(
                        &item.import.path,
                        item.scope,
                        Some(index),
                        |path, binding| match binding {
                            Some(indices) => indices.is_empty(),
                            None => !imports::outside_type_namespace(path),
                        },
                    )
                })
                .collect();
            let mut removed = false;
            for scope in &mut self.scopes {
                scope.bindings.retain(|_, indices| {
                    if indices.is_empty() {
                        return true;
                    }
                    let count = indices.len();
                    indices.retain(|&index| keep[index]);
                    removed |= indices.len() < count;
                    !indices.is_empty()
                });
            }
            if !removed {
                break;
            }
        }
    }

    /// A glob imports the immediate children of its module. A named import only
    /// reaches a child when another path qualifies it through that binding.
    /// A qualified expression or import path reaches further through an ancestor
    /// glob. An absolute path starts with `::` and has no local scope to look up.
    fn denied(
        &self,
        path: &[String],
        scope: Option<usize>,
        origin: Option<usize>,
        externs: &BTreeMap<String, String>,
        entry: &str,
    ) -> bool {
        let glob = origin.is_some_and(|index| self.imports[index].glob);
        let matches = |path: &[String]| {
            let resolved = resolve_extern_path(path, externs);
            path_starts_with(&resolved, entry)
                || (glob
                    && entry.rsplit_once("::").is_some_and(|(parent, _)| {
                        resolved.len() == parent.split("::").count()
                            && path_starts_with(&resolved, parent)
                    }))
        };
        if path.len() < 2 && !glob {
            return matches(path);
        }
        self.any_path(path, scope, origin, |path, _| matches(path))
    }
}

/// Collect the bindings before checking paths: Rust items are visible throughout
/// their block, including before the `use`. A nested module starts a fresh scope.
fn scan_paths(sources: &[SourceFile]) -> Paths {
    let mut found = Paths::default();

    for source in sources {
        let characters: Vec<char> = source.code.chars().collect();
        let line_starts = line_starts(&characters);
        let statements = scan_use_statements(source);
        let mut statement_index = 0;
        let mut index = 0;
        let mut scope = found.scopes.len();
        found.scopes.push(Scope::default());
        let mut bodies = BTreeMap::<usize, Scope>::new();

        while index < characters.len() {
            while statement_index < statements.len() && statements[statement_index].end < index {
                statement_index += 1;
            }

            if let Some(statement) = statements.get(statement_index)
                && statement.start <= index
                && index <= statement.end
            {
                for item in imports::expand(&statement.body) {
                    let import_index = found.imports.len();
                    match &item.binding {
                        Some(name) if name != "_" => {
                            found.scopes[scope]
                                .bindings
                                .entry(name.clone())
                                .or_default()
                                .push(import_index);
                        }
                        Some(_) => {}
                        None => found.scopes[scope].globs.push(import_index),
                    }
                    found.imports.push(ScopedImport {
                        import: Import {
                            file: source.path.clone(),
                            line: statement.line,
                            text: statement.text.clone(),
                            layer: layer_of(&item.path[0]),
                            path: item.path,
                        },
                        scope: (!item.absolute).then_some(scope),
                        glob: item.binding.is_none(),
                    });
                }
                index = statement.end.saturating_add(1);
                continue;
            }

            // Scan macro input for paths, but keep names inside its delimiters.
            if matches!(characters[index], '{' | '(' | '[' | ';') {
                let inner = bodies.remove(&index).unwrap_or_default();
                scope = inner.parent.unwrap_or(scope);
                if characters[index] != ';' {
                    let module_name = inner.module_name.clone();
                    found.scopes.push(Scope {
                        parent: Some(scope),
                        ..inner
                    });
                    let child = found.scopes.len() - 1;
                    if let Some(name) = module_name {
                        found.scopes[scope]
                            .modules
                            .entry(name)
                            .or_default()
                            .push(child);
                    }
                    scope = child;
                }
            } else if matches!(characters[index], '}' | ')' | ']')
                && let Some(outer) = found.scopes[scope].parent
            {
                scope = outer;
            }

            if index > 0 && imports::is_identifier_character(characters[index - 1]) {
                index += 1;
                continue;
            }

            let Some((path, end)) = parse_path(&characters, index) else {
                index += 1;
                continue;
            };

            let keyword = path[0].as_str();
            if matches!(
                keyword,
                "mod" | "struct" | "enum" | "union" | "type" | "trait" | "impl" | "fn"
            ) && keyword_at(&characters, index, keyword)
            {
                let mut header = skip_whitespace(&characters, end);
                let mut module_name = None;
                if keyword != "impl"
                    && let Some((name, after)) = parse_segment(&characters, header)
                {
                    // An associated type is named through `Self`, never a bare name.
                    if keyword != "fn"
                        && !(keyword == "type" && found.scopes[scope].associated_items)
                    {
                        if keyword == "mod" {
                            module_name = Some(name.clone());
                        }
                        found.scopes[scope].bindings.entry(name).or_default();
                    }
                    header = skip_whitespace(&characters, after);
                }
                if let Some((body, mut inner)) = item_body(&characters, keyword, index, header) {
                    inner.parent = Some(scope);
                    if keyword == "mod" {
                        inner.module_name = module_name;
                    }
                    // Parameters also apply to the signature, but imports in the
                    // body must not change what a name in that signature means.
                    if !inner.bindings.is_empty() {
                        found.scopes.push(Scope {
                            parent: Some(scope),
                            bindings: inner.bindings.clone(),
                            ..Scope::default()
                        });
                        scope = found.scopes.len() - 1;
                    }
                    bodies.insert(body, inner);
                }
            }
            let absolute =
                characters[..before_whitespace(&characters, index)].ends_with(&[':', ':']);
            found.expressions.push(PathExpression {
                file: source.path.clone(),
                line: line_of(&line_starts, index),
                path,
                scope: (!absolute).then_some(scope),
            });
            index = end.max(index + 1);
        }
    }

    found
}

/// Find the item's body or terminating semicolon and its type parameters.
/// The main scan still visits const blocks and macro arguments in the header.
fn item_body(
    characters: &[char],
    keyword: &str,
    start: usize,
    header: usize,
) -> Option<(usize, Scope)> {
    let mut inner = Scope::default();
    if keyword == "mod" {
        inner.module = true;
        return (characters.get(header) == Some(&'{')).then_some((header, inner));
    }
    let mut in_generics = characters.get(header) == Some(&'<');
    inner.associated_items = matches!(keyword, "impl" | "trait");
    if !inner.associated_items && !in_generics {
        return None;
    }
    if keyword == "impl" {
        // An `impl Trait` parameter or return type does not start an impl block.
        let before = before_whitespace(characters, start);
        if !matches!(
            characters[..before].last(),
            None | Some('{' | '}' | ';' | ']')
        ) && !identifier_ends_at(characters, before, "unsafe")
        {
            return None;
        }
    }

    let mut groups = 0usize;
    let mut angles = 0usize;
    let mut at_parameter = false;
    for index in header..characters.len() {
        // Only a type parameter shadows an imported module. Skip attributes,
        // lifetimes and const parameters.
        if at_parameter
            && groups == 0
            && !characters[index].is_whitespace()
            && !matches!(characters[index], '#' | '[')
        {
            if let Some((name, _)) = parse_segment(characters, index)
                && !keyword_at(characters, index, "const")
            {
                inner.bindings.entry(name).or_default();
            }
            at_parameter = false;
        }
        match characters[index] {
            '{' if groups == 0 && angles == 0 => {
                // A macro invocation has a name before `!`. A diverging function returns `!`.
                let before = before_whitespace(characters, index);
                let macro_input = characters[..before].last() == Some(&'!')
                    && characters[..before_whitespace(characters, before - 1)]
                        .last()
                        .is_some_and(|c| imports::is_identifier_character(*c));
                if !macro_input {
                    return Some((index, inner));
                }
                groups += 1;
            }
            '(' | '[' | '{' => groups += 1,
            ')' | ']' | '}' => groups = groups.checked_sub(1)?,
            '<' if groups == 0 => {
                angles += 1;
                at_parameter = index == header;
            }
            ',' if groups == 0 && angles == 1 && in_generics => at_parameter = true,
            '>' if groups == 0 && characters[index - 1] != '-' => {
                angles = angles.checked_sub(1)?;
                in_generics &= angles != 0;
            }
            ';' if groups == 0 => return Some((index, inner)),
            _ => {}
        }
    }
    None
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

/// The brace depth before each character. Only a crate-root `extern crate` joins the
/// crate's extern prelude; a nested module's binding is not inherited by its children.
fn brace_depths(characters: &[char]) -> Vec<usize> {
    let mut depths = vec![0; characters.len()];
    let mut depth = 0usize;

    for (index, character) in characters.iter().enumerate() {
        depths[index] = depth;

        match character {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }

    depths
}

/// Crate-root `extern crate name as alias;` bindings in one blanked source: `alias` to
/// `name`. A nested-module alias is ignored: it cannot rewrite an outer direct path or
/// leak into a nested module, since only crate-root items join the extern prelude. Only
/// `extern crate` items are read; an `extern "C"` block has no `crate` keyword after it,
/// so it binds nothing.
fn extern_crate_bindings(code: &str) -> BTreeMap<String, String> {
    let characters: Vec<char> = code.chars().collect();
    let depths = brace_depths(&characters);
    let mut bindings = BTreeMap::new();
    let mut index = 0;

    while index < characters.len() {
        if !keyword_at(&characters, index, "extern") || depths[index] != 0 {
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
                bindings.insert(binding, name);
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

/// A path with its crate-root `extern crate` alias resolved at its first segment.
fn resolve_extern_path<'a>(
    path: &'a [String],
    bindings: &BTreeMap<String, String>,
) -> Cow<'a, [String]> {
    let Some(first) = path.first() else {
        return Cow::Borrowed(path);
    };

    let Some(krate) = bindings.get(first) else {
        return Cow::Borrowed(path);
    };

    let mut resolved = Vec::with_capacity(path.len());
    resolved.push(krate.clone());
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
/// `::`, `{}` balanced, `,`, `*`, `$` for macro metavariables, and whitespace, with no
/// expression token or unmatched brace. A macro's closing delimiter after `use harmless`
/// leaves an unmatched `}` and a later call brings `(`/`=`, so neither is mistaken for an
/// import ending at the call's `;`, while `use std::fs::{write as $name}` inside a
/// `macro_rules!` body still expands its fixed path.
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
            ':' | ',' | '*' | '$' => index += 1,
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

/// Whether the `use` keyword starts at `index`: the whole word, with an
/// identifier character neither before it nor after it, and not the tail of a raw
/// identifier (`r#use` is an identifier, not the keyword).
fn starts_use_keyword(characters: &[char], index: usize) -> bool {
    characters[index..].starts_with(&['u', 's', 'e'])
        && (index == 0 || !imports::is_identifier_character(characters[index - 1]))
        && !(index >= 2 && characters[index - 2] == 'r' && characters[index - 1] == '#')
        && characters
            .get(index + 3)
            .is_none_or(|character| character.is_whitespace() || matches!(character, '{' | ':'))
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
