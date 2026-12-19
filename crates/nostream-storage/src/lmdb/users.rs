//! `UserRepository` against LMDB. Mirrors `src/repositories/user-repository.ts`.
//!
//! A user row is one value in the `users` database, keyed by the 32-byte pubkey. Every write
//! is one whole write transaction, so `admit_user` and the balance credit are atomic against
//! every other database.

use chrono::{DateTime, Utc};
use heed::{RoTxn, RwTxn};
use nostream_core::Pubkey;

use super::Databases;
use super::encoding;
use super::events;
use super::rows::{self, StoredUser};
use crate::error::StorageError;
use crate::repositories::{FieldUpdate, User, UserPatch};

/// The `meta` key holding the users revision counter.
const USERS_REVISION: &[u8] = b"users.revision";

/// The stored row of one pubkey.
pub(crate) fn load(
    txn: &RoTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
) -> Result<Option<StoredUser>, StorageError> {
    let Some(value) = databases.users.get(txn, pubkey.as_bytes())? else {
        return Ok(None);
    };
    rows::decode("users", value).map(Some)
}

/// Writes one user row, preserving nothing the caller did not supply.
pub(crate) fn store(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    stored: &StoredUser,
) -> Result<(), StorageError> {
    let value = rows::encode("users", stored)?;
    databases.users.put(txn, stored.pubkey.as_bytes(), &value)?;
    bump_revision(txn, databases)
}

/// The users revision counter, `0` before the first bump.
pub(crate) fn revision(txn: &RoTxn<'_>, databases: &Databases) -> Result<u64, StorageError> {
    match databases.meta.get(txn, USERS_REVISION)? {
        Some(value) => rows::decode("meta", value),
        None => Ok(0),
    }
}

/// Advances the users revision counter inside the caller's write transaction.
fn bump_revision(txn: &mut RwTxn<'_>, databases: &Databases) -> Result<(), StorageError> {
    let current = match databases.meta.get(txn, USERS_REVISION)? {
        Some(value) => rows::decode("meta", value)?,
        None => 0u64,
    };
    let next = current.saturating_add(1);
    let value = rows::encode("meta", &next)?;
    databases.meta.put(txn, USERS_REVISION, &value)?;
    Ok(())
}

/// `findByPubkey`: the full row as the capture's `fromDBUser` maps it.
pub(crate) fn find_by_pubkey(
    txn: &RoTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
) -> Result<Option<User>, StorageError> {
    Ok(load(txn, databases, pubkey)?.map(StoredUser::user))
}

/// `findAdmittedPubkeys`: the admitted, not-vanished pubkeys in ascending key order, which the
/// `users` database gives by construction (`src/repositories/user-repository.ts:126-137`).
pub(crate) fn find_admitted_pubkeys(
    txn: &RoTxn<'_>,
    databases: &Databases,
    limit: u64,
) -> Result<Vec<Pubkey>, StorageError> {
    let mut pubkeys = Vec::new();
    for entry in databases.users.iter(txn)? {
        if pubkeys.len() as u64 >= limit {
            break;
        }
        let (_, value) = entry?;
        let stored: StoredUser = rows::decode("users", value)?;
        if stored.is_admitted && !stored.is_vanished {
            pubkeys.push(stored.pubkey);
        }
    }
    Ok(pubkeys)
}

/// `upsert`: the flags the patch carries and `updated_at`, plus `tos_accepted_at` only when the
/// patch carries it. A flag the patch leaves `Absent` is `false` on a new row and left alone on
/// an existing one, as the Postgres merge does. `balance` and `created_at` are never touched.
pub(crate) fn upsert(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    patch: &UserPatch,
    now: DateTime<Utc>,
) -> Result<u64, StorageError> {
    let mut stored = match load(txn, databases, &patch.pubkey)? {
        Some(stored) => stored,
        None => StoredUser::new(patch.pubkey, encoding::micros(now)),
    };
    if let Some(is_admitted) = patch.is_admitted.value() {
        stored.is_admitted = *is_admitted;
    }
    if let Some(is_vanished) = patch.is_vanished.value() {
        stored.is_vanished = *is_vanished;
    }
    stored.updated_at = encoding::micros(now);
    match patch.tos_accepted_at {
        FieldUpdate::Absent => {}
        FieldUpdate::Clear => stored.tos_accepted_at = None,
        FieldUpdate::Set(value) => stored.tos_accepted_at = Some(encoding::micros(value)),
    }
    store(txn, databases, &stored)?;
    Ok(1)
}

/// `getBalanceByPubkey`: the stored balance, `0` when no row exists.
pub(crate) fn get_balance_by_pubkey(
    txn: &RoTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
) -> Result<i64, StorageError> {
    Ok(load(txn, databases, pubkey)?.map_or(0, |stored| stored.balance))
}

