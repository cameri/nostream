//! AC15 — the settings write path: the path guards, the reload class, the backup, the backup
//! list, the restore refusal, the defaults filter and the settings audit line.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Fixture, TestServer};
use serde_json::json;

fn settings_named(name: &str) -> serde_yaml::Value {
    nostream_config::path::set_by_path(
        &common::base_settings(),
        "info.name",
        serde_yaml::Value::String(name.to_owned()),
    )
    .expect("the base settings carry info.name")
}

fn audit_lines(server: &TestServer) -> Vec<String> {
    let path = server.config_dir.join("settings-audit.jsonl");
    match std::fs::read_to_string(path) {
        Ok(raw) => raw
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn backup_names(server: &TestServer) -> Vec<String> {
    let dir = server.config_dir.join("backups");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_write_protected_path_is_refused() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "admin.passwordHash", "value": "scrypt:a:b" }),
        )
        .await;
    assert_eq!(response.status, 400, "{}", response.text());
    assert_eq!(response.json()["error"], "Validation failed");
    let issues = response.json()["issues"].as_array().unwrap().clone();
    assert_eq!(issues[0]["path"], "admin.passwordHash");
    assert_eq!(issues[0]["message"], "Path is write-protected");
}

#[tokio::test]
async fn a_workers_change_is_restart_required() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "workers.count", "value": 2 }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["ok"], true);
    assert_eq!(body["path"], "workers.count");
    assert_eq!(body["value"], 2);
    assert_eq!(body["reload"], "restart-required");
}

#[tokio::test]
async fn a_wot_change_is_restart_required() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["reload"], "restart-required");
}

#[tokio::test]
async fn a_list_patch_echoes_one_entry_per_change() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({
                "changes": [
                    { "path": "wot.enabled", "value": false },
                    { "path": "network.maxPayloadSize", "value": 250000 }
                ]
            }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["ok"], true);
    let changes = body["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["reload"], "restart-required");
    assert_eq!(changes[1]["reload"], "restart-required");
}

#[tokio::test]
async fn an_empty_changes_array_is_refused() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "changes": [] }),
        )
        .await;
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Invalid request");
}

#[tokio::test]
async fn a_missing_value_is_refused_and_a_null_one_is_a_validation_failure() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let missing = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled" }),
        )
        .await;
    assert_eq!(missing.status, 400);
    assert_eq!(missing.json()["error"], "Invalid request");

    // `null` is a value the validator sees, not an absent one: the capture's schema is
    // `z.custom(v => v !== undefined)`, so the request answers `400 Validation failed` with
    // `Expected string, got null` (review-code.md Finding 2).
    let null = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.seedPubkey", "value": null }),
        )
        .await;
    assert_eq!(null.status, 400, "{}", null.text());
    assert_eq!(null.json()["error"], "Validation failed");
    assert_eq!(null.json()["issues"][0]["path"], "wot.seedPubkey");
    assert_eq!(
        null.json()["issues"][0]["message"],
        "Expected string, got null"
    );
}

#[tokio::test]
async fn the_settings_payload_drops_keys_absent_from_the_defaults() {
    let server = TestServer::start().await;
    // A key the defaults document does not carry, written straight into the file.
    let path = server.config_dir.join("settings.yaml");
    let mut document: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    document =
        nostream_config::path::set_by_path(&document, "customKey", serde_yaml::Value::Bool(true))
            .unwrap();
    std::fs::write(&path, serde_yaml::to_string(&document).unwrap()).unwrap();

    let cookie = server.login().await;
    let response = server.get_with("/admin/settings", &cookie).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let settings = &response.json()["settings"];
    assert!(
        settings.get("customKey").is_none(),
        "an unknown key is dropped"
    );

    let defaults = common::defaults_document();
    assert!(defaults.get("admin").is_some());
    assert!(
        settings["admin"].get("passwordHash").is_some(),
        "a passwordHash key the defaults lack survives: {settings}"
    );
    assert_eq!(
        settings["admin"]["passwordHash"], "***",
        "and it is redacted"
    );
}

#[tokio::test]
async fn a_save_writes_a_backup() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());

    let names = backup_names(&server);
    assert_eq!(names.len(), 1, "one backup after one save: {names:?}");
    assert!(
        nostream_config::store::is_backup_filename(&names[0]),
        "the backup's name is the capture's pattern: {}",
        names[0]
    );
}

