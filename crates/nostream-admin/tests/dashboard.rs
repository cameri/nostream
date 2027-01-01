//! AC17 — the page and its assets under a relay prefix: no placeholder left, the scripts under
//! the prefix, the name in the title, one nonce across the header and every `<script>`, an
//! asset byte-identical with a query string, a traversal refused, and no unprefixed surface.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Fixture, TestServer};

async fn prefixed_server() -> TestServer {
    TestServer::start_with(
        Fixture::default()
            .with(
                "info.relay_url",
                serde_json::json!("wss://relay.example/nostr"),
            )
            .with("info.name", serde_json::json!("Example")),
    )
    .await
}

/// The value of `nonce="…"` on every `<script>` tag of the page.
fn script_nonces(html: &str) -> Vec<String> {
    let mut nonces = Vec::new();
    let mut rest = html;
    while let Some(index) = rest.find("<script") {
        let tag_end = rest[index..]
            .find('>')
            .map(|offset| index + offset)
            .unwrap_or(rest.len());
        let tag = &rest[index..tag_end];
        if let Some(nonce_at) = tag.find("nonce=\"") {
            let value = &tag[nonce_at + "nonce=\"".len()..];
            let end = value.find('"').unwrap_or(value.len());
            nonces.push(value[..end].to_owned());
        }
        rest = &rest[tag_end..];
    }
    nonces
}

/// The value of `href="…"` on every `<link rel="stylesheet" …>` tag of the page.
fn stylesheet_hrefs(html: &str) -> Vec<String> {
    let mut hrefs = Vec::new();
    let mut rest = html;
    while let Some(index) = rest.find("<link") {
        let tag_end = rest[index..]
            .find('>')
            .map(|offset| index + offset)
            .unwrap_or(rest.len());
        let tag = &rest[index..tag_end];
        let is_stylesheet = tag.contains("rel=\"stylesheet\"") || tag.contains("rel='stylesheet'");
        if !is_stylesheet {
            rest = &rest[tag_end..];
            continue;
        }
        if let Some(href_at) = tag.find("href=\"") {
            let value = &tag[href_at + "href=\"".len()..];
            let end = value.find('"').unwrap_or(value.len());
            hrefs.push(value[..end].to_owned());
        }
        rest = &rest[tag_end..];
    }
    hrefs
}

#[tokio::test]
async fn the_page_loads_no_remote_stylesheet() {
    let server = prefixed_server().await;
    let response = server.get("/nostr/admin/").await;
    assert_eq!(response.status, 200);
    let policy = response
        .header("content-security-policy")
        .expect("a CSP header")
        .to_owned();
    assert!(
        policy.contains("style-src 'self'; font-src 'self'"),
        "style-src and font-src are self-only: {policy}"
    );
    let html = response.text();
    let hrefs = stylesheet_hrefs(&html);
    assert_eq!(
        hrefs,
        vec![
            "/nostr/admin/assets/bootstrap.min.css?v=5.2.3".to_owned(),
            "/nostr/admin/assets/dashboard.css?v=site-6".to_owned(),
        ],
        "only same-origin stylesheets: {hrefs:?}"
    );
    for href in &hrefs {
        assert!(
            href.starts_with("/nostr/admin/assets/") && !href.contains("://"),
            "stylesheet must be same-origin: {href}"
        );
        let asset = server.get(href).await;
        assert_eq!(asset.status, 200, "stylesheet served: {href}");
        assert_eq!(asset.content_type(), "text/css; charset=utf-8", "{href}");
    }
}

#[tokio::test]
async fn the_page_has_no_placeholder_left() {
    let server = prefixed_server().await;
    let response = server.get("/nostr/admin/").await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.content_type(), "text/html; charset=utf8");
    assert!(!response.text().contains("{{"), "no placeholder survives");
}

