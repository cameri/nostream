//! The settings write path as one step: a single audit entry per action, one save at a time,
//! and the `settings.changed` row both moderation routes queue.
//!
//! | case | what it proves |
//! |---|---|
//! | `a_moderation_action_appends_one_audit_entry_with_its_detail` | the action is audited once, and that entry carries the detail |
//! | `every_concurrent_settings_save_lands` | six overlapping `PATCH /settings` requests each keep their change |
//! | `a_moderation_action_enqueues_the_settings_changed_row` | the action queues `settings.changed`, not an event the operator cannot toggle |
//! | `a_limits_patch_enqueues_the_settings_changed_row` | the limits route goes through the same save flow and queues one too |
//! | `a_moderation_ban_with_a_valid_npub_bans_the_pubkey` | `POST /admin/moderation/actions` decodes a valid `npub1…` and stores its hex pubkey |
//! | `the_ban_form_label_and_refusal_name_the_accepted_forms` | the console form label, client prompt and `400` refusal each name both hex and npub |
//! | `a_container_write_redacts_its_secrets_in_the_echo_and_the_row` | a write above a target's secrets, padded path included, echoes and queues `***` but saves the values (#1193) |
//! | `a_limits_patch_answers_the_limits_it_saved` | `PATCH /admin/moderation/limits` answers `ok` and the saved limits |
//! | `a_refused_write_enqueues_no_settings_changed_row` | a notifications patch, a moderation action and a limits patch that are refused queue nothing |
//! | `a_settings_restore_enqueues_no_settings_changed_row` | a restore queues no row, as the capture's controller queues none |

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use tokio::io::AsyncWriteExt as _;

use common::TestServer;
use nostream_storage::repositories::OutboxMessage;
use serde_json::json;
use tokio::net::TcpStream;

/// The audit entries the file holds, oldest first.
fn audit_entries(server: &TestServer) -> Vec<serde_json::Value> {
    let path = server.config_dir.join("admin-audit.jsonl");
    std::fs::read_to_string(path)
        .map(|raw| {
            raw.lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).expect("an audit line"))
                .collect()
        })
        .unwrap_or_default()
}

/// The rows the outbox holds, oldest first.
async fn outbox_rows(server: &TestServer) -> Vec<OutboxMessage> {
    server
        .state
        .stores()
        .notification_outbox
        .claim_batch(50)
        .await
        .expect("the outbox")
}

fn user_settings(server: &TestServer) -> serde_yaml::Value {
    serde_yaml::from_str(
        &std::fs::read_to_string(server.config_dir.join("settings.yaml"))
            .expect("the settings file"),
    )
    .expect("the settings document")
}

#[tokio::test]
async fn a_moderation_action_appends_one_audit_entry_with_its_detail() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let pubkey = "02".repeat(32);

    let response = server
        .send_json(
            "POST",
            "/admin/moderation/actions",
            &cookie,
            json!({ "action": "ban-pubkey", "pubkey": pubkey }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());

    let entries: Vec<serde_json::Value> = audit_entries(&server)
        .into_iter()
        .filter(|entry| entry["action"] == "moderation.action")
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "one moderation action is one audit entry, not one without its detail and one with it: {entries:?}"
    );
    assert_eq!(
        entries[0]["detail"]["pubkey"], pubkey,
        "the one entry carries the detail"
    );
    assert_eq!(entries[0]["detail"]["action"], "ban-pubkey");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_concurrent_settings_save_lands() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let changes = [
        ("info.name", json!("concurrent-name")),
        ("info.description", json!("concurrent-description")),
        ("info.banner", json!("https://relay.example/banner.png")),
        ("info.icon", json!("https://relay.example/icon.png")),
        ("info.contact", json!("mailto:operator@relay.example")),
        ("wot.minimumFollowers", json!(2)),
    ];

    // Every request is written before any response is read, so all six handlers are in their
    // read-change-validate-write sequence at once.
    let mut streams = Vec::new();
    for (path, value) in &changes {
        let mut stream = TcpStream::connect(server.addr).await.expect("connect");
        let body = json!({ "path": path, "value": value }).to_string();
        let request = format!(
            "PATCH /admin/settings HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\ncookie: {cookie}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            server.addr.port(),
            body.len()
        );
        stream.write_all(request.as_bytes()).await.expect("write");
        stream.flush().await.expect("flush");
        streams.push(stream);
    }

    let mut statuses = Vec::new();
    for mut stream in streams {
        let response = common::read_response(&mut stream).await;
        statuses.push(response.status);
    }

    let document = user_settings(&server);
    let mut missing = Vec::new();
    for (path, value) in &changes {
        let written = nostream_config::path::get_by_path(&document, path)
            .expect("a settings path")
            .cloned();
        let expected: serde_yaml::Value =
            serde_yaml::from_str(&value.to_string()).expect("the expected value");
        if written != Some(expected) {
            missing.push(*path);
        }
    }
    assert_eq!(
        missing,
        Vec::<&str>::new(),
        "a concurrent save overwrote another's change: {document:?}"
    );
    assert_eq!(statuses, vec![200; changes.len()], "every save answers 200");
}

