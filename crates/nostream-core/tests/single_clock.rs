//! The clock statement guard: production Rust outside `clock.rs` reads time through
//! `nostream_core::clock::Clock`, never the system clock directly.
//!
//! Test-support modules gated by `cfg(test)` and the LMDB testing fixtures are not production
//! code; the scan skips them, and it skips only the brace-delimited module following
//! `#[cfg(test)]`, so production code after a mid-file test module is still scanned.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const NEEDLES: [&str; 3] = ["Utc::now", "SystemTime::now", "Local::now"];
const EXCLUDED: [&str; 4] = [
    "crates/nostream-core/src/clock.rs",
    "crates/nostream-storage/src/testing.rs",
    "crates/nostream-services/src/testing.rs",
    "crates/nostream-storage/src/lmdb/testing.rs",
];

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn skip_block_comment(bytes: &[u8], mut index: usize) -> usize {
    let mut depth = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            depth += 1;
            index += 2;
            continue;
        }
        if bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/') {
            depth -= 1;
            index += 2;
            if depth == 0 {
                return index;
            }
            continue;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_ws_and_comments(bytes: &[u8], mut index: usize) -> usize {
    loop {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            index = skip_block_comment(bytes, index);
            continue;
        }
        break;
    }
    index
}

fn skip_attribute(bytes: &[u8], mut index: usize) -> usize {
    // `index` points at `#` of `#[...]`.
    index += 1;
    if bytes.get(index) == Some(&b'[') {
        index += 1;
    }
    let mut depth = 1usize;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            index = skip_block_comment(bytes, index);
            continue;
        }
        if let Some(end) = raw_string_end(bytes, index) {
            index = end;
            continue;
        }
        if bytes[index] == b'\''
            && let Some(end) = char_literal_end(bytes, index)
        {
            index = end;
            continue;
        }
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
            continue;
        }
        match bytes[index] {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

fn raw_string_end(bytes: &[u8], index: usize) -> Option<usize> {
    if index > 0 && is_ident(bytes[index - 1]) {
        return None;
    }
    let mut cursor = index;
    match bytes.get(cursor)? {
        b'r' => cursor += 1,
        b'b' | b'c' if bytes.get(cursor + 1) == Some(&b'r') => cursor += 2,
        _ => return None,
    }
    let hash_start = cursor;
    while bytes.get(cursor) == Some(&b'#') {
        cursor += 1;
    }
    let hashes = cursor - hash_start;
    if bytes.get(cursor) != Some(&b'"') {
        return None;
    }
    cursor += 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'"' {
            let mut closing = cursor + 1;
            let mut matched = 0usize;
            while matched < hashes && bytes.get(closing) == Some(&b'#') {
                closing += 1;
                matched += 1;
            }
            if matched == hashes {
                return Some(closing);
            }
        }
        cursor += 1;
    }
    Some(bytes.len())
}

fn skip_string(bytes: &[u8], index: usize) -> usize {
    let mut index = index + 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index += 2;
            continue;
        }
        if bytes[index] == b'"' {
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn char_literal_end(bytes: &[u8], index: usize) -> Option<usize> {
    let next = *bytes.get(index + 1)?;
    if next == b'\\' {
        bytes.get(index + 2)?;
        let mut cursor = index + 3;
        let limit = (index + 14).min(bytes.len());
        while cursor < limit {
            if bytes[cursor] == b'\'' {
                return Some(cursor + 1);
            }
            cursor += 1;
        }
        return None;
    }
    if next == b'\'' {
        return None;
    }
    let width = match next {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => return None,
    };
    let closing = index + 1 + width;
    if closing >= bytes.len() {
        return None;
    }
    for offset in 2..=width {
        let byte = *bytes.get(index + offset)?;
        if !(0x80..=0xBF).contains(&byte) {
            return None;
        }
    }
    if bytes.get(closing) != Some(&b'\'') {
        return None;
    }
    Some(closing + 1)
}

fn find_matching_brace(bytes: &[u8], open: usize) -> usize {
    let mut index = open;
    let mut depth = 0usize;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            index = skip_block_comment(bytes, index);
            continue;
        }
        if let Some(end) = raw_string_end(bytes, index) {
            index = end;
            continue;
        }
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
            continue;
        }
        if bytes[index] == b'\''
            && let Some(end) = char_literal_end(bytes, index)
        {
            index = end;
            continue;
        }
        match bytes[index] {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    bytes.len()
}