/// `upsertVanishState`: inserts a minimal row or updates only the vanished flag.
pub(crate) fn upsert_vanish_state(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
    vanished: bool,
    now: DateTime<Utc>,
) -> Result<u64, StorageError> {
    let mut stored = match load(txn, databases, pubkey)? {
        Some(stored) if stored.is_vanished == vanished => return Ok(1),
        Some(stored) => stored,
        None => StoredUser::new(*pubkey, encoding::micros(now)),
    };
    stored.is_vanished = vanished;
    stored.updated_at = encoding::micros(now);
    store(txn, databases, &stored)?;
    Ok(1)
}

/// The capture's `isVanished`: the stored flag, or one hydrated from a live vanish request.
///
/// Re-loads inside the caller's write transaction before it scans or writes, so a caller whose
/// earlier read found no row cannot overwrite a flag another writer committed in between: a row
/// that appeared is returned as stored rather than written over by the scan's answer.
pub(crate) fn is_vanished(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
    now: DateTime<Utc>,
) -> Result<bool, StorageError> {
    if let Some(stored) = load(txn, databases, pubkey)? {
        return Ok(stored.is_vanished);
    }
    let vanished = events::has_active_request_to_vanish(txn, databases, pubkey)?;
    upsert_vanish_state(txn, databases, pubkey, vanished, now)?;
    Ok(vanished)
}

/// `admitUser`: the schema function's upsert, which a write transaction makes atomic.
pub(crate) fn admit_user(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
    admitted_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let mut stored = match load(txn, databases, pubkey)? {
        Some(stored) => stored,
        None => StoredUser::new(*pubkey, encoding::micros(now)),
    };
    stored.is_admitted = true;
    stored.tos_accepted_at = Some(encoding::micros(admitted_at));
    stored.updated_at = encoding::micros(now);
    store(txn, databases, &stored)
}

