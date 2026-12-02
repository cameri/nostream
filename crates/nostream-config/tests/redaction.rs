//! Redaction, ported from `test/unit/utils/settings-redaction.spec.ts`.

// This integration-test target may unwrap: a failed assertion here is a failed test,
// which is the point. The allowance names this file rather than exempting test targets
// workspace-wide, so a new test file still has to ask.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use nostream_config::path::get_by_path;
use nostream_config::redaction::{
    changed_write_protected_settings_paths, collect_write_protected_settings,
    is_sensitive_settings_path, is_write_protected_settings_path, redact_settings_secrets,
    redact_settings_value,
};
use serde_yaml::Value;

fn document(raw: &str) -> Value {
    serde_yaml::from_str(raw).expect("document parses")
}

#[test]
fn redacts_password_hashes_and_nested_secrets() {
    let input = document(
        "admin:\n  enabled: true\n  passwordHash: hashed-password-value\nmirroring:\n  static:\n    - address: wss://mirror.example\n      secret: mirror-secret-value\npayments:\n  enabled: false\n",
    );
    let redacted = redact_settings_secrets(&input);

    let value = |path: &str| get_by_path(&redacted, path).expect("path").cloned();

    assert_eq!(
        value("admin.passwordHash"),
        Some(Value::String("***".to_owned()))
    );
    assert_eq!(
        value("mirroring.static[0].secret"),
        Some(Value::String("***".to_owned()))
    );
    assert_eq!(
        value("mirroring.static[0].address"),
        Some(Value::String("wss://mirror.example".to_owned()))
    );
    assert_eq!(value("payments.enabled"), Some(Value::Bool(false)));
}

#[test]
fn leaves_empty_secret_values_unchanged() {
    let input =
        document("mirroring:\n  static:\n    - address: wss://mirror.example\n      secret: ''\n");
    let redacted = redact_settings_secrets(&input);
    assert_eq!(
        get_by_path(&redacted, "mirroring.static[0].secret")
            .expect("path")
            .cloned(),
        Some(Value::String(String::new()))
    );
}

#[test]
fn identifies_sensitive_and_write_protected_paths() {
    assert!(is_sensitive_settings_path("admin.passwordHash"));
    assert!(is_sensitive_settings_path("mirroring.static[0].secret"));
    assert!(!is_sensitive_settings_path("payments.enabled"));
    assert!(is_write_protected_settings_path("admin.passwordHash"));
    assert!(!is_write_protected_settings_path(
        "mirroring.static[0].secret"
    ));
}

#[test]
fn redacts_single_values_by_path() {
    assert_eq!(
        redact_settings_value(
            "mirroring.static[0].secret",
            &Value::String("top-secret".to_owned())
        ),
        Value::String("***".to_owned())
    );
    assert_eq!(
        redact_settings_value("payments.enabled", &Value::Bool(true)),
        Value::Bool(true)
    );
    assert_eq!(
        redact_settings_value(
            "admin.notifications.targets[0].url",
            &Value::String("https://discord.com/api/webhooks/secret".to_owned())
        ),
        Value::String("***".to_owned())
    );
}

#[test]
fn redacts_notification_webhook_urls_in_nested_settings() {
    let input = document(
        "admin:\n  notifications:\n    targets:\n      - id: slack-ops\n        type: slack\n        enabled: true\n        url: https://hooks.slack.com/services/T00/B00/xxxxx\n",
    );
    let redacted = redact_settings_secrets(&input);
    assert_eq!(
        get_by_path(&redacted, "admin.notifications.targets[0].url")
            .expect("path")
            .cloned(),
        Some(Value::String("***".to_owned()))
    );
}

#[test]
fn a_non_secret_url_somewhere_else_is_left_alone() {
    assert!(!is_sensitive_settings_path("info.relay_url"));
    assert!(!is_sensitive_settings_path("mirroring.static[0].address"));
}

#[test]
fn the_subtree_root_still_redacts_webhook_urls() {
    // Regression for round 3 item 4: every earlier redaction test rooted the walk at the
    // full settings document, so paths carried `admin.notifications.`; the admin
    // notifications getter roots it at the notifications subtree, and the bare-subtree
    // serialization produced `targets[0].url`, which the `url` rule did not match —
    // while botToken (a sensitive key anywhere) redacted, hiding the gap.
    use nostream_config::notifications::{
        AdminNotificationsSettings, OperatorNotificationChannelType,
        OperatorNotificationEventToggles, OperatorNotificationRetrySettings,
        OperatorNotificationTarget, get_redacted_admin_notifications,
    };

    let settings = AdminNotificationsSettings {
        enabled: true,
        targets: vec![OperatorNotificationTarget {
            id: "t1".to_owned(),
            target_type: OperatorNotificationChannelType::Discord,
            enabled: Some(true),
            url: Some(nostream_core::Secret(
                "https://discord.com/api/webhooks/token-value".to_owned(),
            )),
            bot_token: Some(nostream_core::Secret("bot-token-value".to_owned())),
            chat_id: None,
            secret: Some(nostream_core::Secret("hmac-key-value".to_owned())),
        }],
        events: OperatorNotificationEventToggles::default(),
        retry: OperatorNotificationRetrySettings::default(),
        delivery_log_retention_days: None,
    };

    let redacted = get_redacted_admin_notifications(&settings, None).expect("redacts");
    let url = redacted.targets[0]
        .url
        .as_ref()
        .map(|secret| secret.expose());
    let bot = redacted.targets[0]
        .bot_token
        .as_ref()
        .map(|secret| secret.expose());
    assert_eq!(url, Some("***"), "the webhook url must redact");
    assert_eq!(bot, Some("***"));
    assert_eq!(
        redacted.targets[0]
            .secret
            .as_ref()
            .map(|secret| secret.expose()),
        Some("***"),
        "the HMAC signing key must redact"
    );
    assert!(!format!("{redacted:?}").contains("token-value"));
    assert!(!format!("{redacted:?}").contains("hmac-key-value"));
}