#[tokio::test]
async fn the_backup_list_shows_the_new_file() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    let saved = backup_names(&server);
    assert_eq!(saved.len(), 1);

    let response = server.get_with("/admin/settings/backups", &cookie).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let backups = response.json()["backups"].as_array().unwrap().clone();
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0]["filename"], saved[0].as_str());
    assert!(backups[0]["createdAt"].is_string());
    assert!(backups[0]["sizeBytes"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn a_non_matching_backup_name_is_refused() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    for filename in [
        "settings.yaml",
        "../settings.yaml",
        "settings.2026-11-19.yaml",
    ] {
        let response = server
            .send_json(
                "POST",
                "/admin/settings/restore",
                &cookie,
                json!({ "filename": filename }),
            )
            .await;
        assert_eq!(response.status, 400, "{filename}: {}", response.text());
        assert_eq!(response.json()["error"], "Invalid backup filename");
    }
}

/// A restore refusal renders the backup's findings escaped: a key carrying a newline stays
/// inside the decoded message's one physical line (#1473, ADR 0022 D4).
#[tokio::test]
async fn a_restore_refusal_escapes_a_newline_bearing_key() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let filename = "settings.2026-12-12T00-00-00-000Z.yaml";
    let backups = server.config_dir.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(
        backups.join(filename),
        "eventStore:\n  \"back\\nend\": lmdb\n",
    )
    .unwrap();

    let response = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": filename }),
        )
        .await;
    assert_eq!(response.status, 400, "{}", response.text());
    let error = response.json()["error"]
        .as_str()
        .expect("the refusal is a string")
        .to_owned();
    assert_eq!(error.lines().count(), 1, "one physical line: {error:?}");
    assert!(
        error.contains("Backup failed validation: eventStore.back\\nend"),
        "the key is escaped: {error:?}"
    );
    assert!(
        !error.chars().any(char::is_control),
        "no raw control character: {error:?}"
    );
    assert!(
        !error.contains("eventStore.back\\\\nend"),
        "the escape is not doubled: {error:?}"
    );
}

#[tokio::test]
async fn a_save_appends_one_audit_line() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    assert!(audit_lines(&server).is_empty(), "no line before the save");

    server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;

    let lines = audit_lines(&server);
    assert_eq!(lines.len(), 1, "one line per save: {lines:?}");
    let entry: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert!(entry["timestamp"].is_string(), "timestamp first: {entry}");
    assert_eq!(entry["action"], "settings.updated");
    assert_eq!(entry["changes"][0]["path"], "wot.enabled");
    assert_eq!(entry["changes"][0]["reload"], "restart-required");
}

#[tokio::test]
async fn a_save_records_one_admin_audit_entry() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    let response = server.get_with("/admin/audit-log?limit=100", &cookie).await;
    let entries = response.json()["entries"].as_array().unwrap().clone();
    assert!(
        entries
            .iter()
            .any(|entry| entry["action"] == "settings.updated"),
        "the settings change is in the audit log: {entries:?}"
    );
    assert!(entries.iter().all(|entry| entry["at"].is_string()));
    assert!(entries.iter().all(|entry| entry["id"].is_string()));
}

#[tokio::test]
async fn a_restore_of_a_valid_backup_rewrites_the_settings() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    // A save first, so a genuine backup exists with a known document.
    server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    let backup = backup_names(&server).pop().unwrap();

    // Then a second change, which the restore must undo.
    let changed = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "info.name", "value": "Changed" }),
        )
        .await;
    assert_eq!(changed.status, 200, "{}", changed.text());

    let restored = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": backup }),
        )
        .await;
    assert_eq!(restored.status, 200, "{}", restored.text());
    assert_eq!(restored.json()["ok"], true);
    assert_eq!(restored.json()["filename"], backup.as_str());

    let settings = server.get_with("/admin/settings", &cookie).await;
    assert_ne!(settings.json()["settings"]["info"]["name"], "Changed");
}

/// The `settings.changed` rows the outbox holds: claiming drains it, so a case may call this
/// once and read what a refused write left behind.
async fn outbox_rows(server: &TestServer) -> Vec<nostream_storage::repositories::OutboxMessage> {
    server
        .state
        .stores()
        .notification_outbox
        .claim_batch(50)
        .await
        .expect("the outbox")
}

