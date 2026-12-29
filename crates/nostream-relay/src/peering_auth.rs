//! Configured peering peer pubkey parsing and lookup.
//!
//! Mirrors `parsePeeringPeerPubkey`, `findConfiguredPeeringPeer` and
//! `isConfiguredPeeringPeer` in `src/utils/peering-auth.ts`. A peer is recognized by an
//! enabled `peering.peers` entry, independently of whether this relay advertises peering in
//! NIP-11 (`peering.enabled`).

use nostream_config::settings::{PeeringPeer, Settings};
use nostream_core::Pubkey;

/// Normalizes a configured peer pubkey to a lowercase-hex `Pubkey`.
///
/// Accepts 64 hex characters in either case or an `npub1…`; anything else is not a peer
/// entry and returns `None` rather than failing an AUTH.
pub fn parse_peering_peer_pubkey(value: &str) -> Option<Pubkey> {
    if value.is_empty() {
        return None;
    }

    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return value.to_ascii_lowercase().parse::<Pubkey>().ok();
    }

    if value.to_ascii_lowercase().starts_with("npub1") {
        let hex = nostream_core::nip19::decode_npub_hex(value).ok()?;

        return hex.parse::<Pubkey>().ok();
    }

    None
}

/// The enabled configured peer entry whose normalized pubkey equals `pubkey`.
pub fn find_configured_peering_peer<'a>(
    settings: &'a Settings,
    pubkey: &Pubkey,
) -> Option<&'a PeeringPeer> {
    settings.peering.as_ref()?.peers.iter().find(|peer| {
        peer.enabled.unwrap_or(true)
            && parse_peering_peer_pubkey(&peer.pubkey).as_ref() == Some(pubkey)
    })
}

/// Whether `pubkey` matches an enabled `peering.peers` entry.
pub fn is_configured_peering_peer(settings: &Settings, pubkey: &Pubkey) -> bool {
    find_configured_peering_peer(settings, pubkey).is_some()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use nostream_config::settings::{PeeringPeer, PeeringSettings};

    use super::*;

    const HEX: &str = "22e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793";
    const NPUB: &str = "npub1yt5qf5nw694k3k6jt8ncgj0fdk4463jv3arshk37kxnsgeljc7fsmhwffw";

    fn settings_with(peers: Vec<PeeringPeer>, enabled: bool) -> Settings {
        let mut settings = nostream_config::testing::settings();
        settings.peering = Some(PeeringSettings {
            enabled,
            contact: None,
            endpoint: None,
            min_request_pow_difficulty: None,
            scopes: Vec::new(),
            terms: Vec::new(),
            peers,
        });
        settings
    }

    #[test]
    fn hex_and_npub_normalize_to_the_same_pubkey() {
        let hex = parse_peering_peer_pubkey(HEX).expect("hex parses");
        let upper = parse_peering_peer_pubkey(&HEX.to_ascii_uppercase()).expect("upper parses");
        let npub = parse_peering_peer_pubkey(NPUB).expect("npub parses");

        assert_eq!(hex, upper);
        assert_eq!(hex, npub);
        assert_eq!(parse_peering_peer_pubkey("not-a-pubkey"), None);
        assert_eq!(parse_peering_peer_pubkey("npub1broken"), None);
        assert_eq!(parse_peering_peer_pubkey(""), None);
    }

    #[test]
    fn only_enabled_peers_are_recognized_and_advertisement_is_independent() {
        let pubkey = parse_peering_peer_pubkey(HEX).expect("fixture parses");
        let other = Pubkey::from_byte_array([9; 32]);

        let settings = settings_with(
            vec![
                PeeringPeer {
                    pubkey: NPUB.to_owned(),
                    relay_url: "wss://peer.example.com".to_owned(),
                    enabled: None,
                },
                PeeringPeer {
                    pubkey: "33e804d26ed16b68db5259e78449e96dab5d464c8f470bda3eb1a70467f2c793"
                        .to_owned(),
                    relay_url: "wss://disabled.example.com".to_owned(),
                    enabled: Some(false),
                },
            ],
            false,
        );

        assert!(is_configured_peering_peer(&settings, &pubkey));
        assert!(!is_configured_peering_peer(&settings, &other));
    }

    #[test]
    fn absent_peering_or_peer_list_recognizes_nobody() {
        let pubkey = parse_peering_peer_pubkey(HEX).expect("fixture parses");

        assert!(!is_configured_peering_peer(
            &nostream_config::testing::settings(),
            &pubkey
        ));
        assert!(!is_configured_peering_peer(
            &settings_with(Vec::new(), true),
            &pubkey
        ));
    }
}
