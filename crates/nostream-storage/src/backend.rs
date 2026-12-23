//! Backend selection and the LMDB environment. Mirrors `src/utils/event-store.ts` (the
//! selection half) and the storage boundary in `src/@types/adapters.ts`.

#[cfg(all(feature = "lmdb", unix))]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

#[cfg(any(feature = "lmdb", feature = "postgres"))]
use chrono::{DateTime, Utc};
#[cfg(any(feature = "lmdb", feature = "postgres"))]
use nostream_core::Clock;
use nostream_core::EventStoreBackend;

/// The instant a backend clock reads, truncated to the millisecond resolution `Clock`
/// exposes, falling back to the epoch when the clamped reading is outside chrono's range.
#[cfg(any(feature = "lmdb", feature = "postgres"))]
pub(crate) fn clock_now(clock: &dyn Clock) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(i64::try_from(clock.now_ms()).unwrap_or(i64::MAX))
        .unwrap_or(DateTime::UNIX_EPOCH)
}

#[cfg(feature = "lmdb")]
use heed::{Env, EnvFlags, EnvOpenOptions};

#[cfg(feature = "lmdb")]
use crate::error::{StorageError, StoreDirectoryIssue};
#[cfg(feature = "lmdb")]
use crate::lmdb::{LMDB_MAX_DBS, LMDB_MAX_READERS};

/// The directory one backend's data lives in, under the root a caller supplies.
/// `src/@types/adapters.ts` names the LMDB store as a directory of its own beside the
/// database it replaces.
pub const LMDB_DIR: &str = "lmdb";

/// The file heed keeps an environment's data in, under [`LMDB_DIR`]. The store never changes
/// it: another name would be a different environment to every existing reader of the path.
pub const LMDB_DATA_FILE: &str = "data.mdb";

/// The store directory inside `root`: `<root>/lmdb`.
///
/// One home for the shape, so the openers, the CLI's target check and its messages cannot
/// disagree about where the store is.
pub fn store_dir(root: &Path) -> PathBuf {
    root.join(LMDB_DIR)
}

/// The `data.mdb` of the store in `root`, whether or not it is there.
pub fn store_file(root: &Path) -> PathBuf {
    store_dir(root).join(LMDB_DATA_FILE)
}

/// Whether `root` holds a store this crate opened: `data.mdb` is a file.
pub fn store_exists(root: &Path) -> bool {
    store_file(root).is_file()
}

/// Resolves the data directory under `root` for one backend. A backend that keeps its data
/// somewhere other than a directory of its own answers `None`.
pub fn data_dir(root: &Path, backend: EventStoreBackend) -> Option<PathBuf> {
    match backend {
        EventStoreBackend::Lmdb => Some(store_dir(root)),
        EventStoreBackend::Postgres => None,
    }
}

#[cfg(all(feature = "lmdb", unix))]
const GROUP_OR_OTHER: u32 = 0o077;

/// Strips trailing `/` and `/.` components without resolving `..` so POSIX `lstat` does not
/// follow a final symlink.
#[cfg(feature = "lmdb")]
pub fn probe_path(path: &Path) -> PathBuf {
    path.components().collect()
}

// Operates on raw bytes because Linux's `Name:` field is arbitrary bytes, and validates all four
// `Uid:` columns (`real effective saved filesystem`) so malformed lines fail closed.
#[cfg(all(feature = "lmdb", unix))]
fn parse_effective_uid(status: &[u8]) -> Option<u32> {
    let line = status.split(|&byte| byte == b'\n').find(|line| {
        line.strip_prefix(b"Uid:")
            .is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_whitespace))
    })?;
    let rest = line.strip_prefix(b"Uid:")?;
    let mut fields = rest
        .split(u8::is_ascii_whitespace)
        .filter(|part| !part.is_empty());
    let mut parsed = [0u32; 4];
    for slot in &mut parsed {
        let field = fields.next()?;
        *slot = std::str::from_utf8(field).ok()?.parse().ok()?;
    }
    if fields.next().is_some() {
        return None;
    }
    Some(parsed[1])
}