/// The byte ranges of `#[cfg(test)] mod ... { ... }` blocks, which are test code, not production.
fn cfg_test_module_ranges(bytes: &[u8]) -> Vec<(usize, usize)> {
    let needle = b"#[cfg(test)]";
    let mut ranges = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            index = skip_block_comment(bytes, index);
            continue;
        }
        if let Some(end) = raw_string_end(bytes, index) {
            index = end;
            continue;
        }
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
            continue;
        }
        if bytes[index] == b'\''
            && let Some(end) = char_literal_end(bytes, index)
        {
            index = end;
            continue;
        }
        if !bytes[index..].starts_with(needle) {
            index += 1;
            continue;
        }
        let start = index;
        let mut cursor = skip_ws_and_comments(bytes, start + needle.len());
        while bytes[cursor..].starts_with(b"#[") {
            cursor = skip_ws_and_comments(bytes, skip_attribute(bytes, cursor));
        }
        if bytes[cursor..].starts_with(b"pub") {
            let mut after_pub = skip_ws_and_comments(bytes, cursor + 3);
            if bytes.get(after_pub) == Some(&b'(') {
                let mut depth = 1usize;
                after_pub += 1;
                while after_pub < bytes.len() && depth > 0 {
                    match bytes[after_pub] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    after_pub += 1;
                }
                after_pub = skip_ws_and_comments(bytes, after_pub);
            }
            cursor = after_pub;
        }
        let is_mod = bytes[cursor..].starts_with(b"mod")
            && bytes.get(cursor + 3).is_none_or(|byte| !is_ident(*byte));
        if is_mod {
            let mut cursor = skip_ws_and_comments(bytes, cursor + 3);
            while cursor < bytes.len() && is_ident(bytes[cursor]) {
                cursor += 1;
            }
            cursor = skip_ws_and_comments(bytes, cursor);
            if bytes.get(cursor) == Some(&b'{') {
                let end = find_matching_brace(bytes, cursor);
                ranges.push((start, end));
                index = end;
                continue;
            }
        }
        index = start + 1;
    }
    ranges
}

