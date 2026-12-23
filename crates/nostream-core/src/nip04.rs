//! NIP-04 encrypted direct messages. Mirrors the encryption NIP-47 uses for its wallet
//! request and reply content (`src/payments-processors/nwc-payments-processor.ts`'s
//! `@getalby/sdk` client, whose default is NIP-04).
//!
//! The key is the 32-byte ECDH x-coordinate, the IV is 16 random bytes, the cipher is
//! AES-256-CBC with PKCS#7 padding, and the payload is
//! `<base64 ciphertext>?iv=<base64 iv>`.

use aes::Aes256;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};

use crate::crypto::shared_secret_x;
use crate::error::{CoreError, Nip44Error};
use crate::event::Pubkey;

type Encryptor = cbc::Encryptor<Aes256>;
type Decryptor = cbc::Decryptor<Aes256>;

/// Encrypts `plaintext` for `peer` (`nip04.encrypt`).
pub fn encrypt(
    secret_key: &[u8; 32],
    peer: &Pubkey,
    plaintext: &str,
    iv: &[u8; 16],
) -> Result<String, CoreError> {
    let key = shared_secret_x(secret_key, peer)?;
    let ciphertext = Encryptor::new(&key.into(), &(*iv).into())
        .encrypt_padded_vec_mut::<Pkcs7>(plaintext.as_bytes());

    Ok(format!(
        "{}?iv={}",
        STANDARD.encode(ciphertext),
        STANDARD.encode(iv)
    ))
}

/// Decrypts a NIP-04 payload from `peer` (`nip04.decrypt`).
pub fn decrypt(secret_key: &[u8; 32], peer: &Pubkey, payload: &str) -> Result<String, CoreError> {
    let (ciphertext, iv) = payload
        .split_once("?iv=")
        .ok_or_else(|| CoreError::InvalidNip44(Nip44Error::Nip04MissingIv))?;

    let ciphertext = STANDARD
        .decode(ciphertext)
        .map_err(|source| CoreError::InvalidNip44(Nip44Error::Nip04Ciphertext { source }))?;
    let iv = STANDARD
        .decode(iv)
        .map_err(|source| CoreError::InvalidNip44(Nip44Error::Nip04Iv { source }))?;
    let iv: [u8; 16] = iv.try_into().map_err(|iv: Vec<u8>| {
        CoreError::InvalidNip44(Nip44Error::Nip04IvLength { actual: iv.len() })
    })?;

    let key = shared_secret_x(secret_key, peer)?;
    let plaintext = Decryptor::new(&key.into(), &iv.into())
        .decrypt_padded_vec_mut::<Pkcs7>(&ciphertext)
        .map_err(|error| CoreError::InvalidNip44(Nip44Error::Nip04Decrypt { error }))?;

    String::from_utf8(plaintext)
        .map_err(|source| CoreError::InvalidNip44(Nip44Error::Nip04PlaintextUtf8 { source }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::crypto::public_key;

    #[test]
    fn a_message_round_trips_between_the_two_parties() {
        let alice = [1u8; 32];
        let bob = [2u8; 32];
        let alice_public = public_key(&alice).expect("alice's pubkey");
        let bob_public = public_key(&bob).expect("bob's pubkey");

        let payload = encrypt(&alice, &bob_public, "hello bob", &[7u8; 16]).expect("encrypt");

        assert!(payload.contains("?iv="));
        assert_eq!(
            decrypt(&bob, &alice_public, &payload).expect("decrypt"),
            "hello bob"
        );
    }

    #[test]
    fn nip04_reasons_render_exactly() {
        let secret = [1u8; 32];
        let peer = public_key(&[2u8; 32]).expect("peer pubkey");

        assert_eq!(
            decrypt(&secret, &peer, "no-separator")
                .unwrap_err()
                .to_string(),
            "nip04 payload has no iv"
        );
        assert!(
            decrypt(&secret, &peer, "!!!!?iv=AAAA")
                .unwrap_err()
                .to_string()
                .starts_with("nip04 ciphertext: ")
        );
        assert!(
            decrypt(&secret, &peer, "AAAA?iv=!!!!")
                .unwrap_err()
                .to_string()
                .starts_with("nip04 iv: ")
        );
        assert_eq!(
            decrypt(&secret, &peer, "AAAA?iv=AAAA")
                .unwrap_err()
                .to_string(),
            "nip04 iv is 3 bytes"
        );

        let utf8 = String::from_utf8(vec![0xff]).expect_err("invalid utf-8");
        assert!(
            CoreError::InvalidNip44(Nip44Error::Nip04PlaintextUtf8 { source: utf8 })
                .to_string()
                .starts_with("nip04 plaintext: ")
        );
    }
}