#[cfg(all(feature = "lmdb", unix))]
fn effective_uid_from(status_path: &Path) -> Result<Option<u32>, StorageError> {
    let bytes = match std::fs::read(status_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StorageError::EffectiveUid {
                path: status_path.to_path_buf(),
                source,
            });
        }
    };
    parse_effective_uid(&bytes)
        .map(Some)
        .ok_or_else(|| StorageError::EffectiveUid {
            path: status_path.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "missing or malformed Uid line",
            ),
        })
}

/// Reads this process's effective uid from `/proc/self/status`.
///
/// Returns `Ok(None)` only when `/proc/self/status` is absent (`NotFound`); fails closed with
/// [`StorageError::EffectiveUid`] on read or parse errors.
#[cfg(all(feature = "lmdb", unix))]
pub fn effective_uid() -> Result<Option<u32>, StorageError> {
    effective_uid_from(Path::new("/proc/self/status"))
}

#[cfg(feature = "lmdb")]
fn judge_store_dir(
    path: &Path,
    metadata: &std::fs::Metadata,
    #[cfg(unix)] caller: Option<u32>,
) -> Result<(), StorageError> {
    if metadata.file_type().is_symlink() {
        return Err(StorageError::InsecureStoreDirectory {
            path: path.to_path_buf(),
            issue: StoreDirectoryIssue::Symlink,
        });
    }
    if !metadata.is_dir() {
        return Err(StorageError::InsecureStoreDirectory {
            path: path.to_path_buf(),
            issue: StoreDirectoryIssue::NotADirectory,
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        if let Some(caller) = caller
            && metadata.uid() != caller
        {
            return Err(StorageError::InsecureStoreDirectory {
                path: path.to_path_buf(),
                issue: StoreDirectoryIssue::WrongOwner {
                    owner: metadata.uid(),
                    caller,
                },
            });
        }
        let mode = metadata.permissions().mode() & 0o7777;
        if mode & GROUP_OR_OTHER != 0 {
            return Err(StorageError::InsecureStoreDirectory {
                path: path.to_path_buf(),
                issue: StoreDirectoryIssue::GroupOrOtherAccess { mode },
            });
        }
    }
    Ok(())
}

#[cfg(feature = "lmdb")]
fn verify_store_dir_for(path: &Path, #[cfg(unix)] caller: Option<u32>) -> Result<(), StorageError> {
    let probe = probe_path(path);
    let metadata = std::fs::symlink_metadata(&probe).map_err(|source| StorageError::OpenLmdb {
        path: path.to_path_buf(),
        source: heed::Error::Io(source),
    })?;
    #[cfg(unix)]
    {
        judge_store_dir(path, &metadata, caller)
    }
    #[cfg(not(unix))]
    {
        judge_store_dir(path, &metadata)
    }
}

/// Verifies an LMDB store directory if it already exists, returning `Ok(())` on `NotFound`.
#[cfg(all(feature = "lmdb", unix))]
pub fn verify_existing_store_dir_for(path: &Path, caller: Option<u32>) -> Result<(), StorageError> {
    let probe = probe_path(path);
    let metadata = match std::fs::symlink_metadata(&probe) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(StorageError::OpenLmdb {
                path: path.to_path_buf(),
                source: heed::Error::Io(source),
            });
        }
    };
    judge_store_dir(path, &metadata, caller)
}

// Pre-create guard for `LmdbEnv::open`; missing paths and lookup errors fall through to
// `DirBuilder::create` so they report `CreateDirectory`.
#[cfg(feature = "lmdb")]
fn verify_existing_store_dir(path: &Path) -> Result<(), StorageError> {
    let probe = probe_path(path);
    let Ok(metadata) = std::fs::symlink_metadata(&probe) else {
        return Ok(());
    };
    #[cfg(unix)]
    {
        let caller = effective_uid()?;
        judge_store_dir(path, &metadata, caller)
    }
    #[cfg(not(unix))]
    {
        judge_store_dir(path, &metadata)
    }
}