/// The typed-only fault every test in this file seeds: the walk approves it
/// (`crates/nostream-config/tests/load.rs` measures the same document) and the typed schema
/// refuses it at `limits.event.pow.periodMs`.
#[tokio::test]
async fn a_settings_patch_is_refused_when_the_value_does_not_fit_the_typed_schema() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let path = server.config_dir.join("settings.yaml");
    let before = std::fs::read(&path).expect("the settings file");

    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "limits.event.pow.periodMs", "value": 1000.5 }),
        )
        .await;

    assert_eq!(response.status, 400, "{}", response.text());
    // Compared as values, never as bytes: this workspace builds `serde_json` without
    // `preserve_order`, so the refusal's bytes carry `message` before `path`.
    assert_eq!(
        response.json(),
        json!({
            "error": "Validation failed",
            "issues": [{ "path": "limits.event.pow.periodMs", "message": "must be a whole number" }],
        })
    );
    assert_eq!(
        std::fs::read(&path).expect("the settings file"),
        before,
        "the refused patch wrote nothing"
    );
    assert!(
        outbox_rows(&server).await.is_empty(),
        "a refused write queues no settings.changed row"
    );
}

#[tokio::test]
async fn out_of_range_clock_save_preserves_restore_backup() {
    let server = TestServer::start_with(Fixture {
        now_ms: u64::MAX,
        ..Fixture::default()
    })
    .await;
    let cookie = server.login().await;

    let source = "settings.2026-12-01T00-00-00-000Z.yaml";
    let backups = server.config_dir.join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory");
    std::fs::write(
        backups.join(source),
        serde_yaml::to_string(&settings_named("Original")).expect("the source yaml"),
    )
    .expect("the source backup");

    let restore = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": source }),
        )
        .await;
    assert_eq!(restore.status, 200, "{}", restore.text());

    let patch = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "info.name", "value": "Next" }),
        )
        .await;
    assert_eq!(patch.status, 200, "{}", patch.text());

    let read_name = |filename: &str| -> String {
        let raw = std::fs::read_to_string(backups.join(filename)).expect("a backup file");
        let doc: serde_yaml::Value = serde_yaml::from_str(&raw).expect("the backup yaml");
        doc["info"]["name"].as_str().expect("a name").to_owned()
    };
    assert_eq!(
        read_name("settings.1970-01-01T00-00-00-000Z.yaml"),
        "Example",
        "the restore recovery copy keeps the settings the restore displaced"
    );
    assert_eq!(
        read_name("settings.1970-01-01T00-00-00-001Z.yaml"),
        "Original",
        "the patch's backup holds the restored settings it displaced"
    );
    assert_eq!(
        read_name(source),
        "Original",
        "the source backup is unchanged"
    );

    let settings_raw =
        std::fs::read_to_string(server.config_dir.join("settings.yaml")).expect("the settings");
    let settings: serde_yaml::Value =
        serde_yaml::from_str(&settings_raw).expect("the settings yaml");
    assert_eq!(settings["info"]["name"].as_str(), Some("Next"));
}

#[tokio::test]
async fn out_of_range_clock_save_skips_an_occupied_epoch_slot() {
    let server = TestServer::start_with(Fixture {
        now_ms: u64::MAX,
        ..Fixture::default()
    })
    .await;
    let cookie = server.login().await;

    let backups = server.config_dir.join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory");
    let occupied = backups.join("settings.1970-01-01T00-00-00-000Z.yaml");
    std::fs::write(&occupied, "sentinel: true\n").expect("the occupied epoch backup");

    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "info.name", "value": "Next" }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());

    assert_eq!(
        std::fs::read_to_string(&occupied).expect("the occupied backup"),
        "sentinel: true\n",
        "the occupied epoch slot keeps its sentinel bytes"
    );
    let next = backups.join("settings.1970-01-01T00-00-00-001Z.yaml");
    let displaced: serde_yaml::Value =
        serde_yaml::from_str(&std::fs::read_to_string(&next).expect("the new backup"))
            .expect("the backup yaml");
    assert_eq!(
        displaced["info"]["name"].as_str(),
        Some("Example"),
        "the new backup holds the settings the patch displaced"
    );
    let settings_raw =
        std::fs::read_to_string(server.config_dir.join("settings.yaml")).expect("the settings");
    let settings: serde_yaml::Value =
        serde_yaml::from_str(&settings_raw).expect("the settings yaml");
    assert_eq!(settings["info"]["name"].as_str(), Some("Next"));
}