#[tokio::test]
async fn a_moderation_action_enqueues_the_settings_changed_row() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let response = server
        .send_json(
            "POST",
            "/admin/moderation/actions",
            &cookie,
            json!({ "action": "ban-pubkey", "pubkey": "02".repeat(32) }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());

    let rows = outbox_rows(&server).await;
    let events: Vec<&str> = rows.iter().map(|row| row.event_type.as_str()).collect();
    assert_eq!(
        events,
        vec!["settings.changed"],
        "a moderation action queues the operator's settings-change message and nothing else"
    );
    let payload = &rows[0].payload;
    let paths: Vec<&str> = payload["changes"]
        .as_array()
        .expect("a changes list")
        .iter()
        .map(|change| change["path"].as_str().expect("a path"))
        .collect();
    assert_eq!(
        paths,
        vec![
            "limits.event.pubkey",
            "limits.event.kind",
            "limits.event.whitelists"
        ],
        "the message names the settings the action changed"
    );
    assert!(
        payload["changes"]
            .as_array()
            .expect("a changes list")
            .iter()
            .all(|change| change["reload"] == "restart-required"),
        "moderation changes report restart-required: {payload}"
    );
    assert_eq!(
        payload["remoteAddress"], "127.0.0.1",
        "the message carries the client's address"
    );
}

#[tokio::test]
async fn a_limits_patch_enqueues_the_settings_changed_row() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let response = server
        .send_json(
            "PATCH",
            "/admin/moderation/limits",
            &cookie,
            json!({ "pubkey": { "blacklist": ["02".repeat(32)] } }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());

    let rows = outbox_rows(&server).await;
    assert_eq!(
        rows.len(),
        1,
        "the limits patch queues the settings-change message"
    );
    assert_eq!(rows[0].event_type, "settings.changed");
    assert_eq!(
        rows[0].payload["changes"][0]["path"], "limits.event.pubkey",
        "the message names a settings path the patch changed"
    );
    assert_eq!(
        rows[0].payload["changes"][0]["reload"], "restart-required",
        "the queued change agrees with restart-required"
    );
}

#[tokio::test]
async fn a_moderation_ban_with_a_valid_npub_bans_the_pubkey() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let npub = "npub1yt5qf5nw694k3k6jt8ncgj0fdk4463jv3arshk37kxnsgeljc7fsmhwffw";
    let expected_hex = "22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793";

    let response = server
        .send_json(
            "POST",
            "/admin/moderation/actions",
            &cookie,
            json!({ "action": "ban-pubkey", "pubkey": npub }),
        )
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json()["limits"]["pubkey"]["blacklist"],
        json!([expected_hex]),
        "the response carries the decoded lowercase hex pubkey"
    );
    assert_eq!(
        user_settings(&server)["limits"]["event"]["pubkey"]["blacklist"][0],
        serde_yaml::Value::String(expected_hex.to_owned()),
        "the persisted blacklist holds the decoded hex pubkey"
    );
}