fn production_text(source: &str) -> String {
    let bytes = source.as_bytes();
    let ranges = cfg_test_module_ranges(bytes);
    if ranges.is_empty() {
        return source.to_owned();
    }
    let mut masked = bytes.to_vec();
    for (start, end) in ranges {
        let end = end.min(masked.len());
        for byte in &mut masked[start..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(masked).expect("masking test modules keeps valid UTF-8")
}

fn canonical_clock_needle(name: &str) -> Option<&'static str> {
    NEEDLES
        .iter()
        .copied()
        .find(|needle| needle.strip_suffix("::now") == Some(name))
}

fn qualified_module_path(tokens: &[Token<'_>], index: usize) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    let mut cursor = index;
    while cursor >= 2
        && matches!(tokens[cursor - 1].kind, TokenKind::PathSep)
        && let TokenKind::Ident(segment) = tokens[cursor - 2].kind
    {
        segments.push(segment);
        cursor -= 2;
    }
    segments.reverse();
    if segments.first().copied() == Some("crate") {
        segments.remove(0);
    }
    if segments.is_empty() {
        return None;
    }
    Some(segments.join("::"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenKind<'a> {
    Ident(&'a str),
    PathSep,
    Other(u8),
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: TokenKind<'a>,
    start: usize,
}

fn tokenize(bytes: &[u8]) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if bytes[index..].starts_with(b"//") {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            index = skip_block_comment(bytes, index);
            continue;
        }
        if let Some(end) = raw_string_end(bytes, index) {
            index = end;
            continue;
        }
        if bytes[index] == b'"' {
            index = skip_string(bytes, index);
            continue;
        }
        if bytes[index] == b'\''
            && let Some(end) = char_literal_end(bytes, index)
        {
            index = end;
            continue;
        }
        if bytes[index..].starts_with(b"::") {
            tokens.push(Token {
                kind: TokenKind::PathSep,
                start: index,
            });
            index += 2;
            continue;
        }
        if is_ident(bytes[index]) {
            let start = index;
            index += 1;
            while index < bytes.len() && is_ident(bytes[index]) {
                index += 1;
            }
            let name =
                std::str::from_utf8(&bytes[start..index]).expect("identifier bytes are ASCII");
            tokens.push(Token {
                kind: TokenKind::Ident(name),
                start,
            });
            continue;
        }
        tokens.push(Token {
            kind: TokenKind::Other(bytes[index]),
            start: index,
        });
        index += 1;
    }
    tokens
}

fn skip_to_semicolon(tokens: &[Token<'_>], mut index: usize) -> usize {
    while index < tokens.len() {
        if tokens[index].kind == TokenKind::Other(b';') {
            return index + 1;
        }
        index += 1;
    }
    index
}

fn parse_use_group(
    tokens: &[Token<'_>],
    mut index: usize,
    aliases: &mut HashMap<String, &'static str>,
) -> usize {
    let mut depth = 1usize;
    while index < tokens.len() {
        match tokens[index].kind {
            TokenKind::Other(b'{') => {
                depth += 1;
                index += 1;
                continue;
            }
            TokenKind::Other(b'}') => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return index;
                }
                continue;
            }
            _ => {}
        }
        if let TokenKind::Ident(segment) = tokens[index].kind
            && let Some(Token {
                kind: TokenKind::Ident("as"),
                ..
            }) = tokens.get(index + 1)
            && let Some(Token {
                kind: TokenKind::Ident(alias),
                ..
            }) = tokens.get(index + 2)
        {
            if let Some(needle) = canonical_clock_needle(segment) {
                aliases.insert((*alias).to_owned(), needle);
            }
            index += 3;
            continue;
        }
        index += 1;
    }
    index
}

fn parse_use_item(
    tokens: &[Token<'_>],
    mut index: usize,
    aliases: &mut HashMap<String, &'static str>,
) -> usize {
    if matches!(
        tokens.get(index).map(|token| token.kind),
        Some(TokenKind::PathSep)
    ) {
        index += 1;
    }
    if matches!(
        tokens.get(index).map(|token| token.kind),
        Some(TokenKind::Other(b'{'))
    ) {
        let end = parse_use_group(tokens, index + 1, aliases);
        return skip_to_semicolon(tokens, end);
    }
    loop {
        let Some(token) = tokens.get(index) else {
            return index;
        };
        let TokenKind::Ident(segment) = token.kind else {
            return skip_to_semicolon(tokens, index);
        };
        index += 1;
        match tokens.get(index).map(|token| token.kind) {
            Some(TokenKind::PathSep) => {
                index += 1;
                if matches!(
                    tokens.get(index).map(|token| token.kind),
                    Some(TokenKind::Other(b'{'))
                ) {
                    index = parse_use_group(tokens, index + 1, aliases);
                    return skip_to_semicolon(tokens, index);
                }
            }
            Some(TokenKind::Ident("as")) => {
                index += 1;
                if let Some(Token {
                    kind: TokenKind::Ident(alias),
                    ..
                }) = tokens.get(index)
                {
                    if let Some(needle) = canonical_clock_needle(segment) {
                        aliases.insert((*alias).to_owned(), needle);
                    }
                    index += 1;
                }
                return skip_to_semicolon(tokens, index);
            }
            _ => return skip_to_semicolon(tokens, index),
        }
    }
}

struct AliasScopes {
    parent: Vec<Option<usize>>,
    aliases: Vec<HashMap<String, &'static str>>,
    token_scopes: Vec<usize>,
    modules: HashMap<String, usize>,
}

impl AliasScopes {
    fn resolve(&self, mut scope: usize, name: &str) -> Option<&'static str> {
        loop {
            if let Some(needle) = self.aliases[scope].get(name) {
                return Some(*needle);
            }
            scope = self.parent[scope]?;
        }
    }
}

fn matching_delimiter(tokens: &[Token<'_>], open: usize) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            TokenKind::Other(b'(' | b'[' | b'{') => depth += 1,
            TokenKind::Other(b')' | b']' | b'}') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

fn collect_macro_aliases(
    tokens: &[Token<'_>],
    open: usize,
    close: usize,
) -> HashMap<String, &'static str> {
    let body = &tokens[..close];
    let mut aliases = HashMap::new();
    let mut index = open + 1;
    while index < close {
        if matches!(body[index].kind, TokenKind::Ident("use")) {
            index = parse_use_item(body, index + 1, &mut aliases);
        } else {
            index += 1;
        }
    }
    aliases
}

fn collect_aliases(tokens: &[Token<'_>]) -> AliasScopes {
    let mut scopes = AliasScopes {
        parent: vec![None],
        aliases: vec![HashMap::new()],
        token_scopes: vec![0; tokens.len()],
        modules: HashMap::new(),
    };
    let mut scope_module_paths = vec![String::new()];
    let mut macro_aliases: HashMap<String, HashMap<String, &'static str>> = HashMap::new();
    let mut current = 0usize;
    let mut index = 0usize;
    while index < tokens.len() {
        scopes.token_scopes[index] = current;
        if matches!(tokens[index].kind, TokenKind::Ident("macro_rules"))
            && matches!(
                tokens.get(index + 1).map(|token| token.kind),
                Some(TokenKind::Other(b'!'))
            )
            && let Some(Token {
                kind: TokenKind::Ident(name),
                ..
            }) = tokens.get(index + 2)
            && matches!(
                tokens.get(index + 3).map(|token| token.kind),
                Some(TokenKind::Other(b'(' | b'[' | b'{'))
            )
        {
            let close = matching_delimiter(tokens, index + 3);
            let body_aliases = collect_macro_aliases(tokens, index + 3, close);
            macro_aliases.insert((*name).to_owned(), body_aliases);
            let body_scope = scopes.parent.len();
            scopes.parent.push(Some(current));
            scopes.aliases.push(HashMap::new());
            scope_module_paths.push(scope_module_paths[current].clone());
            let end = (close + 1).min(tokens.len());
            for token_scope in &mut scopes.token_scopes[index..end] {
                *token_scope = body_scope;
            }
            index = end;
            continue;
        }
        if let TokenKind::Ident(name) = tokens[index].kind
            && matches!(
                tokens.get(index + 1).map(|token| token.kind),
                Some(TokenKind::Other(b'!'))
            )
            && matches!(
                tokens.get(index + 2).map(|token| token.kind),
                Some(TokenKind::Other(b'(' | b'[' | b'{'))
            )
            && let Some(promoted) = macro_aliases.get(name)
        {
            for (alias, needle) in promoted {
                scopes.aliases[current].insert(alias.clone(), *needle);
            }
        }
        match tokens[index].kind {
            TokenKind::Ident("use") => {
                let end = parse_use_item(tokens, index + 1, &mut scopes.aliases[current]);
                for token_scope in &mut scopes.token_scopes[index..end] {
                    *token_scope = current;
                }
                index = end;
            }
            TokenKind::Other(b'{') => {
                let module_name = if index >= 2
                    && matches!(tokens[index - 2].kind, TokenKind::Ident("mod"))
                    && let TokenKind::Ident(name) = tokens[index - 1].kind
                {
                    Some(name)
                } else {
                    None
                };
                let parent_path = &scope_module_paths[current];
                let next_path = match module_name {
                    Some(name) if parent_path.is_empty() => name.to_owned(),
                    Some(name) => format!("{parent_path}::{name}"),
                    None => parent_path.clone(),
                };
                let scope = scopes.parent.len();
                if module_name.is_some() {
                    scopes.modules.insert(next_path.clone(), scope);
                }
                scopes.parent.push(Some(current));
                scopes.aliases.push(HashMap::new());
                scope_module_paths.push(next_path);
                current = scope;
                index += 1;
            }
            TokenKind::Other(b'}') => {
                if let Some(parent) = scopes.parent[current] {
                    current = parent;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    scopes
}

fn scan_source(source: &str) -> Vec<(usize, &'static str)> {
    let production = production_text(source);
    let bytes = production.as_bytes();
    let tokens = tokenize(bytes);
    let aliases = collect_aliases(&tokens);
    let mut hits: Vec<(usize, &'static str)> = Vec::new();
    for index in 0..tokens.len() {
        let Token {
            kind: TokenKind::Ident(name),
            ..
        } = tokens[index]
        else {
            continue;
        };
        let qualified_scope = qualified_module_path(&tokens, index)
            .and_then(|path| aliases.modules.get(&path).copied());
        let needle = if let Some(scope) = qualified_scope {
            aliases.aliases[scope]
                .get(name)
                .copied()
                .or_else(|| canonical_clock_needle(name))
        } else {
            aliases
                .resolve(aliases.token_scopes[index], name)
                .or_else(|| canonical_clock_needle(name))
        };
        let Some(needle) = needle else {
            continue;
        };
        if !matches!(
            tokens.get(index + 1).map(|token| token.kind),
            Some(TokenKind::PathSep)
        ) {
            continue;
        }
        let Some(Token {
            kind: TokenKind::Ident("now"),
            start,
        }) = tokens.get(index + 2)
        else {
            continue;
        };
        let line = 1 + bytes[..*start]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count();
        let hit = (line, needle);
        if !hits.contains(&hit) {
            hits.push(hit);
        }
    }
    hits.sort_by_key(|(line, needle)| {
        let order = NEEDLES
            .iter()
            .position(|candidate| candidate == needle)
            .unwrap_or(NEEDLES.len());
        (*line, order)
    });
    hits
}

fn collect_rust_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()))
        .map(|entry| entry.expect("a directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rust_files(&path, files);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
            files.push(path);
        }
    }
}

fn assert_scan(source: &str, expected: &[(usize, &'static str)]) {
    assert_eq!(
        scan_source(source).as_slice(),
        expected,
        "unexpected clock hits for {source:?}"
    );
}

#[test]
fn aliased_clock_calls_report_canonical_needles() {
    assert_scan(
        "use std::time::SystemTime as WallTime;\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "use chrono::Utc as Moment;\nfn probe() { let _ = Moment::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "use chrono::Local as ClockLocal;\nfn probe() { let _ = ClockLocal::now(); }",
        &[(2, "Local::now")],
    );
    assert_scan(
        "use std::time::{SystemTime as WallTime};\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "pub(crate) use std::time::SystemTime as WallTime;\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "pub use chrono::{Utc as Moment, Local as ClockLocal};\nfn probe() { let _ = Moment::now(); let _ = ClockLocal::now(); }",
        &[(2, "Utc::now"), (2, "Local::now")],
    );
    assert_scan(
        "use std::time::SystemTime as WallTime;\nfn p() { let _ = WallTime::now(); let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now"), (2, "SystemTime::now")],
    );
    assert_scan(
        "use chrono::Utc as Moment;\nfn p() { let _ = Moment::now(); let _ = Moment::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "use std::time::SystemTime as WallTime;\n#[cfg(test)]\nmod tests { fn t() { let _ = WallTime::now(); } }\nfn after() { let _ = WallTime::now(); }",
        &[(4, "SystemTime::now")],
    );
    assert_scan("fn p() { let _ = Local::now(); }", &[(1, "Local::now")]);
}

#[test]
fn whitespace_split_clock_calls_report_the_now_line() {
    assert_scan(
        "fn probe() { let _ = chrono::Utc\n::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "fn probe() { let _ = std::time::SystemTime\n    ::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan("fn probe() { let _ = Utc :: now(); }", &[(1, "Utc::now")]);
    assert_scan(
        "fn probe() { let _ = chrono::Utc\n::now(); }\nfn qualified() { let _ = std::time::SystemTime::now(); }",
        &[(2, "Utc::now"), (3, "SystemTime::now")],
    );
    assert_scan("fn probe() { let _ = Utc\n::\nnow(); }", &[(3, "Utc::now")]);
    assert_scan(
        "use chrono::Local as L;\nfn probe() { let _ = L :: now(); }",
        &[(2, "Local::now")],
    );
}

#[test]
fn commented_or_quoted_cfg_test_markers_do_not_mask_production() {
    assert_scan(
        "// #[cfg(test)]\nmod production { fn stamp() { let _ = chrono::Utc::now(); } }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "const S: &str = r#\"#[cfg(test)] mod fake {\"#;\nfn production() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "const S: &str = r#\"a \" #[cfg(test)] mod fake {\"#;\nfn production() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "/* #[cfg(test)] */\nmod production { fn stamp() { let _ = chrono::Utc::now(); } }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "const S: &str = \"#[cfg(test)]\";\nfn production() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "const S: &str = \"#[cfg(test)] mod fake {\";\nfn production() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "// #[cfg(test)]\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = chrono::Utc::now(); }\n}\nfn production() { let _ = std::time::SystemTime::now(); }",
        &[(6, "SystemTime::now")],
    );
    assert_scan(
        "/* #[cfg(test)] mod fake { */\nfn production() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "fn p() { let _ = '\"'; }\n#[cfg(test)]\nmod tests { fn t() { let _ = chrono::Utc::now(); } }\nfn after() { let _ = std::time::SystemTime::now(); }",
        &[(4, "SystemTime::now")],
    );
}

#[test]
fn clock_looking_non_code_and_non_call_identifiers_do_not_hit() {
    assert_scan("// Utc::now\nfn p() {}", &[]);
    assert_scan("fn p() { let _ = \"Utc::now\"; }", &[]);
    assert_scan("fn p() { let _ = r#\"Utc::now\"#; }", &[]);
    assert_scan("fn p() { let _ = br#\"Utc::now\"#; }", &[]);
    assert_scan("fn p() { let _ = cr#\"Utc::now\"#; }", &[]);
    assert_scan("fn p() { let _ = r##\"Utc::now\"##; }", &[]);
    assert_scan("fn p() { let _ = r#\"a \" Utc::now\"#; }", &[]);
    assert_scan("fn p() { let _ = Utc::now_ms(); }", &[]);
    assert_scan("fn p() { let _ = FooUtc::now(); }", &[]);
    assert_scan(
        "// use std::time::SystemTime as WallTime;\nfn p() { let _ = WallTime::now(); }",
        &[],
    );
    assert_scan(
        "fn p() { let _ = \"use std::time::SystemTime as WallTime;\"; let _ = WallTime::now(); }",
        &[],
    );
    assert_scan("fn p() { /* Utc::now */ }", &[]);
    assert_scan("fn p() { /* /* Utc::now */ */ }", &[]);
    assert_scan(
        "fn p() { let _ = '\"'; let _ = Utc::now(); }",
        &[(1, "Utc::now")],
    );
    assert_scan(
        "fn p() { let _ = '\\''; let _ = Utc::now(); }",
        &[(1, "Utc::now")],
    );
}

#[test]
fn escaped_backslash_char_literals_do_not_swallow_following_calls() {
    let source = "fn p() { let _ = ['\\\\', '\"']; let _ = std::time::SystemTime::now(); }";
    assert_scan(source, &[(1, "SystemTime::now")]);
    let tokens = tokenize(source.as_bytes());
    let kinds: Vec<TokenKind<'_>> = tokens.iter().map(|token| token.kind).collect();
    assert!(
        kinds.windows(3).any(|window| matches!(
            window,
            [
                TokenKind::Ident("SystemTime"),
                TokenKind::PathSep,
                TokenKind::Ident("now")
            ]
        )),
        "tokenize must reach SystemTime::now after the character literals"
    );
    assert_scan(
        "fn p() { let _ = ['\\\\', '\"']; }\n#[cfg(test)]\nmod tests { fn t() { let _ = chrono::Utc::now(); } }\nfn after() { let _ = std::time::SystemTime::now(); }",
        &[(4, "SystemTime::now")],
    );
    assert_scan(
        "#[cfg(test)] mod tests { fn t() { let _ = ['\\\\', '\"']; } }\nfn after() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "fn p() { let _ = '\\\\'; let _ = Utc::now(); }",
        &[(1, "Utc::now")],
    );
}

#[test]
fn module_alias_does_not_leak_to_file_scope() {
    assert_scan(
        "mod a { pub use std::time::SystemTime as Clock; }\nfn probe() { let _ = Clock::now(); }",
        &[],
    );
}

#[test]
fn sibling_modules_resolve_their_own_aliases() {
    assert_scan(
        "mod a { use std::time::SystemTime as T; fn f() { let _ = T::now(); } }\nmod b { use chrono::Utc as T; fn g() { let _ = T::now(); } }",
        &[(1, "SystemTime::now"), (2, "Utc::now")],
    );
}

#[test]
fn module_alias_does_not_leak_to_sibling_module() {
    assert_scan(
        "mod a { use std::time::SystemTime as W; }\nmod b { fn g() { let _ = W::now(); } }",
        &[],
    );
}

#[test]
fn function_local_alias_does_not_escape_its_function() {
    assert_scan(
        "fn f() { use std::time::SystemTime as L; let _ = L::now(); }\nfn g() { let _ = L::now(); }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn outer_alias_is_inherited_by_nested_module() {
    assert_scan(
        "use std::time::SystemTime as T;\nmod a { fn f() { let _ = T::now(); } }",
        &[(2, "SystemTime::now")],
    );
}

#[test]
fn inner_alias_shadows_outer_only_inside_its_scope() {
    assert_scan(
        "use std::time::SystemTime as T;\nmod a { use chrono::Utc as T; fn f() { let _ = T::now(); } }\nfn p() { let _ = T::now(); }",
        &[(2, "Utc::now"), (3, "SystemTime::now")],
    );
}

#[test]
fn leading_flat_brace_use_groups_record_aliases() {
    assert_scan(
        "use {std::time::SystemTime as WallTime};\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "use {chrono::Utc as Moment};\nfn probe() { let _ = Moment::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "use ::{chrono::Local as Moment};\nfn probe() { let _ = Moment::now(); }",
        &[(2, "Local::now")],
    );
}

#[test]
fn attribute_string_literals_do_not_change_bracket_depth() {
    assert_scan(
        "#[cfg(test)] #[doc = \"[\"] mod tests { fn t() { let _ = chrono::Utc::now(); } }\nfn prod() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "#[cfg(test)] #[doc = \"ok\"] mod tests { fn t() { let _ = chrono::Utc::now(); } }\nfn prod() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "#[cfg(test)] #[doc = \"[\"] fn helper() {} #[doc = \"]\"] mod prod { fn f() { let _ = chrono::Utc::now(); } }",
        &[(1, "Utc::now")],
    );
    assert_scan(
        "#[cfg(test)] #[doc = r\"[\"] mod tests { fn t() { let _ = chrono::Utc::now(); } }\nfn prod() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "#[cfg(test)] #[doc = r#\"a \" [\"#] mod tests { fn t() { let _ = chrono::Utc::now(); } }\nfn prod() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
}

#[test]
fn production_code_reads_time_only_through_the_clock_seam() {
    let synthetic = "fn ok() {}\n#[cfg(test)]\nmod tests {\n    fn t() { let _ = chrono::Utc::now(); }\n}\nfn after() { let _ = std::time::SystemTime::now(); }\n";
    let hits = scan_source(synthetic);
    assert_eq!(
        hits,
        vec![(6, "SystemTime::now")],
        "only the production hit after a cfg(test) module is reported"
    );

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root");

    let mut files = Vec::new();
    let crates_directory = workspace.join("crates");
    let mut crates: Vec<PathBuf> = fs::read_dir(&crates_directory)
        .expect("the crates directory is readable")
        .map(|entry| entry.expect("a crate entry").path())
        .collect();
    crates.sort();
    for crate_directory in crates {
        let source_directory = crate_directory.join("src");
        if source_directory.is_dir() {
            collect_rust_files(&source_directory, &mut files);
        }
    }
    files.sort();

    let mut scanned = 0usize;
    let mut violations = Vec::new();
    for path in &files {
        let relative = path
            .strip_prefix(workspace)
            .expect("a path under the workspace root")
            .to_string_lossy()
            .replace('\\', "/");
        if EXCLUDED.contains(&relative.as_str()) {
            continue;
        }
        let source =
            fs::read_to_string(path).unwrap_or_else(|error| panic!("read {relative}: {error}"));
        scanned += 1;
        for (line, needle) in scan_source(&source) {
            violations.push(format!("{relative}:{line}: {needle}"));
        }
    }

    println!("single_clock: scanned {scanned} production files under crates/*/src");
    assert!(scanned > 0, "the guard found no production files to scan");
    assert!(
        violations.is_empty(),
        "production code must read time through nostream_core::clock::Clock, not the system clock:\n{}",
        violations.join("\n")
    );
}

#[test]
fn macro_invocation_promotes_clock_import() {
    assert_scan(
        "macro_rules! import_clock { () => { use std::time::SystemTime as WallTime; }; } import_clock!(); fn probe() { let _ = WallTime::now(); }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn macro_invocation_delimiters_promote_clock_import() {
    assert_scan(
        "macro_rules! import_clock { () => { use std::time::SystemTime as WallTime; }; } import_clock!{}; fn probe() { let _ = WallTime::now(); }",
        &[(1, "SystemTime::now")],
    );
    assert_scan(
        "macro_rules! import_clock { () => { use std::time::SystemTime as WallTime; }; } import_clock![]; fn probe() { let _ = WallTime::now(); }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn uninvoked_macro_does_not_leak_clock_alias() {
    assert_scan(
        "macro_rules! import_clock { () => { use std::time::SystemTime as WallTime; }; } fn probe() { let _ = WallTime::now(); }",
        &[],
    );
    assert_scan(
        "macro_rules! m ( () => ( use std::time::SystemTime as W; ) ); fn probe() { let _ = W::now(); }",
        &[],
    );
    assert_scan(
        "macro_rules! m { () => { mod a { pub use std::time::SystemTime as Clock; } }; } fn probe() { let _ = a::Clock::now(); }",
        &[],
    );
}

#[test]
fn outer_alias_resolves_inside_macro_bodies() {
    assert_scan(
        "use std::time::SystemTime as W;\nmacro_rules! m { () => { fn f() { let _ = W::now(); } }; }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "use std::time::SystemTime as W;\nmacro_rules! m { () => { fn f() { let _ = W::now(); } }; }\nm!();",
        &[(2, "SystemTime::now")],
    );
}

#[test]
fn macro_promotion_stays_in_invoking_scope() {
    assert_scan(
        "fn f() { macro_rules! m { () => { use std::time::SystemTime as W; }; } m!(); let _ = W::now(); }\nfn g() { let _ = W::now(); }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn attribute_char_quote_does_not_hide_test_module() {
    assert_scan(
        "#[cfg(test)] #[cfg_attr(any(), foo('\"'))] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }",
        &[],
    );
    assert_scan(
        "#[cfg(test)] #[cfg_attr(any(), foo('\"'))] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
}

#[test]
fn attribute_char_brackets_do_not_change_bracket_depth() {
    assert_scan(
        "#[cfg(test)] #[cfg_attr(any(), foo(']'))] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "#[cfg(test)] #[cfg_attr(any(), foo('['))] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
}

#[test]
fn attribute_comments_do_not_hide_test_module() {
    assert_scan(
        "#[cfg(test)] #[doc = /* /* \" */ */ \"ok\"] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "#[cfg(test)] #[doc = /* \" */ \"ok\"] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
    assert_scan(
        "#[cfg(test)] #[doc = // \"\n\"ok\"] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(3, "Utc::now")],
    );
}

#[test]
fn attribute_lifetime_is_not_a_char_literal() {
    assert_scan(
        "#[cfg(test)] #[cfg_attr(any(), foo('a))] mod tests { fn t() { let _ = std::time::SystemTime::now(); } }\nfn prod() { let _ = chrono::Utc::now(); }",
        &[(2, "Utc::now")],
    );
}

#[test]
fn qualified_clock_alias_resolves_against_its_module() {
    assert_scan(
        "mod a { pub use std::time::SystemTime as Clock; } fn probe() { let _ = a::Clock::now(); }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn qualified_clock_alias_handles_nested_and_prefixed_paths() {
    assert_scan(
        "mod a { mod b { pub use chrono::Utc as Moment; } } fn probe() { let _ = a::b::Moment::now(); }",
        &[(1, "Utc::now")],
    );
    assert_scan(
        "mod a { pub use std::time::SystemTime as Clock; } fn probe() { let _ = crate::a::Clock::now(); }",
        &[(1, "SystemTime::now")],
    );
    assert_scan(
        "mod a { pub use std::time::SystemTime as Clock; } fn probe() { let _ = ::a::Clock::now(); }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn qualified_clock_alias_stays_in_named_module_and_shadows_local() {
    assert_scan(
        "use chrono::Utc as Clock; mod a {} fn probe() { let _ = a::Clock::now(); }",
        &[],
    );
    assert_scan(
        "mod a { pub use std::time::SystemTime as Clock; } mod b { fn f() { let _ = b::Clock::now(); } }",
        &[],
    );
    assert_scan(
        "mod a { pub use std::time::SystemTime as Clock; }\nfn probe() { use chrono::Utc as Clock; let _ = a::Clock::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "mod a {}\nfn probe() { let _ = a::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "use std::time::SystemTime as Clock;\nmod a { pub use chrono::Utc as Clock; }\nfn probe() { let _ = a::Clock::now(); }",
        &[(3, "Utc::now")],
    );
    assert_scan(
        "mod a { fn f() { let _ = a::SystemTime::now(); } }",
        &[(1, "SystemTime::now")],
    );
}

#[test]
fn multibyte_char_literals_do_not_mask_production() {
    assert_scan(
        "#[cfg(test)] mod tests { fn t(c: char) { let _ = matches!(c, 'é'|'{'); } }\nfn production() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "#[cfg(test)] mod tests { fn t(c: char) { let _ = matches!(c, '€'|'{'); } }\nfn production() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "#[cfg(test)] mod tests { fn t(c: char) { let _ = matches!(c, '🦀'|'{'); } }\nfn production() { let _ = std::time::SystemTime::now(); }",
        &[(2, "SystemTime::now")],
    );
}

#[test]
fn char_literal_end_handles_utf8_widths() {
    assert_eq!(char_literal_end("'é'".as_bytes(), 0), Some(4));
    assert_eq!(char_literal_end("'€'".as_bytes(), 0), Some(5));
    assert_eq!(char_literal_end("'🦀'".as_bytes(), 0), Some(6));
    assert_eq!(char_literal_end(b"'{'", 0), Some(3));
    assert_eq!(char_literal_end(b"'a", 0), None);
    assert_eq!(char_literal_end(b"'ab'", 0), None);
    assert_eq!(char_literal_end(b"''", 0), None);
    assert_eq!(char_literal_end(b"'\xFF'", 0), None);
    assert_eq!(char_literal_end(b"'\xC3''", 0), None);
}

#[test]
fn leading_nested_use_group_records_alias() {
    assert_scan(
        "use {std::{time::SystemTime as WallTime}};\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
}

#[test]
fn path_nested_use_group_records_alias() {
    assert_scan(
        "use std::{time::{SystemTime as WallTime}};\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
}

#[test]
fn deeper_nested_use_groups_record_aliases() {
    assert_scan(
        "use {std::{time::{SystemTime as WallTime}}};\nfn probe() { let _ = WallTime::now(); }",
        &[(2, "SystemTime::now")],
    );
    assert_scan(
        "use {std::{time::{SystemTime as W}}, chrono::{Utc as U}};\nfn probe() { let _ = W::now(); let _ = U::now(); }",
        &[(2, "Utc::now"), (2, "SystemTime::now")],
    );
}