#[tokio::test]
async fn out_of_range_clock_restore_refuses_after_the_slot_cap() {
    let server = TestServer::start_with(Fixture {
        now_ms: u64::MAX,
        ..Fixture::default()
    })
    .await;
    let cookie = server.login().await;

    let source = "settings.2026-12-01T00-00-00-000Z.yaml";
    let backups = server.config_dir.join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory");
    let source_bytes = serde_yaml::to_string(&settings_named("Original")).expect("the source yaml");
    std::fs::write(backups.join(source), &source_bytes).expect("the source backup");

    let at = chrono::DateTime::UNIX_EPOCH;
    for index in 0..1000 {
        let name =
            nostream_config::store::backup_filename(at + chrono::Duration::milliseconds(index));
        std::fs::write(backups.join(name), "occupied: true\n").expect("an occupied slot");
    }
    let before_names = backup_names(&server);
    let settings_before =
        std::fs::read(server.config_dir.join("settings.yaml")).expect("the settings file");

    let response = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": source }),
        )
        .await;

    assert_eq!(response.status, 400, "{}", response.text());
    let error = response.json()["error"]
        .as_str()
        .expect("the refusal is a string")
        .to_owned();
    assert_eq!(error.lines().count(), 1, "one physical line: {error:?}");
    assert!(
        error.contains("no free backup slot after 1000 tries"),
        "the refusal names the cap: {error:?}"
    );
    assert_eq!(
        std::fs::read(server.config_dir.join("settings.yaml")).expect("the settings file"),
        settings_before,
        "the refused restore leaves settings unchanged"
    );
    assert_eq!(
        std::fs::read_to_string(backups.join(source)).expect("the source backup"),
        source_bytes,
        "the refused restore leaves the source backup unchanged"
    );
    assert_eq!(
        backup_names(&server),
        before_names,
        "the refused restore creates no backup"
    );
}

#[tokio::test]
async fn out_of_range_clock_restores_keep_distinct_backups() {
    let server = TestServer::start_with(Fixture {
        now_ms: u64::MAX,
        ..Fixture::default()
    })
    .await;
    let cookie = server.login().await;

    let source = "settings.2026-12-01T00-00-00-000Z.yaml";
    let backups = server.config_dir.join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory");
    std::fs::write(
        backups.join(source),
        serde_yaml::to_string(&settings_named("Original")).expect("the source yaml"),
    )
    .expect("the source backup");

    let first = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": source }),
        )
        .await;
    assert_eq!(first.status, 200, "{}", first.text());
    assert_eq!(first.json(), json!({ "ok": true, "filename": source }));

    std::fs::write(
        server.config_dir.join("settings.yaml"),
        serde_yaml::to_string(&settings_named("BeforeSecond")).expect("the displaced yaml"),
    )
    .expect("the displaced settings");

    let second = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": source }),
        )
        .await;
    assert_eq!(second.status, 200, "{}", second.text());
    assert_eq!(second.json(), json!({ "ok": true, "filename": source }));

    let expected_names = vec![
        "settings.1970-01-01T00-00-00-000Z.yaml".to_owned(),
        "settings.1970-01-01T00-00-00-001Z.yaml".to_owned(),
        source.to_owned(),
    ];
    assert_eq!(backup_names(&server), expected_names);
    for name in &expected_names {
        assert!(
            nostream_config::store::is_backup_filename(name),
            "a valid backup filename: {name}"
        );
    }

    let backup_named = |name: &str| -> serde_yaml::Value {
        let raw = std::fs::read_to_string(backups.join(name)).expect("the backup file");
        serde_yaml::from_str(&raw).expect("the backup yaml")
    };
    assert_eq!(
        backup_named("settings.1970-01-01T00-00-00-000Z.yaml")["info"]["name"].as_str(),
        Some("Example"),
        "the first restore keeps the settings it displaced"
    );
    assert_eq!(
        backup_named("settings.1970-01-01T00-00-00-001Z.yaml")["info"]["name"].as_str(),
        Some("BeforeSecond"),
        "the second restore keeps the settings it displaced"
    );
    assert_eq!(
        backup_named(source)["info"]["name"].as_str(),
        Some("Original"),
        "the source backup is untouched"
    );

    let settings_raw =
        std::fs::read_to_string(server.config_dir.join("settings.yaml")).expect("the settings");
    let settings: serde_yaml::Value =
        serde_yaml::from_str(&settings_raw).expect("the settings yaml");
    assert_eq!(
        settings["info"]["name"].as_str(),
        Some("Original"),
        "the restored document is the source backup"
    );

    let listed = server.get_with("/admin/settings/backups", &cookie).await;
    assert_eq!(listed.status, 200, "{}", listed.text());
    let mut listed_names: Vec<String> = listed.json()["backups"]
        .as_array()
        .expect("the backups list")
        .iter()
        .map(|backup| {
            backup["filename"]
                .as_str()
                .expect("a backup filename")
                .to_owned()
        })
        .collect();
    listed_names.sort();
    assert_eq!(listed_names, expected_names);
}