#[tokio::test]
async fn the_scripts_begin_with_the_prefix() {
    let server = prefixed_server().await;
    let response = server.get("/nostr/admin/").await;
    let html = response.text();
    let mut sources = Vec::new();
    let mut rest = html.as_str();
    while let Some(index) = rest.find("<script src=\"") {
        let value = &rest[index + "<script src=\"".len()..];
        let end = value.find('"').unwrap();
        sources.push(value[..end].to_owned());
        rest = &value[end..];
    }
    assert_eq!(sources.len(), 6, "six scripts: {sources:?}");
    for source in &sources {
        assert!(
            source.starts_with("/nostr/admin/assets/"),
            "the script's src carries the prefix: {source}"
        );
    }
    assert!(html.contains("/nostr/admin/assets/dashboard.css?v=site-6"));
}

#[tokio::test]
async fn the_title_carries_the_name() {
    let server = prefixed_server().await;
    let html = server.get("/nostr/admin/").await.text();
    assert!(
        html.contains("<title>Example Admin</title>"),
        "the name is substituted"
    );
}

#[tokio::test]
async fn the_csp_nonce_matches_every_script() {
    let server = prefixed_server().await;
    let response = server.get("/nostr/admin/").await;
    let policy = response
        .header("content-security-policy")
        .expect("a CSP header")
        .to_owned();
    let html = response.text();
    let nonces = script_nonces(&html);
    assert!(!nonces.is_empty(), "every script carries a nonce");
    let first = nonces[0].clone();
    assert!(
        nonces.iter().all(|nonce| *nonce == first),
        "one nonce per response"
    );
    assert!(
        policy.contains(&format!("'nonce-{first}'")),
        "the header carries the same nonce: {policy}"
    );
    assert!(policy.contains("default-src 'self'"));
    assert!(policy.contains("script-src"));
}

#[tokio::test]
async fn an_asset_is_served_byte_identically_with_a_query_string() {
    let server = prefixed_server().await;
    let response = server
        .get("/nostr/admin/assets/dashboard.css?v=site-6")
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.content_type(), "text/css; charset=utf-8");
    let on_disk =
        std::fs::read(common::resources_root().join("admin/assets/dashboard.css")).unwrap();
    assert_eq!(response.body, on_disk);
}

#[tokio::test]
async fn a_traversal_name_is_404() {
    let server = prefixed_server().await;
    for name in [
        "..%2Fdashboard.html",
        "..%2F..%2Fdefault-settings.yaml",
        "%2E%2E%2Fdashboard.html",
        "nope.js",
    ] {
        let response = server.get(&format!("/nostr/admin/assets/{name}")).await;
        assert_eq!(response.status, 404, "{name}: {}", response.status);
    }
}

#[tokio::test]
async fn the_unprefixed_surface_is_404() {
    let server = prefixed_server().await;
    let response = server.get("/admin/session").await;
    assert_eq!(
        response.status,
        404,
        "no prefix, no surface: {}",
        response.text()
    );
}

#[tokio::test]
async fn every_notification_target_card_label_binds_to_an_input_id() {
    let server = prefixed_server().await;
    let script = server
        .get("/nostr/admin/assets/notifications.js")
        .await
        .text();

    for (label_var, control_var, suffix) in [
        ("typeLabel", "typeSelect", "type"),
        ("enabledLabel", "enabledInput", "enabled"),
        ("urlLabel", "urlInput", "url"),
        ("secretLabel", "secretInput", "secret"),
        ("botLabel", "botInput", "bot-token"),
        ("chatLabel", "chatInput", "chat-id"),
    ] {
        let has_id = script.contains(&format!("{control_var}.id = `${{fieldIdPrefix}}-{suffix}`"))
            || script.contains(&format!("{control_var}.id = {label_var}.htmlFor"));
        assert!(has_id, "{control_var} assigns a per-card id for {suffix}");

        let has_for = script.contains(&format!(
            "{label_var}.htmlFor = `${{fieldIdPrefix}}-{suffix}`"
        )) || script.contains(&format!("{label_var}.htmlFor = {control_var}.id"));
        assert!(
            has_for,
            "{label_var} sets htmlFor resolving to {control_var}.id"
        );
    }

    assert!(
        script.contains("typeLabel.textContent = 'Target type'"),
        "typeSelect has an accessible label text"
    );
}