/// Verifies that an existing LMDB store directory at `path` is a real directory (not a symlink),
/// owned by the caller where `/proc/self/status` is present (failing closed on read/parse
/// errors), and admits no group or other access (`mode & 0o077 == 0`).
#[cfg(feature = "lmdb")]
pub fn verify_store_dir(path: &Path) -> Result<(), StorageError> {
    #[cfg(unix)]
    {
        let caller = effective_uid()?;
        verify_store_dir_for(path, caller)
    }
    #[cfg(not(unix))]
    {
        verify_store_dir_for(path)
    }
}

/// An opened LMDB environment, with the named databases the backend creates.
///
/// The constructor is the crate's single `unsafe` boundary. heed 0.20.5 marks
/// `EnvOpenOptions::open` unsafe because an LMDB environment memory-maps a file shared with
/// other processes and its guarantees collapse if the caller breaks the locking protocol.
/// heed itself upholds the in-process part: it canonicalizes the path, deduplicates through
/// a process-global registry, returns the *same* `Env` for a second open with equal options
/// and `Error::BadOpenOptions` when they differ (heed-0.20.5 `src/env.rs`, `OPENED_ENV`).
/// heed's documented preconditions, and where each stands today:
///
/// - **No long-lived transactions** — upheld by the code: every repository call opens a
///   transaction, uses it, and commits or drops it inside one `spawn_blocking` closure;
///   nothing holds one across an await.
/// - **No aborting the process with an active transaction** — relied on the operator for
///   SIGKILL-class exits; the daemon drain path must ensure a clean shutdown
///   (SIGINT/SIGTERM drain through `ShutdownState` does not abort mid-transaction).
/// - **No network filesystems** — relied on the operator: `open` accepts any path and only
///   `create_dir_all` before mapping; the daemon's backend factory must refuse a remote
///   location before this environment is wired into settings.
/// - **`NO_LOCK` requires self-managed concurrency; a broken lock file means
///   synchronization issues and possible UB** — split responsibility. The code guarantees
///   its half: the only flag it passes is `READ_ONLY`, for the verify opener, so `NO_LOCK`
///   is never in play and LMDB's own locking runs. The lock file belongs to LMDB: this crate
///   never reads, writes or removes it, and a read-only open recreates a missing `lock.mdb`
///   beside `data.mdb`. The operator must supply the rest: the data directory's lock file
///   must not be broken.
/// - **One `map_size` per path for the life of the process** — upheld by heed + propagated:
///   heed's per-process `OPENED_ENV` registry returns the same `Env` for a second open with
///   equal options and `Error::BadOpenOptions` when they differ, and `open` surfaces that
///   error to the caller rather than opening a second environment. `Env::resize` is unsafe
///   as well, so the map is sized once and never grown.
#[cfg(feature = "lmdb")]
#[derive(Debug, Clone)]
pub struct LmdbEnv {
    env: Env,
    path: PathBuf,
}

#[cfg(feature = "lmdb")]
impl LmdbEnv {
    /// Opens (creating if needed) an LMDB environment at `path` with `map_size` bytes, room
    /// for the backend's named databases and its reader slots. Existing directories are verified
    /// through [`verify_store_dir`] before creating or mapping anything.
    pub fn open(path: impl Into<PathBuf>, map_size: usize) -> Result<Self, StorageError> {
        let path = path.into();
        verify_existing_store_dir(&path)?;
        // 0700, not the umask's answer: the directory holds a relay's whole dataset, and on a
        // host whose umask is 002 `create_dir_all` leaves it group-writable, which is both a
        // wider audience than the store's own 0600 files and something the migration's target
        // check refuses on the next run.
        #[cfg(unix)]
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)
            .map_err(|source| StorageError::CreateDirectory {
                path: path.clone(),
                source,
            })?;
        #[cfg(not(unix))]
        std::fs::create_dir_all(&path).map_err(|source| StorageError::CreateDirectory {
            path: path.clone(),
            source,
        })?;