#[tokio::test]
async fn the_ban_form_label_and_refusal_name_the_accepted_forms() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let html = server.get("/admin/").await.text();
    assert!(
        html.contains(
            r#"<label class="form-label field-label small" for="moderation-ban-pubkey">Pubkey or npub</label>"#
        ),
        "the ban field label names both accepted forms"
    );
    assert!(
        html.contains(r#"id="moderation-ban-pubkey" class="form-control console-input form-control-sm" placeholder="hex or npub""#),
        "the ban field placeholder names both accepted forms"
    );

    let js = server.get("/admin/assets/admin-moderation.js").await.text();
    assert!(
        js.contains("Enter a pubkey or npub to ban."),
        "the client ban prompt names both accepted forms"
    );

    let refused = server
        .send_json(
            "POST",
            "/admin/moderation/actions",
            &cookie,
            json!({ "action": "ban-pubkey", "pubkey": "npub1invalid" }),
        )
        .await;
    assert_eq!(refused.status, 400);
    assert_eq!(
        refused.json()["error"],
        "pubkey is required and must be a 64-character hex pubkey or npub"
    );
}

const TARGET_SECRETS: [&str; 4] = [
    "tg-bot-token-value",
    "slack-hook-value",
    "https://ops.example/hook",
    "hmac-key-value",
];

fn notifications_with_secrets() -> serde_json::Value {
    json!({
        "enabled": true,
        "targets": [
            { "id": "tg-ops", "type": "telegram", "enabled": true,
              "botToken": "tg-bot-token-value", "chatId": "-100200" },
            { "id": "slack-ops", "type": "slack", "enabled": true,
              "url": "https://hooks.slack.com/services/T00/B00/slack-hook-value" },
            { "id": "http-ops", "type": "http", "enabled": true,
              "url": "https://ops.example/hook", "secret": "hmac-key-value" }
        ]
    })
}

fn notifications_redacted() -> serde_json::Value {
    json!({
        "enabled": true,
        "targets": [
            { "id": "tg-ops", "type": "telegram", "enabled": true,
              "botToken": "***", "chatId": "-100200" },
            { "id": "slack-ops", "type": "slack", "enabled": true, "url": "***" },
            { "id": "http-ops", "type": "http", "enabled": true, "url": "***", "secret": "***" }
        ]
    })
}

#[tokio::test]
async fn a_container_write_redacts_its_secrets_in_the_echo_and_the_row() {
    for path in ["admin.notifications", " admin.notifications "] {
        let server = TestServer::start().await;
        let cookie = server.login().await;

        let response = server
            .send_json(
                "PATCH",
                "/admin/settings",
                &cookie,
                json!({ "path": path, "value": notifications_with_secrets() }),
            )
            .await;
        assert_eq!(response.status, 200, "{path:?}: {}", response.text());
        let echo = response.text();
        let rows = outbox_rows(&server).await;
        assert_eq!(rows.len(), 1, "{path:?}: one settings-change message");
        let row = rows[0].payload.to_string();
        for secret in TARGET_SECRETS {
            assert!(
                !echo.contains(secret),
                "{path:?}: the echo carries {secret}: {echo}"
            );
            assert!(
                !row.contains(secret),
                "{path:?}: the row carries {secret}: {row}"
            );
        }

        assert_eq!(
            response.json()["value"],
            notifications_redacted(),
            "{path:?}"
        );
        assert_eq!(
            rows[0].payload["changes"][0]["value"],
            notifications_redacted(),
            "{path:?}"
        );

        let saved = user_settings(&server);
        assert_eq!(
            saved["admin"]["notifications"]["targets"][0]["botToken"],
            serde_yaml::Value::String("tg-bot-token-value".to_owned()),
            "{path:?}: only the echo is redacted, not what is saved"
        );
    }
}

