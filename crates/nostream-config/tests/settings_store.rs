//! The settings file's own permissions, at the instant it is created.
//!
//! | case | what it proves |
//! |---|---|
//! | `the_settings_file_is_private_from_creation` | with a `022` umask the document is `0600` the moment the handle exists, so another local user never sees it |
//! | `a_stale_temporary_file_does_not_fail_the_save` | a `.settings.<pid>.0.tmp` left by an interrupted save of an earlier process that wore this pid is stepped over, not fatal |
//! | `repeated_saves_at_one_timestamp_keep_both_backups` | two saves at one timestamp land in distinct exclusive slots, both owner-only |
//! | `backup_slot_allocation_stops_at_the_cap` | 999 occupied slots let the thousandth succeed; 1,000 refuse without writing |
//! | `free_backup_timestamp_skips_occupied_slots_and_stops_at_the_cap` | the shared allocator skips occupied slots and refuses at the cap |
//! | `unrenderable_backup_timestamps_are_refused` | a timestamp without a valid filename or a step past year 9999 refuses without writing |
//! | `a_failed_backup_read_removes_its_partial_slot` | a backup copy that fails after exclusive creation removes the partial file |
//! | `a_backup_open_error_returns_a_write_refusal` | an open error other than `AlreadyExists` is returned as a write refusal |
//!
//! The case runs in a child process of its own, because `umask` is process-wide, and the one
//! that matters is the shell's. A thread watches the config directory while the save runs, so
//! the mode asserted is the mode during the write and not the mode after the rename.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nostream_config::paths::SettingsPaths;

/// The variable that marks the child, which does the assertions.
const CHILD: &str = "NOSTREAM_SETTINGS_STORE_MODE_CHILD";

/// A document large enough that the temporary file exists, and is written to, for long enough
/// that the watcher sees it: the window the finding describes is one syscall wide on a small
/// document.
const DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

fn temporary_settings_files(directory: &Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(".settings.") && name.ends_with(".tmp"))
                .collect()
        })
        .unwrap_or_default()
}

/// The mode of every temporary file the watcher saw, as it saw it.
fn observed_temporary_modes(
    directory: &Path,
    document: &serde_yaml::Value,
    paths: &SettingsPaths,
) -> Vec<u32> {
    let observed: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let watcher = {
        let directory: PathBuf = directory.to_path_buf();
        let observed = Arc::clone(&observed);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok(entries) = std::fs::read_dir(&directory) else {
                    continue;
                };
                for entry in entries.filter_map(|entry| entry.ok()) {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !name.starts_with(".settings.") || !name.ends_with(".tmp") {
                        continue;
                    }
                    if let Ok(metadata) = entry.metadata() {
                        let mode = metadata.permissions().mode() & 0o777;
                        observed
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push(mode);
                    }
                }
            }
        })
    };

    nostream_config::store::save_with_backup(paths, document, chrono::Utc::now())
        .expect("the settings save");
    stop.store(true, Ordering::Relaxed);
    watcher.join().expect("the watcher");

    Arc::try_unwrap(observed)
        .expect("one owner")
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn the_settings_file_is_private_from_creation() {
    if std::env::var_os(CHILD).is_some() {
        assert_private_from_creation();
        return;
    }

    // The shell sets the umask; the document's own mode must not depend on it.
    let executable = std::env::current_exe().expect("the test binary");
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(r#"umask 022; exec "$0" --exact the_settings_file_is_private_from_creation"#)
        .arg(&executable)
        .env(CHILD, "1")
        .output()
        .expect("the child test run");
    assert!(
        output.status.success(),
        "the child case failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_private_from_creation() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    // A config directory other local users may read: the file is what has to be private.
    std::fs::set_permissions(&config_dir, std::fs::Permissions::from_mode(0o755))
        .expect("the config directory's mode");
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755))
        .expect("the parent directory's mode");

    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    let document: serde_yaml::Value =
        serde_yaml::from_str(&format!("info:\n  name: {}\n", "x".repeat(DOCUMENT_BYTES)))
            .expect("the document");

    let observed = observed_temporary_modes(&config_dir, &document, &paths);
    assert!(
        !observed.is_empty(),
        "the watcher must see the temporary file, or this case proves nothing"
    );
    let readable: Vec<String> = observed
        .iter()
        .filter(|mode| *mode & 0o077 != 0)
        .map(|mode| format!("{mode:o}"))
        .collect();
    assert_eq!(
        readable,
        Vec::<String>::new(),
        "the document was readable by another local user while it was being written, at these \
         modes as the watcher saw them: {:?}",
        observed
            .iter()
            .map(|mode| format!("{mode:o}"))
            .collect::<Vec<_>>()
    );

    let mode = std::fs::metadata(&paths.settings_file)
        .expect("the settings file")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o600,
        "the settings file must be private from creation, not made private afterwards"
    );

    assert_eq!(
        temporary_settings_files(&config_dir),
        Vec::<String>::new(),
        "a save leaves no temporary file behind"
    );

    let written = std::fs::read_to_string(&paths.settings_file).expect("the settings file");
    let parsed: serde_yaml::Value = serde_yaml::from_str(&written).expect("the written document");
    assert_eq!(
        parsed, document,
        "the save writes the document it was given"
    );
}

