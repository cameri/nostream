//! The clock statement guard: production Rust outside `clock.rs` reads time through
//! `nostream_core::clock::Clock`, never the system clock directly.
//!
//! Test-support modules gated by `cfg(test)` and the LMDB testing fixtures are not production
//! code; the scan skips them, and it skips only the brace-delimited module following
//! `#[cfg(test)]`, so production code after a mid-file test module is still scanned.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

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

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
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

fn char_literal_end(bytes: &[u8], index: usize) -> Option<usize> {
    let next = *bytes.get(index + 1)?;
    if next == b'\\' {
        let mut cursor = index + 2;
        let limit = (index + 14).min(bytes.len());
        while cursor < limit {
            if bytes[cursor] == b'\'' {
                return Some(cursor + 1);
            }
            if bytes[cursor] == b'\\' {
                cursor += 1;
            }
            cursor += 1;
        }
        return None;
    }
    if next != b'\'' && bytes.get(index + 2) == Some(&b'\'') {
        return Some(index + 3);
    }
    None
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
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'"' {
                    index += 1;
                    break;
                }
                index += 1;
            }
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
    let mut search_from = 0usize;
    while let Some(offset) = find_bytes(&bytes[search_from..], needle) {
        let start = search_from + offset;
        let mut index = skip_ws_and_comments(bytes, start + needle.len());
        while bytes[index..].starts_with(b"#[") {
            index = skip_ws_and_comments(bytes, skip_attribute(bytes, index));
        }
        if bytes[index..].starts_with(b"pub") {
            let mut after_pub = skip_ws_and_comments(bytes, index + 3);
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
            index = after_pub;
        }
        let is_mod = bytes[index..].starts_with(b"mod")
            && bytes.get(index + 3).is_none_or(|byte| !is_ident(*byte));
        if is_mod {
            let mut cursor = skip_ws_and_comments(bytes, index + 3);
            while cursor < bytes.len() && is_ident(bytes[cursor]) {
                cursor += 1;
            }
            cursor = skip_ws_and_comments(bytes, cursor);
            if bytes.get(cursor) == Some(&b'{') {
                let end = find_matching_brace(bytes, cursor);
                ranges.push((start, end));
                search_from = end;
                continue;
            }
        }
        search_from = start + 1;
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

fn scan_source(source: &str) -> Vec<(usize, &'static str)> {
    let production = production_text(source);
    let mut hits = Vec::new();
    for (index, line) in production.lines().enumerate() {
        for needle in NEEDLES {
            if line.contains(needle) {
                hits.push((index + 1, needle));
            }
        }
    }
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
