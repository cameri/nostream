//! Reading a module's `use` lines.
//!
//! Two things make a naive line scan wrong, and both are the failure mode this
//! checker exists for: a grouped import (`use nostream_config::{settings::X};`)
//! hides a path behind a brace, and a `use` inside a comment or a string is not
//! an import at all. [`blank`] replaces comment and string contents with spaces
//! while keeping every newline, so line numbers still point at the file; [`expand`]
//! turns one use tree into the full paths it imports.

/// A copy of `text` where every comment and every string or char literal body is
/// spaces. Newlines are preserved, so byte positions and line numbers still match
/// the source this came from.
pub fn blank(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;

    while index < characters.len() {
        let character = characters[index];

        if character == '/' && characters.get(index + 1) == Some(&'/') {
            let end = line_end(&characters, index);
            blank_range(&characters, index, end, &mut out);
            index = end;
        } else if character == '/' && characters.get(index + 1) == Some(&'*') {
            let end = block_end(&characters, index);
            blank_range(&characters, index, end, &mut out);
            index = end;
        } else if let Some((quotes, hashes)) = raw_start(&characters, index) {
            let end = raw_end(&characters, quotes, hashes);
            blank_range(&characters, index, end, &mut out);
            index = end;
        } else if character == '"' {
            let end = string_end(&characters, index + 1);
            blank_range(&characters, index, end, &mut out);
            index = end;
        } else if character == '\'' {
            match char_literal_end(&characters, index) {
                Some(end) => {
                    blank_range(&characters, index, end, &mut out);
                    index = end;
                }
                None => {
                    out.push(character);
                    index += 1;
                }
            }
        } else {
            out.push(character);
            index += 1;
        }
    }

    out
}

fn blank_range(characters: &[char], start: usize, end: usize, out: &mut String) {
    for character in &characters[start..end] {
        out.push(if *character == '\n' { '\n' } else { ' ' });
    }
}

fn line_end(characters: &[char], start: usize) -> usize {
    let mut index = start + 2;

    while index < characters.len() && characters[index] != '\n' {
        index += 1;
    }

    index
}

fn block_end(characters: &[char], start: usize) -> usize {
    let mut index = start + 2;
    let mut depth = 1;

    while index < characters.len() {
        if characters[index] == '/' && characters.get(index + 1) == Some(&'*') {
            depth += 1;
            index += 2;
        } else if characters[index] == '*' && characters.get(index + 1) == Some(&'/') {
            depth -= 1;
            index += 2;

            if depth == 0 {
                break;
            }
        } else {
            index += 1;
        }
    }

    index
}

/// The index of the opening quote and the number of `#`s, for `r"…"`, `r#"…"#`,
/// `br"…"` and their `#` forms.
fn raw_start(characters: &[char], start: usize) -> Option<(usize, usize)> {
    let mut index = start;

    if characters.get(index) == Some(&'b') {
        index += 1;
    }

    if characters.get(index) != Some(&'r') {
        return None;
    }

    index += 1;
    let mut hashes = 0;

    while characters.get(index) == Some(&'#') {
        hashes += 1;
        index += 1;
    }

    if characters.get(index) == Some(&'"') {
        Some((index, hashes))
    } else {
        None
    }
}

fn raw_end(characters: &[char], quotes: usize, hashes: usize) -> usize {
    let mut index = quotes + 1;

    while index < characters.len() {
        if characters[index] == '"' {
            let mut closed = true;

            for offset in 1..=hashes {
                if characters.get(index + offset) != Some(&'#') {
                    closed = false;
                    break;
                }
            }

            if closed {
                return index + 1 + hashes;
            }
        }

        index += 1;
    }

    characters.len()
}

fn string_end(characters: &[char], start: usize) -> usize {
    let mut index = start;

    while index < characters.len() {
        match characters[index] {
            '\\' => index += 2,
            '"' => return index + 1,
            _ => index += 1,
        }
    }

    characters.len()
}

/// The end of a char literal, or `None` when the `'` opens a lifetime (`'a`).
fn char_literal_end(characters: &[char], start: usize) -> Option<usize> {
    match characters.get(start + 1) {
        Some(&'\\') => {
            let mut index = start + 2;

            while index < characters.len() {
                if characters[index] == '\'' {
                    return Some(index + 1);
                }

                index += 1;
            }

            None
        }
        Some(_) if characters.get(start + 2) == Some(&'\'') => Some(start + 3),
        _ => None,
    }
}