#[test]
fn the_typed_signing_secret_redacts_in_the_document_walk() {
    let input = document(
        "admin:\n  notifications:\n    targets:\n      - id: http-ops\n        type: http\n        enabled: true\n        url: https://a.example/hook\n        secret: super-secret\n",
    );
    let redacted = redact_settings_secrets(&input);

    assert_eq!(
        get_by_path(&redacted, "admin.notifications.targets[0].secret")
            .expect("path")
            .cloned(),
        Some(Value::String("***".to_owned()))
    );
    assert!(is_sensitive_settings_path(
        "admin.notifications.targets[0].secret"
    ));
}

fn targets() -> Value {
    document(
        "- id: slack-ops\n  type: slack\n  enabled: true\n  url: https://hooks.slack.com/services/T00/B00/slack-hook-value\n- id: tg-ops\n  type: telegram\n  enabled: true\n  botToken: tg-bot-token-value\n  chatId: '-100200'\n- id: http-ops\n  type: http\n  enabled: true\n  url: https://ops.example/hook\n  secret: hmac-key-value\n",
    )
}

fn redacted() -> Value {
    Value::String("***".to_owned())
}

#[test]
fn a_value_written_at_a_parent_path_redacts_the_secrets_inside_it() {
    let mut notifications = serde_yaml::Mapping::new();
    notifications.insert("targets".into(), targets());
    notifications.insert("recipients".into(), document("- ops@example.com\n"));
    let notifications = Value::Mapping(notifications);

    let value = redact_settings_value("admin.notifications", &notifications);
    assert_eq!(value["targets"][0]["url"], redacted());
    assert_eq!(
        value["targets"][0]["id"],
        Value::String("slack-ops".to_owned())
    );
    assert_eq!(value["targets"][1]["botToken"], redacted());
    assert_eq!(
        value["targets"][1]["chatId"],
        Value::String("-100200".to_owned())
    );
    assert_eq!(value["targets"][2]["url"], redacted());
    assert_eq!(value["targets"][2]["secret"], redacted());
    assert_eq!(value["recipients"], document("- ops@example.com\n"));

    let value = redact_settings_value("admin.notifications.targets", &targets());
    assert_eq!(value[0]["url"], redacted());
    assert_eq!(value[1]["botToken"], redacted());

    let value = redact_settings_value("admin.notifications.targets[1]", &targets()[1]);
    assert_eq!(value["botToken"], redacted());
    assert_eq!(value["chatId"], Value::String("-100200".to_owned()));

    let mut admin = serde_yaml::Mapping::new();
    admin.insert("notifications".into(), notifications);
    let value = redact_settings_value("admin", &Value::Mapping(admin));
    assert_eq!(value["notifications"]["targets"][0]["url"], redacted());
    assert_eq!(value["notifications"]["targets"][1]["botToken"], redacted());
}

#[test]
fn a_path_with_whitespace_the_settings_reader_ignores_still_redacts() {
    let mut notifications = serde_yaml::Mapping::new();
    notifications.insert("targets".into(), targets());
    let notifications = Value::Mapping(notifications);

    let value = redact_settings_value(" admin.notifications ", &notifications);
    assert_eq!(value["targets"][0]["url"], redacted());
    assert_eq!(value["targets"][1]["botToken"], redacted());

    let value = redact_settings_value("admin. notifications.targets", &targets());
    assert_eq!(value[0]["url"], redacted());

    assert_eq!(
        redact_settings_value(
            "admin.notifications.targets[0]. url",
            &Value::String("https://hooks.slack.com/services/T00".to_owned())
        ),
        redacted()
    );
    assert_eq!(
        redact_settings_value(
            "admin.notifications.targets[1].botToken ",
            &Value::String("tg-bot-token-value".to_owned())
        ),
        redacted()
    );
    assert!(is_sensitive_settings_path(
        " admin.notifications.targets[0].url"
    ));
}