/// A change to a path above `admin.passwordHash` writes that value too, so the guard compares
/// the stored document with what would be saved, not only the paths the request names
/// (`patch-settings-controller.ts:92-100`).
#[tokio::test]
async fn a_write_above_the_password_hash_is_refused() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let before = user_settings(&server)["admin"]["passwordHash"].clone();
    assert!(!before.is_null(), "the fixture stores a hash");

    let response = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "admin", "value": { "passwordHash": "scrypt$attacker" } }),
        )
        .await;
    assert_eq!(response.status, 400, "{}", response.text());
    assert!(
        response.text().contains("Path is write-protected"),
        "{}",
        response.text()
    );
    assert_eq!(
        user_settings(&server)["admin"]["passwordHash"],
        before,
        "the stored hash is unchanged"
    );
    assert!(
        outbox_rows(&server).await.is_empty(),
        "a refused write announces nothing"
    );
}

#[tokio::test]
async fn a_limits_patch_answers_the_limits_it_saved() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    let listed = "02".repeat(32);

    let response = server
        .send_json(
            "PATCH",
            "/admin/moderation/limits",
            &cookie,
            json!({ "pubkey": { "blacklist": [listed] } }),
        )
        .await;

    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.json()["ok"], true);
    assert_eq!(
        response.json()["limits"]["pubkey"]["blacklist"],
        json!([listed]),
        "the answer carries the limits the patch saved"
    );
}

/// A route hands the write its `settings.changed` payload only for a change it saved.
#[tokio::test]
async fn a_refused_write_enqueues_no_settings_changed_row() {
    let server = TestServer::start().await;
    let cookie = server.login().await;

    let refused = [
        // Two targets with one id: the body schema allows it, the document validator refuses it.
        (
            "PATCH",
            "/admin/notifications",
            json!({ "targets": [
                { "id": "dup", "type": "http", "enabled": true, "url": "http://127.0.0.1:1/a" },
                { "id": "dup", "type": "http", "enabled": true, "url": "http://127.0.0.1:1/b" }
            ] }),
        ),
        // A ban needs a pubkey.
        (
            "POST",
            "/admin/moderation/actions",
            json!({ "action": "ban-pubkey" }),
        ),
        // A list entry that is neither a hex pubkey nor an npub.
        (
            "PATCH",
            "/admin/moderation/limits",
            json!({ "pubkey": { "blacklist": ["not-a-pubkey"] } }),
        ),
    ];
    for (method, path, body) in refused {
        let response = server.send_json(method, path, &cookie, body).await;
        assert_eq!(response.status, 400, "{method} {path}: {}", response.text());
    }

    assert!(
        outbox_rows(&server).await.is_empty(),
        "a refused write announces nothing"
    );
}

#[tokio::test]
async fn a_settings_restore_enqueues_no_settings_changed_row() {
    let server = TestServer::start().await;
    let cookie = server.login().await;
    // A save first, so a backup exists to restore. It queues the one row a save owes.
    let saved = server
        .send_json(
            "PATCH",
            "/admin/settings",
            &cookie,
            json!({ "path": "wot.enabled", "value": false }),
        )
        .await;
    assert_eq!(saved.status, 200, "{}", saved.text());
    let backup = std::fs::read_dir(server.config_dir.join("backups"))
        .expect("the backups directory")
        .map(|entry| {
            entry
                .expect("a backup entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .next()
        .expect("the save left a backup");

    let restored = server
        .send_json(
            "POST",
            "/admin/settings/restore",
            &cookie,
            json!({ "filename": backup }),
        )
        .await;
    assert_eq!(restored.status, 200, "{}", restored.text());

    let rows = outbox_rows(&server).await;
    assert_eq!(
        rows.len(),
        1,
        "the save queued its row and the restore queued none: {rows:?}"
    );
}
