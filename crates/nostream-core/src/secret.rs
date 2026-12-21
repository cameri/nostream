//! Settings secrets and key derivation. Mirrors `src/utils/secret.ts` and `src/@types/base.ts`.

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::CoreError;

/// `deriveFromSecret(purpose)`: HMAC-SHA256 over the purpose with the supplied `SECRET`.
pub fn derive_from_secret(secret: &str, purpose: &str) -> Result<[u8; 32], CoreError> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .map_err(|error| CoreError::InvalidHmacKey(error.to_string()))?;
    mac.update(purpose.as_bytes());
    Ok(mac.finalize().into_bytes().into())
}

/// A value that must not reach a log or an error message.
///
/// `Debug` and `Display` redact, so a field typed `Secret` cannot leak through a `{:?}` or
/// `{}` of the settings struct that carries it. The guarantee is per-field: a field left a
/// plain `String` prints in the clear, and the document-level `redact_settings_secrets`
/// helper in `nostream-config` covers the document surface instead.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            formatter.write_str("Secret(\"\")")
        } else {
            formatter.write_str("Secret(***)")
        }
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("***")
    }
}

impl Secret {
    /// The raw value. Callers must not log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}