/// Whether `character` continues a Rust identifier.
///
/// Rust's rule is XID_Start/XID_Continue; this workspace adds no crate for the
/// tables, so the test is `char::is_alphanumeric` or `_`. Every letter and digit in
/// every script counts, so `targeté` is one identifier rather than `target`, while a
/// combining mark or a letterlike symbol that is XID_Continue but not alphanumeric is
/// read as a boundary — ADR 0035 D52 states that residual.
///
/// shortcut: XID_Start/XID_Continue is approximated by `char::is_alphanumeric` or `_`,
/// because the workspace adds no crate for the tables; upgrade when a declared
/// surface spells an identifier with a combining mark or a letterlike XID character.
pub fn is_identifier_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The imported path and the name it binds. A glob has no single binding.
pub struct UsePath {
    pub path: Vec<String>,
    pub binding: Option<String>,
    pub absolute: bool,
}

/// The standard library exports these macros without a same-named module.
/// `std::env`, `std::vec` and `core::panic`, for example, export both.
/// shortcut: other crates' exports need name resolution if a surface relies
/// on overlapping imports in different namespaces.
pub fn outside_type_namespace(path: &[String]) -> bool {
    let [root, name] = path else {
        // The formatting function, like the macro, cannot qualify a path.
        return matches!(path, [root, module, name]
            if matches!(root.as_str(), "std" | "core") && module == "fmt" && name == "write");
    };
    matches!(
        (root.as_str(), name.as_str()),
        ("alloc" | "std", "format")
            | ("core", "env")
            | ("std", "dbg" | "eprint" | "eprintln" | "print" | "println")
            | ("std", "is_x86_feature_detected" | "thread_local")
            | (
                "std" | "core",
                "assert" | "assert_eq" | "assert_matches" | "assert_ne"
            )
            | (
                "std" | "core",
                "debug_assert" | "debug_assert_eq" | "debug_assert_matches" | "debug_assert_ne"
            )
            | (
                "std" | "core",
                "cfg" | "cfg_select" | "compile_error" | "concat" | "stringify"
            )
            | (
                "std" | "core",
                "column" | "file" | "line" | "module_path" | "option_env"
            )
            | ("std" | "core", "format_args" | "write" | "writeln")
            | ("std" | "core", "include" | "include_bytes" | "include_str")
            | (
                "std" | "core",
                "matches" | "todo" | "try" | "unimplemented" | "unreachable"
            )
    )
}

/// Expand one use tree (`foo::{bar, baz::qux as q, *}`) into full paths.
pub fn expand(body: &str) -> Vec<UsePath> {
    let mut parser = Parser {
        characters: body.chars().collect(),
        position: 0,
    };
    let mut paths = Vec::new();
    parser.tree(&[], false, &mut paths);
    paths
}