#[test]
fn a_stale_temporary_file_does_not_fail_the_save() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);

    // The save this process makes is its first, so it reaches for `.0` first; that name is an
    // interrupted save's, from a process that wore this pid before this one.
    let stale = config_dir.join(format!(".settings.{}.0.tmp", std::process::id()));
    std::fs::write(&stale, "info:\n  name: stale\n").expect("the stale temporary file");

    let document: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Example\n").expect("the document");
    nostream_config::store::save_with_backup(&paths, &document, chrono::Utc::now())
        .expect("a stale temporary name from an earlier process must not fail this save");

    let mode = std::fs::metadata(&paths.settings_file)
        .expect("the settings file")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the saved file is still private");

    let stale_content = std::fs::read_to_string(&stale).expect("the stale file is left alone");
    assert_eq!(
        stale_content, "info:\n  name: stale\n",
        "the save steps over another writer's file instead of removing or overwriting it"
    );

    let mut temporaries = temporary_settings_files(&config_dir);
    temporaries.sort();
    assert_eq!(
        temporaries,
        vec![format!(".settings.{}.0.tmp", std::process::id())],
        "the fresh save leaves no second temporary file"
    );
}

fn seed_occupied_epoch_slots(paths: &SettingsPaths, count: usize) {
    std::fs::create_dir_all(&paths.backups_dir).expect("the backups directory");
    let at = chrono::DateTime::UNIX_EPOCH;
    for index in 0..count {
        let name = nostream_config::store::backup_filename(
            at + chrono::Duration::milliseconds(index as i64),
        );
        std::fs::write(paths.backups_dir.join(name), "occupied: true\n")
            .expect("an occupied backup");
    }
}

#[test]
fn repeated_saves_at_one_timestamp_keep_both_backups() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);

    let initial: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Initial\n").expect("the document");
    std::fs::write(
        &paths.settings_file,
        serde_yaml::to_string(&initial).expect("the yaml"),
    )
    .expect("the initial settings file");

    let at = chrono::DateTime::UNIX_EPOCH;
    let first: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: First\n").expect("the document");
    let second: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Second\n").expect("the document");

    nostream_config::store::save_with_backup(&paths, &first, at).expect("the first save");
    nostream_config::store::save_with_backup(&paths, &second, at).expect("the second save");

    let first_backup = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(at));
    let second_backup = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(
            at + chrono::Duration::milliseconds(1),
        ));
    let read = |path: &Path| -> serde_yaml::Value {
        serde_yaml::from_str(&std::fs::read_to_string(path).expect("the backup file"))
            .expect("the backup yaml")
    };
    assert_eq!(
        read(&first_backup),
        initial,
        "the first backup holds the displaced initial settings"
    );
    assert_eq!(
        read(&second_backup),
        first,
        "the second backup holds the displaced first save"
    );
    assert_eq!(
        serde_yaml::from_str::<serde_yaml::Value>(
            &std::fs::read_to_string(&paths.settings_file).expect("the settings file")
        )
        .expect("the settings yaml"),
        second,
        "the last save is the settings document"
    );
    for backup in [&first_backup, &second_backup] {
        let mode = std::fs::metadata(backup)
            .expect("the backup metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "a backup is owner-only: {backup:?}");
    }
}