        let env = Self::open_with(&path, map_size, EnvFlags::empty())?;
        Ok(Self { env, path })
    }

    /// Opens an existing LMDB environment at `path` read-only, creating no directory or
    /// `data.mdb`.
    ///
    /// The directory is verified through [`verify_store_dir`] before mapping. A path with no
    /// environment is heed's error rather than a new file; once verified, LMDB's `READ_ONLY`
    /// open still recreates a missing `lock.mdb` beside an existing `data.mdb` (see [`LmdbEnv`]).
    /// `READ_ONLY` takes no write lock, and this constructor opens no transaction of its own.
    ///
    /// heed answers `Error::BadOpenOptions` for a second open of one path with different
    /// options, and its registry holds the environment process-wide, so dropping a handle does
    /// not free the path: a caller that already opened this path writable cannot then open it
    /// read-only, or the other way round, and a caller that needs the writable one afterwards
    /// must not open it here first.
    pub fn open_existing(path: impl Into<PathBuf>, map_size: usize) -> Result<Self, StorageError> {
        let path = path.into();
        let env = Self::open_with(&path, map_size, EnvFlags::READ_ONLY)?;
        Ok(Self { env, path })
    }

    /// The one place this crate opens an environment, so the `unsafe` precondition list above
    /// and the store-directory check are answered once and `open` and `open_existing` cannot
    /// drift apart.
    fn open_with(path: &Path, map_size: usize, flags: EnvFlags) -> Result<Env, StorageError> {
        verify_store_dir(path)?;
        // # Safety: the preconditions on `LmdbEnv` above, each marked upheld or relied-on:
        // no env flags beyond `READ_ONLY` when the caller passes it (LMDB's locking runs, and
        // the write half of the list is vacuous), transactions never escape the closure they
        // are opened in, and heed's per-process dedup turns a second open into the same Env or
        // BadOpenOptions. The network-filesystem precondition rests on the operator passing a
        // local path; see the list above.
        #[allow(unsafe_code)]
        let env = unsafe {
            EnvOpenOptions::new()
                .map_size(map_size)
                .max_dbs(LMDB_MAX_DBS)
                .max_readers(LMDB_MAX_READERS)
                .flags(flags)
                .open(path)
        }
        .map_err(|source| StorageError::OpenLmdb {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(env)
    }

    /// The environment handle, for the repository implementations.
    pub fn env(&self) -> &Env {
        &self.env
    }

    /// The directory the environment was opened from.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(all(test, feature = "lmdb", unix))]
mod tests {
    #![allow(clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn probe_path_strips_trailing_slashes_and_curdir_without_resolving_parent_dir() {
        use std::ffi::OsStr;

        // Compare raw OsStr spellings because `PathBuf::eq` normalizes components and would pass
        // even if `probe_path` returned the input unchanged.
        assert_eq!(
            probe_path(Path::new("/tmp/root/lmdb/")).as_os_str(),
            OsStr::new("/tmp/root/lmdb")
        );
        assert_eq!(
            probe_path(Path::new("/tmp/root/lmdb///")).as_os_str(),
            OsStr::new("/tmp/root/lmdb")
        );
        assert_eq!(
            probe_path(Path::new("/tmp/root/lmdb/.")).as_os_str(),
            OsStr::new("/tmp/root/lmdb")
        );
        assert_eq!(
            probe_path(Path::new("/tmp/root/lmdb/./")).as_os_str(),
            OsStr::new("/tmp/root/lmdb")
        );
        assert_eq!(
            probe_path(Path::new("/tmp/root/sub/../lmdb/")).as_os_str(),
            OsStr::new("/tmp/root/sub/../lmdb")
        );
        assert_eq!(probe_path(Path::new("/")).as_os_str(), OsStr::new("/"));
        assert_eq!(probe_path(Path::new(".")).as_os_str(), OsStr::new("."));
    }

    #[test]
    fn parse_effective_uid_reads_the_second_uid_field() {
        let status =
            b"Name:\tnostreamd\nUid:\t1000\t1001\t1001\t1001\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_effective_uid(status), Some(1001));
        let non_utf8_name = b"Name:\t\xff\xfeproc\nUid:\t1000\t1002\t1002\t1002\n";
        assert_eq!(
            parse_effective_uid(non_utf8_name),
            Some(1002),
            "non-UTF-8 process name must not break Uid parsing"
        );
        assert_eq!(parse_effective_uid(b"Name:\tnostreamd\n"), None);
        assert_eq!(
            parse_effective_uid(b"UidExtra:\t1000\t1001\t1001\t1001\n"),
            None
        );
        assert_eq!(parse_effective_uid(b"Uid:\t1000\n"), None);
        assert_eq!(
            parse_effective_uid(b"Uid:\tinvalid\t1001\t1001\t1001\n"),
            None
        );
        assert_eq!(
            parse_effective_uid(b"Uid:\t1000\tnot-a-uid\t1001\t1001\n"),
            None
        );
        assert_eq!(parse_effective_uid(b"Uid:\t1000\t1001\t1001\n"), None);
        assert_eq!(
            parse_effective_uid(b"Uid:\t1000\t1001\t1001\t1001\t1002\n"),
            None
        );
    }

    #[test]
    fn effective_uid_from_fails_closed_when_status_exists_but_cannot_be_read_or_parsed() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let directory = tempfile::tempdir().expect("tempdir");

        let missing = directory.path().join("missing-status");
        assert_eq!(
            effective_uid_from(&missing).expect("missing procfs returns Ok(None)"),
            None
        );

        let valid = directory.path().join("valid-status");
        std::fs::write(&valid, b"Name:\t\xff\xfe\nUid:\t500\t501\t501\t501\n")
            .expect("write valid status");
        assert_eq!(
            effective_uid_from(&valid).expect("valid status parses"),
            Some(501)
        );

        let malformed = directory.path().join("malformed-status");
        std::fs::write(&malformed, b"Uid:\tinvalid\t501\t501\t501\n")
            .expect("write malformed status");
        let parse_error =
            effective_uid_from(&malformed).expect_err("malformed Uid line must fail closed");
        assert!(
            matches!(
                parse_error,
                StorageError::EffectiveUid { ref path, ref source }
                    if path == &malformed && source.kind() == std::io::ErrorKind::InvalidData
            ),
            "unexpected parse error: {parse_error:?}"
        );

        let unreadable = directory.path().join("unreadable-status");
        std::fs::write(&unreadable, b"Uid:\t500\t501\t501\t501\n")
            .expect("write unreadable status");
        let owner = std::fs::symlink_metadata(&unreadable)
            .expect("metadata")
            .uid();
        if owner != 0 {
            std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000))
                .expect("chmod 0000");
            let read_error =
                effective_uid_from(&unreadable).expect_err("unreadable status must fail closed");
            assert!(
                matches!(
                    read_error,
                    StorageError::EffectiveUid { ref path, ref source }
                        if path == &unreadable && source.kind() == std::io::ErrorKind::PermissionDenied
                ),
                "unexpected read error: {read_error:?}"
            );
            std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o600))
                .expect("restore permissions for cleanup");
        }
    }

    #[test]
    fn a_store_directory_owned_by_another_user_is_refused() {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};

        let directory = tempfile::tempdir().expect("tempdir");
        let store = store_dir(directory.path());
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&store)
            .expect("create 0700 store dir");

        let owner = std::fs::symlink_metadata(&store)
            .expect("store dir metadata")
            .uid();
        let other = if owner == 0 { 1 } else { 0 };

        let error = verify_store_dir_for(&store, Some(other))
            .expect_err("a foreign-owned 0700 directory must be refused");
        assert!(
            matches!(
                error,
                StorageError::InsecureStoreDirectory {
                    ref path,
                    issue: StoreDirectoryIssue::WrongOwner {
                        owner: actual,
                        caller,
                    },
                } if path == &store && actual == owner && caller == other
            ),
            "unexpected error: {error:?}"
        );

        assert!(
            verify_store_dir_for(&store, Some(owner)).is_ok(),
            "the owning user is accepted"
        );
        let caller = effective_uid().expect("effective uid");
        if Path::new("/proc/self/status").exists() {
            assert_eq!(
                caller,
                Some(owner),
                "/proc/self/status reports the running user's effective uid"
            );
        } else {
            assert_eq!(
                caller, None,
                "without /proc/self/status, effective_uid reports None"
            );
        }
    }
}