/// `revokeAdmission`: a targeted update so unrelated columns are never clobbered.
pub(crate) fn revoke_admission(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    pubkey: &Pubkey,
    now: DateTime<Utc>,
) -> Result<u64, StorageError> {
    let Some(mut stored) = load(txn, databases, pubkey)? else {
        return Ok(0);
    };
    stored.is_admitted = false;
    stored.updated_at = encoding::micros(now);
    store(txn, databases, &stored)?;
    Ok(1)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::time::Duration;

    use nostream_core::{Event, EventId, Kind, Signature};
    use tokio::time::timeout;

    use super::*;
    use crate::lmdb::LmdbBackend;
    use crate::repositories::{EventRecord, UserRepository};

    fn patch(
        pubkey: Pubkey,
        is_admitted: FieldUpdate<bool>,
        is_vanished: FieldUpdate<bool>,
    ) -> UserPatch {
        UserPatch {
            pubkey,
            is_admitted,
            is_vanished,
            tos_accepted_at: FieldUpdate::Absent,
        }
    }

    /// A new row takes the capture's column defaults for the flags the patch does not carry.
    #[tokio::test]
    async fn a_new_row_writes_false_for_a_flag_the_patch_leaves_absent() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let pubkey = Pubkey::from_byte_array([1; 32]);

        backend
            .upsert(&patch(pubkey, FieldUpdate::Absent, FieldUpdate::Absent))
            .await
            .expect("the upsert");

        let user = backend
            .find_by_pubkey(&pubkey)
            .await
            .expect("the row")
            .expect("a row");
        assert!(!user.is_admitted);
        assert!(!user.is_vanished);
    }

    /// An upsert that only needs the row to exist must not clear an admission or a vanish flag
    /// that is already there, which is what the Postgres merge's omitted assignments do.
    #[tokio::test]
    async fn a_flag_the_patch_leaves_absent_keeps_the_stored_value() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let pubkey = Pubkey::from_byte_array([2; 32]);

        backend
            .upsert(&patch(
                pubkey,
                FieldUpdate::Set(true),
                FieldUpdate::Set(true),
            ))
            .await
            .expect("the upsert");
        backend
            .upsert(&patch(pubkey, FieldUpdate::Absent, FieldUpdate::Absent))
            .await
            .expect("the upsert");

        let user = backend
            .find_by_pubkey(&pubkey)
            .await
            .expect("the row")
            .expect("a row");
        assert!(user.is_admitted);
        assert!(user.is_vanished);
    }

    /// A store on a temporary directory, kept alive by the returned handle.
    async fn open_store() -> (tempfile::TempDir, LmdbBackend) {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        (directory, backend)
    }

    /// A signed event of `kind` by the key `secret`, at `created_at`.
    fn signed(secret: u8, kind: Kind, created_at: i64) -> EventRecord {
        let mut event = Event {
            id: EventId::from_byte_array([0; 32]),
            pubkey: Pubkey::from_byte_array([0; 32]),
            created_at,
            kind,
            tags: Vec::new(),
            content: format!("{secret}-{created_at}"),
            sig: Signature::from_byte_array([0; 64]),
        };
        nostream_core::crypto::sign_event(&[secret; 32], &mut event).expect("the event signs");
        EventRecord::from_event(&event)
    }

    /// The vanish read answers from a read transaction, so it never queues behind LMDB's one
    /// writer; a write still does, and completes once the writer is released.
    #[tokio::test]
    async fn a_held_writer_blocks_event_admission_but_not_the_vanish_read() {
        let (_directory, backend) = open_store().await;
        let pubkey = Pubkey::from_byte_array([3; 32]);
        backend
            .upsert(&patch(pubkey, FieldUpdate::Absent, FieldUpdate::Set(false)))
            .await
            .expect("the upsert");

        let writer = backend.env().write_txn().expect("a write transaction");
        let vanished = timeout(Duration::from_secs(10), backend.is_vanished(&pubkey))
            .await
            .expect("the vanish read answers while a writer is held")
            .expect("the read");
        assert!(!vanished, "the stored flag is returned");

        let record = signed(4, Kind(1), 1_700_000_000);
        let mut create = crate::repositories::EventRepository::create(&backend, &record);
        assert!(
            timeout(Duration::from_millis(750), &mut create)
                .await
                .is_err(),
            "event admission still queues behind the held writer"
        );

        drop(writer);
        let created = timeout(Duration::from_secs(10), create)
            .await
            .expect("the create finishes once the writer is released")
            .expect("the create ran");
        assert_eq!(created, 1, "the event is stored once");
    }

    /// An absent pubkey still hydrates in one write transaction, and the scan's answer is what
    /// the row keeps; the second call answers from the stored row without committing.
    #[tokio::test]
    async fn an_absent_pubkey_hydrates_once_from_the_scan() {
        let (_directory, backend) = open_store().await;
        let vanish = signed(5, Kind::REQUEST_TO_VANISH, 1_700_000_100);
        let note = signed(6, Kind(1), 1_700_000_200);
        assert_eq!(
            crate::repositories::EventRepository::create(&backend, &vanish)
                .await
                .expect("the create"),
            1
        );
        assert_eq!(
            crate::repositories::EventRepository::create(&backend, &note)
                .await
                .expect("the create"),
            1
        );
        let vanishing = vanish.event.pubkey;
        let noting = note.event.pubkey;

        let before = backend.env().info().last_txn_id;
        assert!(
            backend
                .is_vanished(&vanishing)
                .await
                .expect("the vanish read"),
            "a live kind-62 hydrates true"
        );
        assert_eq!(
            backend.env().info().last_txn_id,
            before + 1,
            "the hydration commits"
        );
        let user = backend
            .find_by_pubkey(&vanishing)
            .await
            .expect("the row")
            .expect("a row");
        assert!(user.is_vanished);
        assert!(!user.is_admitted, "a new row takes the column default");
        assert_eq!(user.balance, 0, "a new row takes the column default");
        assert_eq!(user.created_at, user.updated_at, "one instant writes both");

        assert!(
            backend
                .is_vanished(&vanishing)
                .await
                .expect("the vanish read"),
            "the stored flag answers the second call"
        );
        assert_eq!(
            backend.env().info().last_txn_id,
            before + 1,
            "the stored row is read, not rewritten"
        );

        let before_note = backend.env().info().last_txn_id;
        assert!(
            !backend.is_vanished(&noting).await.expect("the vanish read"),
            "a kind-1 row is not a vanish request"
        );
        assert_eq!(
            backend.env().info().last_txn_id,
            before_note + 1,
            "the hydration commits"
        );
        let user = backend
            .find_by_pubkey(&noting)
            .await
            .expect("the row")
            .expect("a row");
        assert!(!user.is_vanished);
        assert!(!user.is_admitted, "a new row takes the column default");
        assert_eq!(user.balance, 0, "a new row takes the column default");
        assert_eq!(user.created_at, user.updated_at, "one instant writes both");

        assert!(
            !backend.is_vanished(&noting).await.expect("the vanish read"),
            "the stored flag answers the second call"
        );
        assert_eq!(
            backend.env().info().last_txn_id,
            before_note + 1,
            "the stored row is read, not rewritten"
        );
    }

    /// The hydration re-loads before it scans or writes, so a flag committed after the
    /// implementation's read found no row is kept rather than written over.
    #[tokio::test]
    async fn a_committed_vanish_write_between_the_read_and_the_hydration_is_kept() {
        let (_directory, backend) = open_store().await;
        let pubkey = Pubkey::from_byte_array([7; 32]);

        let read = backend
            .read(move |txn, databases| find_by_pubkey(txn, databases, &pubkey))
            .await
            .expect("the read half");
        assert!(read.is_none(), "the read half finds no row");

        assert_eq!(
            backend
                .set_vanished(&pubkey, true)
                .await
                .expect("the commit"),
            1,
            "the concurrent write stores the flag"
        );
        let stored = backend
            .find_by_pubkey(&pubkey)
            .await
            .expect("the row")
            .expect("a row");
        let updated_at = stored.updated_at;
        let before = backend.env().info().last_txn_id;

        let now = updated_at + chrono::TimeDelta::milliseconds(1);
        let vanished = backend
            .write(move |txn, databases| is_vanished(txn, databases, &pubkey, now))
            .await
            .expect("the write half");
        assert!(vanished, "the committed flag is returned, not the scan's");

        let kept = backend
            .find_by_pubkey(&pubkey)
            .await
            .expect("the row")
            .expect("a row");
        assert!(kept.is_vanished);
        assert_eq!(kept.updated_at, updated_at, "the hydration wrote nothing");
        assert!(!kept.is_admitted, "the flag write kept the other columns");
        assert_eq!(kept.balance, 0, "the flag write kept the other columns");
        assert_eq!(
            backend.env().info().last_txn_id,
            before,
            "the write half committed nothing"
        );
    }

    #[tokio::test]
    async fn admitted_pubkeys_are_ascending_and_skip_vanished() {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        let admitted_low = Pubkey::from_byte_array([0x11; 32]);
        let vanished = Pubkey::from_byte_array([0x22; 32]);
        let admitted_high = Pubkey::from_byte_array([0x33; 32]);
        let denied = Pubkey::from_byte_array([0x44; 32]);

        for (pubkey, is_admitted, is_vanished) in [
            (admitted_high, true, false),
            (denied, false, false),
            (vanished, true, true),
            (admitted_low, true, false),
        ] {
            backend
                .upsert(&patch(
                    pubkey,
                    FieldUpdate::Set(is_admitted),
                    FieldUpdate::Set(is_vanished),
                ))
                .await
                .expect("the upsert");
        }

        let admitted = backend.find_admitted_pubkeys(10).await.expect("the query");
        assert_eq!(admitted, vec![admitted_low, admitted_high]);

        let limited = backend.find_admitted_pubkeys(1).await.expect("the query");
        assert_eq!(limited, vec![admitted_low]);
    }

    #[tokio::test]
    async fn writes_advance_the_users_revision_and_reads_hold_it() {
        let (_directory, backend) = open_store().await;
        let pubkey = Pubkey::from_byte_array([0x44; 32]);
        let missing = Pubkey::from_byte_array([0x55; 32]);
        let admitted_at = DateTime::from_timestamp(1_700_000_000, 0).expect("a timestamp");

        let start = backend.users_revision().await.expect("the revision");
        backend.find_admitted_pubkeys(10).await.expect("the scan");
        backend.find_by_pubkey(&pubkey).await.expect("the row");
        assert_eq!(
            backend.users_revision().await.expect("the revision"),
            start,
            "reads leave the revision alone"
        );

        backend
            .admit_user(&pubkey, admitted_at)
            .await
            .expect("the admission");
        let admitted = backend.users_revision().await.expect("the revision");
        assert_eq!(admitted, start + 1, "an admission advances the revision");

        backend
            .set_vanished(&pubkey, true)
            .await
            .expect("the vanish write");
        let vanished = backend.users_revision().await.expect("the revision");
        assert_eq!(vanished, admitted + 1, "a vanish write advances it");
        assert_eq!(
            backend
                .set_vanished(&pubkey, true)
                .await
                .expect("the repeated vanish"),
            1
        );
        assert_eq!(
            backend.users_revision().await.expect("the revision"),
            vanished,
            "a repeated vanish leaves the revision alone"
        );

        backend.revoke_admission(&pubkey).await.expect("the revoke");
        let revoked = backend.users_revision().await.expect("the revision");
        assert_eq!(revoked, vanished + 1, "a revoke advances it");

        assert_eq!(
            backend
                .revoke_admission(&missing)
                .await
                .expect("the absent revoke"),
            0
        );
        assert_eq!(
            backend.users_revision().await.expect("the revision"),
            revoked,
            "an absent revoke writes no row and advances nothing"
        );

        backend
            .upsert(&patch(pubkey, FieldUpdate::Set(true), FieldUpdate::Absent))
            .await
            .expect("the upsert");
        assert_eq!(
            backend.users_revision().await.expect("the revision"),
            revoked + 1,
            "an upsert advances it"
        );
    }
}