#[test]
fn a_bracketed_suffix_that_is_not_an_index_is_part_of_the_key() {
    assert!(is_sensitive_settings_path("mirroring.static[0].secret[2]"));
    assert!(!is_sensitive_settings_path(
        "admin.notifications.targets[0].secret[label]"
    ));

    let target = document(
        "id: http-ops\ntype: http\nurl: https://ops.example/hook\nsecret: hmac-key-value\n'secret[label]': signing key\n",
    );
    let value = redact_settings_value("admin.notifications.targets[0]", &target);
    assert_eq!(value["secret"], redacted());
    assert_eq!(
        value["secret[label]"],
        Value::String("signing key".to_owned())
    );
}

#[test]
fn the_walk_classifies_each_value_as_its_full_path_does() {
    let input = document(
        "admin:\n  notifications:\n    targets:\n      - url: https://a.example/hook\n    targetsX:\n      - url: https://b.example/hook\n    targ:\n      url: https://c.example/hook\n      ets:\n        - url: https://h.example/hook\n  notifications.targets:\n    - url: https://d.example/hook\nadmin.notifications.targets:\n  - url: https://e.example/hook\nother:\n  url: https://f.example/\n  a.botToken: dotted-token\n  'secret[2]': indexed-secret\n",
    );
    let cases = [
        (
            "admin.notifications.targets[0].url",
            &["admin", "notifications", "targets"][..],
            Some(0),
            "url",
            true,
        ),
        (
            "admin.notifications.targetsX[0].url",
            &["admin", "notifications", "targetsX"][..],
            Some(0),
            "url",
            true,
        ),
        (
            "admin.notifications.targ.url",
            &["admin", "notifications", "targ"][..],
            None,
            "url",
            false,
        ),
        (
            "admin.notifications.targ.ets[0].url",
            &["admin", "notifications", "targ", "ets"][..],
            Some(0),
            "url",
            false,
        ),
        (
            "admin.notifications.targets[0].url",
            &["admin", "notifications.targets"][..],
            Some(0),
            "url",
            true,
        ),
        (
            "admin.notifications.targets[0].url",
            &["admin.notifications.targets"][..],
            Some(0),
            "url",
            true,
        ),
        ("other.url", &["other"][..], None, "url", false),
        ("other.a.botToken", &["other"][..], None, "a.botToken", true),
        ("other.secret[2]", &["other"][..], None, "secret[2]", true),
    ];

    let walked = redact_settings_secrets(&input);
    for (path, parents, index, key, secret) in cases {
        assert_eq!(is_sensitive_settings_path(path), secret, "{path}");
        let leaf = |document: &Value| {
            let mut node = document;
            for parent in parents {
                node = &node[*parent];
            }
            if let Some(index) = index {
                node = &node[index];
            }
            node[key].clone()
        };
        let expected = if secret { redacted() } else { leaf(&input) };
        assert_eq!(leaf(&walked), expected, "{path} via {parents:?}");
    }

    let value = redact_settings_value("admin.notifications", &input["admin"]["notifications"]);
    assert_eq!(value["targets"][0]["url"], redacted());
    assert_eq!(value["targetsX"][0]["url"], redacted());
    assert_eq!(
        value["targ"]["url"],
        Value::String("https://c.example/hook".to_owned())
    );

    let listed = document("notifications:\n  - targets:\n      - url: https://g.example/hook\n");
    assert!(!is_sensitive_settings_path(
        "admin.notifications[0].targets[0].url"
    ));
    assert_eq!(
        redact_settings_value("admin", &listed)["notifications"][0]["targets"][0]["url"],
        Value::String("https://g.example/hook".to_owned())
    );
}

/// The document comparison behind the write-protected refusal: a path above a protected value
/// writes that value too, so what is protected is read from the document, not from the paths
/// of the request (`settings-redaction.ts:56-86`).
#[test]
fn a_write_above_a_protected_value_moves_it() {
    let before = document(
        "admin:\n  passwordHash: scrypt:old\n  notifications:\n    targets: []\nother: 1\n",
    );
    assert_eq!(
        collect_write_protected_settings(&before)
            .keys()
            .collect::<Vec<_>>(),
        vec!["admin.passwordHash"]
    );

    let replaced = document("admin:\n  passwordHash: scrypt:new\n");
    assert_eq!(
        changed_write_protected_settings_paths(&before, &replaced),
        vec!["admin.passwordHash".to_owned()],
        "replacing `admin` writes its hash"
    );

    let removed = document("admin:\n  notifications:\n    targets: []\n");
    assert_eq!(
        changed_write_protected_settings_paths(&before, &removed),
        vec!["admin.passwordHash".to_owned()],
        "removing the value counts too"
    );

    assert!(
        changed_write_protected_settings_paths(&before, &before).is_empty(),
        "an unchanged document moves nothing"
    );
    assert!(
        changed_write_protected_settings_paths(
            &before,
            &document("admin:\n  passwordHash: scrypt:old\n"),
        )
        .is_empty(),
        "a write elsewhere under `admin` leaves the hash alone"
    );
}

#[test]
fn protected_values_are_collected_inside_lists() {
    let listed = document("accounts:\n  - passwordHash: one\n  - passwordHash: two\n");
    assert_eq!(
        collect_write_protected_settings(&listed)
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            "accounts[0].passwordHash".to_owned(),
            "accounts[1].passwordHash".to_owned(),
        ]
    );
}