/// The hex value of one `--name: #rrggbb;` token inside the console-theme palette block.
fn palette_token(stylesheet: &str, name: &str) -> [u8; 3] {
    let start = stylesheet
        .find(".admin-dashboard.console-theme,")
        .expect("the console-theme palette block");
    let block_end = stylesheet[start..].find('}').expect("palette block end") + start;
    let block = &stylesheet[start..block_end];
    let needle = format!("--{name}: #");
    let at = block.find(&needle).expect("palette token") + needle.len();
    let hex = &block[at..at + 6];
    [
        u8::from_str_radix(&hex[0..2], 16).expect("red"),
        u8::from_str_radix(&hex[2..4], 16).expect("green"),
        u8::from_str_radix(&hex[4..6], 16).expect("blue"),
    ]
}

/// Resolve a `property: value;` declaration in a rule block, or `None` when absent.
fn declaration<'a>(block: &'a str, property: &str) -> Option<&'a str> {
    block.lines().find_map(|line| {
        let line = line.trim().strip_suffix(';')?;
        let (name, value) = line.split_once(':')?;
        (name.trim() == property).then(|| value.trim())
    })
}

/// A CSS color from `var(--token)` (palette hex) or a literal `#rrggbb`.
fn color(stylesheet: &str, value: &str) -> [u8; 3] {
    if let Some(token) = value
        .strip_prefix("var(--")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        palette_token(stylesheet, token)
    } else if let Some(hex) = value.strip_prefix('#') {
        let hex: String = match hex.len() {
            3 => hex.chars().flat_map(|digit| [digit, digit]).collect(),
            6 => hex.to_owned(),
            _ => panic!("unsupported hex color value {value:?}"),
        };
        [
            u8::from_str_radix(&hex[0..2], 16).expect("red"),
            u8::from_str_radix(&hex[2..4], 16).expect("green"),
            u8::from_str_radix(&hex[4..6], 16).expect("blue"),
        ]
    } else {
        panic!("unsupported color value {value:?}");
    }
}

/// WCAG 2.1 relative luminance of an sRGB color.
fn luminance(rgb: [u8; 3]) -> f64 {
    let channel = |byte: u8| {
        let value = f64::from(byte) / 255.0;
        if value <= 0.03928 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

/// WCAG 2.1 contrast ratio between two colors.
fn contrast(left: [u8; 3], right: [u8; 3]) -> f64 {
    let (a, b) = (luminance(left), luminance(right));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn primary_button_labels_clear_wcag_aa_against_their_fill() {
    let stylesheet =
        std::fs::read_to_string(common::resources_root().join("admin/assets/dashboard.css"))
            .expect("the console stylesheet");

    for (selector, fill_value, minimum) in [
        (
            ".admin-dashboard.console-theme #login-button,\n.admin-dashboard.console-theme .btn-settings-apply:not(:disabled),\n.admin-dashboard.console-theme #notifications-save-button {",
            "var(--pink)",
            4.5,
        ),
        (
            ".admin-dashboard.console-theme #login-button:hover,\n.admin-dashboard.console-theme .btn-settings-apply:not(:disabled):hover,\n.admin-dashboard.console-theme #notifications-save-button:hover {",
            "var(--pink-hi)",
            4.5,
        ),
    ] {
        // Find the rule block by its whole selector list; a runtime rule keeps the labels as
        // readable as the stylesheet's.
        let open = stylesheet.find(selector).expect("the primary button rule") + selector.len();
        let close = stylesheet[open..].find('}').expect("rule close") + open;
        let block = &stylesheet[open..close];
        let background = color(&stylesheet, declaration(block, "background").expect("fill"));
        let foreground = color(
            &stylesheet,
            declaration(block, "color").expect("label color"),
        );
        assert_eq!(
            background,
            color(&stylesheet, fill_value),
            "the rule paints {fill_value}"
        );
        let ratio = contrast(foreground, background);
        assert!(
            ratio >= minimum,
            "primary button contrast is {ratio:.2}:1, below WCAG AA {minimum}:1 for {selector}"
        );
    }
}
