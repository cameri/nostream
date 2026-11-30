//! The settings loader: `nostream_config::load`.
//!
//! Each input is planted as an operator's settings file in a scratch directory the harness
//! creates for itself (0700, unique per execution, removed when the execution ends) and loaded
//! with the shipped `resources/default-settings.yaml` as the defaults. `load` derives the
//! user file's name from `config_base_dir` — `<dir>/settings.yaml`, then `<dir>/settings.json`
//! when the first is absent (`crates/nostream-config/src/load.rs:168,179`) — and never reads
//! `SettingsPaths.settings_file`/`legacy_settings_file`, whose only other reader is the save
//! path. So the input goes to `settings.yaml`, or to `settings.json` when its last byte is odd,
//! which is the one byte that selects between the loader's two parses.
//!
//! Invariants, on every input with no early return:
//!
//! - `load` returns `Ok` and `outcome.used_defaults || outcome.issues.is_empty()`: the fallback
//!   rule (`crates/nostream-config/src/load.rs:390-439`) never reports issues without having
//!   substituted the defaults;
//! - liveness: when the input does not parse as the route's document format, or parses to a
//!   value that is neither null nor a mapping, `outcome.used_defaults` is `true` — a harness
//!   that planted the document somewhere `load` never reads would answer every one of those
//!   inputs with `used_defaults = false, issues = []` and pass the first invariant vacuously.

#![no_main]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use libfuzzer_sys::fuzz_target;
use serde_yaml::Value;

fuzz_target!(|data: &[u8]| {
    let scratch = ScratchDirectory::create();
    let directory = scratch.path();
    let json_route = data.last().is_some_and(|byte| byte % 2 == 1);
    let (planted, stale) = if json_route {
        ("settings.json", "settings.yaml")
    } else {
        ("settings.yaml", "settings.json")
    };

    let _ = fs::remove_file(directory.join(stale));
    fs::write(directory.join(planted), data).expect("plant the settings document");

    let mut paths = nostream_config::SettingsPaths::from_config_dir(directory, directory);
    paths.default_settings_file = defaults_file();

    let outcome = nostream_config::load(&paths).expect("the shipped defaults always load");

    assert!(
        outcome.used_defaults || outcome.issues.is_empty(),
        "issues without a fallback: {:?}",
        outcome.issues
    );

    if expects_fallback(data, json_route) {
        assert!(
            outcome.used_defaults,
            "a document the loader cannot use answered used_defaults=false: {:?}",
            String::from_utf8_lossy(data)
        );
    }
});

/// The directory one execution plants its document in.
///
/// Created with `create_dir`, not `create_dir_all`: a directory that already exists is a harness
/// failure rather than one this process adopts. The 0700 mode and the per-execution suffix keep
/// another user from planting a `settings.yaml` symlink for `fs::write` to follow, and `Drop`
/// removes the directory and the planted document when the execution ends.
struct ScratchDirectory(PathBuf);

impl ScratchDirectory {
    fn create() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let directory = std::env::temp_dir().join(format!(
            "nostream-fuzz-settings-{}-{nanos:032x}-{:x}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;

            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .expect("create the fuzz scratch directory; an existing one is a harness failure");
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&directory)
            .expect("create the fuzz scratch directory; an existing one is a harness failure");

        Self(directory)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The repository's shipped defaults: this crate's manifest directory is `fuzz/`.
fn defaults_file() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/default-settings.yaml")
}

/// Whether the loader must reject this input, decided with the parser the planted file selects.
///
/// A value of `null` is not a rejection: `load_user_settings` turns it into an empty mapping,
/// which merges to the defaults with no issue. Neither is a mapping, which the validator then
/// grades on its own.
fn expects_fallback(data: &[u8], json_route: bool) -> bool {
    if json_route {
        return match serde_json::from_slice::<serde_json::Value>(data) {
            Ok(serde_json::Value::Null) => false,
            Ok(value) => !value.is_object(),
            Err(_) => true,
        };
    }

    match serde_yaml::from_slice::<Value>(data) {
        // `load_user_settings` maps a null document to an empty override set, and
        // `Value::is_null` untags first: `!tag` on an empty node is null to the loader too.
        Ok(value) if value.is_null() => false,
        Ok(Value::Mapping(_)) => false,
        Ok(_) => true,
        Err(_) => true,
    }
}