struct Parser {
    characters: Vec<char>,
    position: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.characters.get(self.position).copied()
    }

    fn eat(&mut self, character: char) -> bool {
        if self.peek() == Some(character) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn starts_with(&self, text: &str) -> bool {
        let characters: Vec<char> = text.chars().collect();

        self.characters.len() - self.position >= characters.len()
            && self.characters[self.position..]
                .iter()
                .zip(&characters)
                .all(|(actual, expected)| actual == expected)
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.position += 1;
        }
    }

    fn identifier(&mut self) -> Option<String> {
        if self.peek() == Some('r')
            && self.characters.get(self.position + 1) == Some(&'#')
            && self
                .characters
                .get(self.position + 2)
                .is_some_and(|character| is_identifier_character(*character))
        {
            self.position += 2;
        }

        let start = self.position;

        while self.peek().is_some_and(is_identifier_character) {
            self.position += 1;
        }

        (self.position > start).then(|| self.characters[start..self.position].iter().collect())
    }

    fn tree(&mut self, prefix: &[String], mut absolute: bool, out: &mut Vec<UsePath>) {
        self.skip_space();
        if self.starts_with("::") {
            self.position += 2;
            self.skip_space();
            absolute = true;
        }

        if self.eat('{') {
            loop {
                self.skip_space();

                if self.eat('}') || self.peek().is_none() {
                    break;
                }

                self.tree(prefix, absolute, out);
                self.skip_space();

                if self.eat(',') {
                    continue;
                }

                if self.eat('}') || self.peek().is_none() {
                    break;
                }

                // Not a separator this parser knows: consume one character rather
                // than loop forever on malformed input.
                self.position += 1;
            }

            return;
        }

        let mut local: Vec<String> = Vec::new();

        loop {
            self.skip_space();

            if self.eat('*') {
                local.push("*".to_owned());
            } else if let Some(identifier) = self.identifier() {
                local.push(identifier);
            } else {
                break;
            }

            self.skip_space();

            if self.starts_with("::") {
                self.position += 2;
                self.skip_space();

                if self.peek() == Some('{') {
                    let mut nested = prefix.to_vec();
                    nested.extend(local);
                    self.tree(&nested, absolute, out);
                    return;
                }

                continue;
            }

            break;
        }

        self.skip_space();

        let mut alias = None;
        if self.starts_with("as") {
            let after = self.characters.get(self.position + 2).copied();
            let boundary = after.is_none_or(|character| {
                character.is_whitespace() || character == ',' || character == '}'
            });

            if boundary {
                self.position += 2;
                self.skip_space();
                let metavariable = self.eat('$');
                alias = self.identifier();
                // A macro placeholder, like `as _`, binds no literal name here.
                if metavariable {
                    alias = Some("_".to_owned());
                }
            }
        }

        if local.is_empty() {
            return;
        }

        let mut full = prefix.to_vec();
        full.extend(local);

        let glob = full.last().is_some_and(|part| part == "*");
        if glob || full.last().is_some_and(|part| part == "self") {
            full.pop();
        }

        if let Some(last) = full.last() {
            let binding = (!glob).then(|| alias.unwrap_or_else(|| last.clone()));
            out.push(UsePath {
                path: full,
                binding,
                absolute,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{blank, expand};

    fn paths(body: &str) -> Vec<String> {
        expand(body)
            .into_iter()
            .map(|item| item.path.join("::"))
            .collect()
    }

    #[test]
    fn a_grouped_path_keeps_every_segment() {
        assert_eq!(
            paths("nostream_config::{settings::Nip05Settings}"),
            ["nostream_config::settings::Nip05Settings"]
        );
    }

    #[test]
    fn a_leading_group_is_expanded() {
        assert_eq!(paths("{reqwest::Client}"), ["reqwest::Client"]);
    }

    #[test]
    fn a_unicode_identifier_is_one_segment() {
        assert_eq!(paths("crate::foo::{targeté}"), ["crate::foo::targeté"]);
    }

    #[test]
    fn aliases_self_and_globs_keep_the_path_they_import() {
        assert_eq!(
            paths("foo::{self, bar::baz as b, qux::*}"),
            ["foo", "foo::bar::baz", "foo::qux"]
        );
    }

    #[test]
    fn comments_and_strings_are_blanked_and_keep_the_line_count() {
        let source = "use reqwest::Client;\n// use hyper::Client;\n/* use a::{\n b };\n */\nconst D: &str = \"use sqlx::PgPool;\";\nconst E: &str = r#\"\nuse redis::Client;\n\"#;\n";
        let blanked = blank(source);

        assert_eq!(blanked.lines().count(), source.lines().count());
        assert!(blanked.contains("use reqwest::Client;"));
        assert!(!blanked.contains("hyper"));
        assert!(!blanked.contains("sqlx"));
        assert!(!blanked.contains("redis"));
    }

    #[test]
    fn raw_identifiers_normalise_before_comparison() {
        assert_eq!(
            paths("nostream_config::{r#validate_document as walk}"),
            ["nostream_config::validate_document"]
        );
        assert_eq!(
            paths("nostream_config::r#validate::validate_document"),
            ["nostream_config::validate::validate_document"]
        );
    }

    #[test]
    fn a_macro_alias_is_consumed_not_a_second_item() {
        assert_eq!(
            paths("nostream_config::{merge as $name}"),
            ["nostream_config::merge"]
        );
        assert_eq!(paths("std::fs::{write as $name}"), ["std::fs::write"]);
    }

    #[test]
    fn a_lifetime_is_not_a_char_literal() {
        let blanked = blank("fn f<'a>(x: &'a str) -> &'a str { x }");

        assert_eq!(blanked, "fn f<'a>(x: &'a str) -> &'a str { x }");
    }
}