#[tokio::test]
async fn a_restore_is_refused_when_the_backup_does_not_fit_the_typed_schema() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let backups = server.config_dir.join("backups");
    std::fs::create_dir_all(&backups).expect("the backups directory");
    let name = "settings.2026-12-01T00-00-00-000Z.yaml";
    std::fs::write(
        backups.join(name),
        "limits:\n  event:\n    pow:\n      periodMs: 1000.5\n",
    )
    .expect("the backup file");

    let path = server.config_dir.join("settings.yaml");
    let before = std::fs::read(&path).expect("the settings file");
    let listed = backup_names(&server);

    let response = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": name }),
        )
        .await;

    assert_eq!(response.status, 400, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({ "error": "Backup failed validation: limits.event.pow.periodMs" })
    );
    assert_eq!(
        std::fs::read(&path).expect("the settings file"),
        before,
        "the refused restore wrote nothing"
    );
    assert_eq!(
        backup_names(&server),
        listed,
        "the refused restore copied no backup"
    );
}

#[tokio::test]
async fn the_console_reports_restart_required_on_settings_writes() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let settings_write = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "limits.event.pubkey.blacklist", "value": ["02".repeat(32)] }),
        )
        .await;
    assert_eq!(settings_write.status, 200, "{}", settings_write.text());
    assert_eq!(settings_write.json()["reload"], "restart-required");

    let dashboard_js = server.get("/admin/assets/dashboard.js").await.text();
    assert!(
        dashboard_js.contains("const getReloadBehavior = (_path) => 'restart required'"),
        "dashboard.js getReloadBehavior must report restart required"
    );
    assert!(
        !dashboard_js.contains("Changes will hot reload"),
        "dashboard.js must not promise hot reload on save"
    );

    let moderation_js = server.get("/admin/assets/admin-moderation.js").await.text();
    let script = r#"
const byId = {};
const el = (id) => (byId[id] ||= {
  value: '', textContent: '', innerHTML: '', listeners: {},
  classList: { set: new Set(), add(c){this.set.add(c)}, remove(c){this.set.delete(c)}, contains(c){return this.set.has(c)} },
  addEventListener(ev, fn) { (this.listeners[ev] ||= []).push(fn); },
});
for (const id of [
  'moderation-sync', 'moderation-error', 'moderation-success', 'moderation-ban-pubkey',
  'moderation-ip', 'moderation-ban-button', 'moderation-unban-button',
  'moderation-whitelist-ip-button', 'moderation-unwhitelist-ip-button',
  'moderation-refresh-button', 'moderation-top-pubkeys-body', 'moderation-top-ips-body',
  'moderation-rate-pubkeys-body', 'moderation-pubkey-blacklist', 'moderation-pubkey-whitelist',
  'moderation-kind-blacklist', 'moderation-kind-whitelist', 'moderation-bypass-pubkeys',
  'moderation-bypass-ips',
]) el(id);
global.document = { getElementById: (id) => el(id) };
global.window = { __ADMIN_DASHBOARD__: { pathPrefix: '' } };
global.CustomEvent = class { constructor(type) { this.type = type; } };
global.fetch = async (url) => String(url).includes('/moderation/actions')
  ? { status: 200, ok: true, json: async () => ({ limits: {} }) }
  : String(url).includes('/moderation/limits')
    ? { status: 200, ok: true, json: async () => ({ limits: {} }) }
    : { status: 200, ok: true, json: async () => ({ aggregatesAvailable: false }) };
eval(process.argv[1]);
(async () => {
  byId['moderation-ban-pubkey'].value = '02'.repeat(32);
  byId['moderation-ban-button'].listeners.click[0]();
  await new Promise((r) => setTimeout(r, 30));
  const ok = byId['moderation-success'];
  if (ok.classList.contains('d-none')) throw new Error('success banner was hidden after load()');
  if (ok.textContent !== 'Limits saved. Restart the relay to apply changes.') {
    throw new Error(`unexpected banner: ${ok.textContent}`);
  }
})().catch((err) => { console.error(err); process.exit(1); });
"#;
    let output = std::process::Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&moderation_js)
        .output()
        .expect("run node moderation restart-banner check");
    assert!(
        output.status.success(),
        "node moderation check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
