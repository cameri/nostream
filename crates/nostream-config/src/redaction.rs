//! Secret classification and redaction. Mirrors `src/utils/settings-redaction.ts`.

use std::collections::{BTreeMap, BTreeSet};

use serde_yaml::Value;

/// Keys whose values are secrets wherever they appear.
const SENSITIVE_SETTING_KEYS: [&str; 3] = ["passwordHash", "secret", "botToken"];

const TARGETS_PREFIX: &str = "admin.notifications.targets";

/// The placeholder a redacted value becomes.
const REDACTED: &str = "***";

fn last_key(path: &str) -> &str {
    let last = path.rsplit('.').next().unwrap_or(path);
    if let Some(inner) = last.strip_suffix(']')
        && let Some(bracket) = inner.rfind('[')
        && let Some(digits) = inner.get(bracket + 1..)
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return &last[..bracket];
    }
    last
}

/// As [`crate::path::parse_path`] reads a path: trimmed, and each segment trimmed.
fn normalize_settings_path(path: &str) -> String {
    path.trim()
        .split('.')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(".")
}

/// The bytes of [`TARGETS_PREFIX`] a path has matched, `None` once it leaves it: all the `url`
/// rule reads of a path, so the walk carries this instead of building each descendant's path.
#[derive(Clone, Copy, PartialEq)]
struct TargetsPrefix(Option<usize>);

impl TargetsPrefix {
    fn of(path: &str) -> Self {
        Self(Some(0)).then(path)
    }

    fn then(self, text: &str) -> Self {
        let Some(mut matched) = self.0 else {
            return self;
        };
        for byte in text.bytes() {
            match TARGETS_PREFIX.as_bytes().get(matched) {
                None => break,
                Some(&expected) if expected == byte => matched += 1,
                Some(_) => return Self(None),
            }
        }
        Self(Some(matched))
    }

    fn key(self, key: &str) -> Self {
        if self.0 == Some(0) {
            self.then(key)
        } else {
            self.then(".").then(key)
        }
    }

    /// The prefix holds no `[`, so the bracket alone settles it.
    fn index(self) -> Self {
        self.then("[")
    }

    fn matched(self) -> bool {
        self.0 == Some(TARGETS_PREFIX.len())
    }
}

/// `tail` is a path or a mapping key: only its last segment is read.
fn is_secret(tail: &str, prefix: TargetsPrefix) -> bool {
    let key = last_key(tail);
    SENSITIVE_SETTING_KEYS.contains(&key) || (key == "url" && prefix.matched())
}

/// Whether a settings path holds a secret.
///
/// Webhook URLs embed secrets (Discord/Slack tokens, signed HTTP endpoints), so `url` under
/// `admin.notifications.targets` is sensitive too.
pub fn is_sensitive_settings_path(path: &str) -> bool {
    let path = normalize_settings_path(path);
    is_secret(&path, TargetsPrefix::of(&path))
}

/// Whether a path may not be written through the settings editor.
pub fn is_write_protected_settings_path(path: &str) -> bool {
    path == "admin.passwordHash" || path.ends_with(".passwordHash")
}

/// Every write-protected value in a settings document, by its path.
///
/// A request names the path it writes, but a path above a protected value (replacing `admin`,
/// which holds `admin.passwordHash`) writes it too, so what is protected is read from the
/// document as it would be saved, not from the paths of the request.
pub fn collect_write_protected_settings(settings: &Value) -> BTreeMap<String, Value> {
    let mut found = BTreeMap::new();
    collect_write_protected(settings, "", &mut found);
    found
}

fn collect_write_protected(value: &Value, path: &str, found: &mut BTreeMap<String, Value>) {
    match value {
        Value::Sequence(entries) => {
            for (index, entry) in entries.iter().enumerate() {
                collect_write_protected(entry, &format!("{path}[{index}]"), found);
            }
        }
        Value::Mapping(mapping) => {
            for (key, entry) in mapping {
                let Some(name) = key.as_str() else {
                    continue;
                };
                let child = if path.is_empty() {
                    name.to_owned()
                } else {
                    format!("{path}.{name}")
                };
                if is_write_protected_settings_path(&child) {
                    found.insert(child, entry.clone());
                } else {
                    collect_write_protected(entry, &child, found);
                }
            }
        }
        _ => {}
    }
}

/// The write-protected paths whose value differs between two documents, added or removed ones
/// included.
pub fn changed_write_protected_settings_paths(before: &Value, after: &Value) -> Vec<String> {
    let before = collect_write_protected_settings(before);
    let after = collect_write_protected_settings(after);
    let paths: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .cloned()
        .collect()
}

/// Redacts one value by path.
pub fn redact_settings_value(path: &str, value: &Value) -> Value {
    let path = normalize_settings_path(path);
    let prefix = TargetsPrefix::of(&path);
    match value {
        Value::String(text) if is_secret(&path, prefix) && !text.is_empty() => {
            Value::String(REDACTED.to_owned())
        }
        other => walk(other, prefix),
    }
}

/// Redacts every secret in a settings document, walking arrays and objects.
pub fn redact_settings_secrets(value: &Value) -> Value {
    walk(value, TargetsPrefix::of(""))
}

fn walk(value: &Value, prefix: TargetsPrefix) -> Value {
    match value {
        Value::Sequence(entries) => Value::Sequence(
            entries
                .iter()
                .map(|entry| walk(entry, prefix.index()))
                .collect(),
        ),
        Value::Mapping(mapping) => {
            let mut result = serde_yaml::Mapping::new();
            for (key, entry) in mapping {
                let Some(key_name) = key.as_str() else {
                    result.insert(key.clone(), entry.clone());
                    continue;
                };
                let child = prefix.key(key_name);
                let redacted = match entry {
                    Value::String(text) if is_secret(key_name, child) && !text.is_empty() => {
                        Value::String(REDACTED.to_owned())
                    }
                    other => walk(other, child),
                };
                result.insert(key.clone(), redacted);
            }
            Value::Mapping(result)
        }
        other => other.clone(),
    }
}
