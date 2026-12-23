//! Shared test settings documents for the relay and services tests.

use crate::settings::{
    Info, Network, Nip42Settings, Nip43Settings, Nip45Settings, Nip50Settings, Nip56Settings,
    RateLimiterSettings, Settings,
};

/// A settings document with the fields the relay reads, and nothing else.
///
/// The values that decide behaviour are the shipped defaults where they matter: no limits,
/// NIP-42/43/45/50/56 off, and `relay_url` on loopback.
pub fn settings() -> Settings {
    Settings {
        info: Info {
            relay_url: "wss://relay.example.com".to_owned(),
            name: "nostream-test".to_owned(),
            description: String::new(),
            banner: None,
            icon: None,
            pubkey: String::new(),
            self_: None,
            contact: String::new(),
            terms_of_service: None,
        },
        admin: None,
        payments: None,
        payments_processors: None,
        network: Network::default(),
        workers: None,
        event_store: None,
        limits: None,
        mirroring: None,
        dvm: None,
        nip05: None,
        nip42: None,
        nip43: None,
        nip45: None,
        nip50: None,
        nip56: None,
        nip66: None,
        nip77: None,
        peering: None,
        wot: None,
    }
}

/// Settings with the EWMA limiter selected explicitly, which is the shipped default.
pub fn settings_with_ewma() -> Settings {
    let mut settings = settings();

    settings.limits = Some(crate::settings::Limits {
        rate_limiter: Some(RateLimiterSettings {
            strategy: crate::settings::RateLimiterStrategy::Ewma,
        }),
        ..Default::default()
    });

    settings
}

/// NIP-42 on, with a zero session TTL (the shipped default) and restricted reads enabled
/// with the default kinds.
pub fn nip42_settings() -> Nip42Settings {
    Nip42Settings {
        auth_required: None,
        session_expiry_seconds: Some(0),
        restricted_reads: Some(crate::settings::Nip42RestrictedReads {
            enabled: true,
            kinds: None,
        }),
    }
}

/// NIP-43 on, invite requests allowed, no whitelist.
pub fn nip43_settings() -> Nip43Settings {
    Nip43Settings {
        enabled: true,
        invite_code_expiry_seconds: None,
        default_max_uses: None,
        allow_invite_requests: Some(true),
        invite_request_whitelist: None,
        publish_membership_list: None,
    }
}

/// NIP-45 on.
pub fn nip45_settings() -> Nip45Settings {
    Nip45Settings {
        enabled: Some(true),
    }
}

/// NIP-50 off, which is the shipped default.
pub fn nip50_settings() -> Nip50Settings {
    Nip50Settings::default()
}

/// NIP-56 on, hiding actionable reports.
pub fn nip56_settings() -> Nip56Settings {
    Nip56Settings {
        enabled: true,
        trusted_moderators: Vec::new(),
        hide_actionable_reports: true,
    }
}