#[test]
fn backup_slot_allocation_stops_at_the_cap() {
    let at = chrono::DateTime::UNIX_EPOCH;
    let initial: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Initial\n").expect("the document");
    let next: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Next\n").expect("the document");

    // 999 occupied slots: the thousandth candidate succeeds.
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    std::fs::write(
        &paths.settings_file,
        serde_yaml::to_string(&initial).expect("the yaml"),
    )
    .expect("the initial settings file");
    seed_occupied_epoch_slots(&paths, 999);

    nostream_config::store::save_with_backup(&paths, &next, at)
        .expect("the thousandth candidate is free");
    let last_slot = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(
            at + chrono::Duration::milliseconds(999),
        ));
    assert!(
        last_slot.is_file(),
        "the save landed at the last allowed slot"
    );
    for index in 0..999 {
        let occupied = paths
            .backups_dir
            .join(nostream_config::store::backup_filename(
                at + chrono::Duration::milliseconds(index as i64),
            ));
        assert_eq!(
            std::fs::read_to_string(&occupied).expect("an occupied backup"),
            "occupied: true\n",
            "an occupied slot is left intact"
        );
    }

    // 1,000 occupied slots: the cap refuses before any write.
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    std::fs::write(
        &paths.settings_file,
        serde_yaml::to_string(&initial).expect("the yaml"),
    )
    .expect("the initial settings file");
    seed_occupied_epoch_slots(&paths, 1000);

    let settings_before = std::fs::read(&paths.settings_file).expect("the settings file");
    let mut before_names: Vec<String> = std::fs::read_dir(&paths.backups_dir)
        .expect("the backups directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    before_names.sort();

    let error = nostream_config::store::save_with_backup(&paths, &next, at)
        .expect_err("all thousand candidates are occupied");
    match error {
        nostream_config::ConfigError::Write { path, source } => {
            assert_eq!(
                path, paths.backups_dir,
                "the refusal names the backups directory"
            );
            assert_eq!(
                source.kind(),
                std::io::ErrorKind::AlreadyExists,
                "the refusal carries the allocator error shape"
            );
        }
        other => panic!("expected a write refusal, got {other:?}"),
    }
    assert_eq!(
        std::fs::read(&paths.settings_file).expect("the settings file"),
        settings_before,
        "a refused save leaves the settings document unchanged"
    );
    let mut after_names: Vec<String> = std::fs::read_dir(&paths.backups_dir)
        .expect("the backups directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    after_names.sort();
    assert_eq!(
        after_names, before_names,
        "a refused save creates no backup"
    );
}

fn assert_slot_refusal(error: nostream_config::ConfigError, backups_dir: &Path) {
    match error {
        nostream_config::ConfigError::Write { path, source } => {
            assert_eq!(path, backups_dir, "the refusal names the backups directory");
            assert_eq!(
                source.kind(),
                std::io::ErrorKind::AlreadyExists,
                "the refusal carries the allocator error shape"
            );
        }
        other => panic!("expected a write refusal, got {other:?}"),
    }
}

#[test]
fn free_backup_timestamp_skips_occupied_slots_and_stops_at_the_cap() {
    let at = chrono::DateTime::UNIX_EPOCH;
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    seed_occupied_epoch_slots(&paths, 999);

    let free = nostream_config::store::free_backup_timestamp(&paths, at)
        .expect("the thousandth candidate is free");
    assert_eq!(
        free,
        at + chrono::Duration::milliseconds(999),
        "the allocator skips every occupied slot"
    );

    let last = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(
            at + chrono::Duration::milliseconds(999),
        ));
    std::fs::write(&last, "occupied: true\n").expect("the thousandth occupied slot");
    let error = nostream_config::store::free_backup_timestamp(&paths, at)
        .expect_err("the thousandth occupied slot exhausts the cap");
    assert_slot_refusal(error, &paths.backups_dir);
}

#[test]
fn unrenderable_backup_timestamps_are_refused() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    let document: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Example\n").expect("the document");
    std::fs::write(
        &paths.settings_file,
        serde_yaml::to_string(&document).expect("the yaml"),
    )
    .expect("the settings file");
    let settings_before = std::fs::read(&paths.settings_file).expect("the settings file");

    let at_max = chrono::DateTime::<chrono::Utc>::MAX_UTC;
    assert_slot_refusal(
        nostream_config::store::free_backup_timestamp(&paths, at_max)
            .expect_err("a six-digit year has no backup filename"),
        &paths.backups_dir,
    );
    assert_slot_refusal(
        nostream_config::store::save_with_backup(&paths, &document, at_max)
            .expect_err("a save cannot render a backup filename"),
        &paths.backups_dir,
    );

    let last = "9999-12-31T23:59:59.999Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .expect("the last four-digit timestamp");
    std::fs::create_dir_all(&paths.backups_dir).expect("the backups directory");
    let occupied = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(last));
    std::fs::write(&occupied, "occupied: true\n").expect("the occupied last slot");

    assert_slot_refusal(
        nostream_config::store::free_backup_timestamp(&paths, last)
            .expect_err("the next candidate leaves the four-digit year"),
        &paths.backups_dir,
    );
    assert_slot_refusal(
        nostream_config::store::save_with_backup(&paths, &document, last)
            .expect_err("the next save candidate leaves the four-digit year"),
        &paths.backups_dir,
    );

    assert_eq!(
        std::fs::read(&paths.settings_file).expect("the settings file"),
        settings_before,
        "an unrenderable timestamp leaves the settings document unchanged"
    );
    assert_eq!(
        std::fs::read_dir(&paths.backups_dir)
            .expect("the backups directory")
            .count(),
        1,
        "only the occupied slot exists; no backup was created"
    );
}

#[test]
fn a_failed_backup_read_removes_its_partial_slot() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    // A directory at the settings path exists() but cannot be read as a document, so the
    // backup copy fails after its exclusive destination was created.
    std::fs::create_dir_all(&paths.settings_file).expect("a settings directory");
    let document: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Example\n").expect("the document");
    let at = chrono::DateTime::UNIX_EPOCH;
    let expected = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(at));

    let error = nostream_config::store::save_with_backup(&paths, &document, at)
        .expect_err("the previous settings document cannot be read");
    match error {
        nostream_config::ConfigError::Write { path, source } => {
            assert_eq!(path, expected, "the refusal names the backup destination");
            assert_eq!(source.kind(), std::io::ErrorKind::IsADirectory);
        }
        other => panic!("expected a write refusal, got {other:?}"),
    }
    assert_eq!(
        std::fs::read_dir(&paths.backups_dir)
            .expect("the backups directory")
            .count(),
        0,
        "the partial backup file is removed"
    );
}

#[test]
fn a_backup_open_error_returns_a_write_refusal() {
    let temp = tempfile::tempdir().expect("a temporary directory");
    let config_dir = temp.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("the config directory");
    let paths = SettingsPaths::from_config_dir(temp.path(), &config_dir);
    let document: serde_yaml::Value =
        serde_yaml::from_str("info:\n  name: Example\n").expect("the document");
    std::fs::write(
        &paths.settings_file,
        serde_yaml::to_string(&document).expect("the yaml"),
    )
    .expect("the settings file");
    std::fs::create_dir_all(&paths.backups_dir).expect("the backups directory");
    std::fs::set_permissions(&paths.backups_dir, std::fs::Permissions::from_mode(0o555))
        .expect("a read-only backups directory");

    let at = chrono::DateTime::UNIX_EPOCH;
    let expected = paths
        .backups_dir
        .join(nostream_config::store::backup_filename(at));
    let result = nostream_config::store::save_with_backup(&paths, &document, at);
    std::fs::set_permissions(&paths.backups_dir, std::fs::Permissions::from_mode(0o755))
        .expect("the backups directory's mode");

    let error = result.expect_err("the backups directory rejects the new file");
    match error {
        nostream_config::ConfigError::Write { path, source } => {
            assert_eq!(path, expected, "the refusal names the candidate backup");
            assert_eq!(
                source.kind(),
                std::io::ErrorKind::PermissionDenied,
                "the open error is returned as a write refusal"
            );
        }
        other => panic!("expected a write refusal, got {other:?}"),
    }
    assert_eq!(
        std::fs::read_dir(&paths.backups_dir)
            .expect("the backups directory")
            .count(),
        0,
        "no backup file was created"
    );
}
