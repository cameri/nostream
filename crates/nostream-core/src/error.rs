//! The crate's error type. Every library crate in this workspace names its own.
//!
//! Each failure class of [`CoreError`] carries a typed payload whose `Display` is the capture's
//! message, byte for byte: the NIP-05 transport, the event schema, NIP-44/NIP-04, NIP-98,
//! NIP-77 negentropy storage, NIP-03/OpenTimestamps, and wire-message decoding.

use thiserror::Error;

/// Errors raised by `nostream-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    /// A Phase 1 stub. The module names the call that is not implemented yet.
    #[error("not implemented in Phase 1 (job 005): {module}")]
    NotImplemented { module: &'static str },

    /// A network fetch a service seam performs failed (NIP-05 verification's document).
    #[error("{0}")]
    Fetch(FetchError),

    /// The event violates the base schema (id/sig length, kind range, tag shape).
    #[error("invalid event: {0}")]
    InvalidEvent(EventError),

    /// The event's signature does not verify over its id.
    #[error("invalid signature")]
    InvalidSignature,

    /// HMAC rejected the key supplied for secret derivation.
    #[error("{0}")]
    InvalidHmacKey(#[source] hmac::digest::InvalidLength),

    /// `created_at` is farther ahead of the reference time than the relay allows
    /// (`src/handlers/event-message-handler.ts:204-212`).
    #[error("rejected: created_at is more than {delta} seconds in the future")]
    CreatedAtInFuture { delta: i64 },

    /// `created_at` is farther behind the reference time than the relay allows
    /// (`src/handlers/event-message-handler.ts:214-218`).
    #[error("rejected: created_at is more than {delta} seconds in the past")]
    CreatedAtInPast { delta: i64 },

    /// A NIP-44 payload failed its version, size, padding or MAC check. The message is
    /// the capture's, verbatim (`src/utils/nip44.ts:116-150`).
    #[error("{0}")]
    InvalidNip44(Nip44Error),

    /// A NIP-98 `Authorization` header failed verification against its request. The
    /// message is the capture's reason, verbatim (`src/utils/nip98.ts:146-273`).
    #[error("{0}")]
    InvalidNip98(Nip98Error),

    /// NIP-77 storage could not be built from the items offered (negative or
    /// out-of-range `created_at`, or a set the storage refused).
    #[error("invalid negentropy storage: {0}")]
    InvalidNegentropyStorage(NegentropyStorageError),

    /// A wire frame could not be decoded into a known message.
    #[error("invalid message: {0}")]
    InvalidMessage(MessageError),

    /// A NIP-03 OpenTimestamps proof was rejected. The message is the capture's reason,
    /// verbatim (`src/utils/nip03.ts`).
    #[error(transparent)]
    Ots(#[from] OtsError),

    /// The relay's signing key configuration is missing or malformed.
    #[error("relay configuration: {0}")]
    Configuration(String),

    /// A wired web-of-trust graph failed an operation.
    #[error("wot graph: {0}")]
    WotGraph(String),
}

/// A NIP-05 fetch failure. The third-party transport, TLS and request errors are boxed so this
/// crate keeps no HTTP or TLS dependency.
#[derive(Debug, Error)]
pub enum FetchError {
    /// A fetch or redirect URL did not parse.
    #[error("{context}: {source}")]
    UrlParse {
        context: &'static str,
        #[source]
        source: url::ParseError,
    },

    /// The initial NIP-05 fetch target is not an allowed host.
    #[error("refused NIP-05 fetch to unsafe target: {target}")]
    UnsafeFetchTarget { target: String },

    /// The response body exceeded the caller's cap.
    #[error("response body exceeds {max_bytes} bytes")]
    BodyTooLarge { max_bytes: usize },

    /// The redirect budget was exhausted.
    #[error("too many redirects")]
    TooManyRedirects,

    /// A redirect named a target the NIP-05 fetch refuses.
    #[error("refused redirect to unsafe target: {target}")]
    UnsafeRedirect { target: String },

    /// The fetch did not finish inside its deadline.
    #[error("timed out after {timeout_ms} ms fetching {url}")]
    Timeout { url: String, timeout_ms: u64 },

    /// A URL had no host.
    #[error("{context} has no host")]
    MissingHost { context: &'static str },

    /// The proxy URL used a scheme the tunnel cannot speak.
    #[error("unsupported proxy protocol {scheme}: for NIP-05")]
    UnsupportedProxyScheme { scheme: String },

    /// The target resolved to a private address.
    #[error("refused NIP-05 target {host} resolving to a private address")]
    PrivateTarget { host: String },

    /// No checked address was available to connect to.
    #[error("no address to connect to for {host}")]
    NoAddress { host: String },

    /// Setting up the tunnel to the proxy timed out.
    #[error("timed out setting up a tunnel to {host} through proxy {proxy}")]
    SetupTimeout { host: String, proxy: String },

    /// A host name was not a valid TLS name.
    #[error("NIP-05 host {host}: {source}")]
    HostName {
        host: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// A named stage of the tunnel exchange failed.
    #[error("{stage}: {source}")]
    Stage {
        stage: &'static str,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// A transport error rendered as its own message.
    #[error("{source}")]
    Transport {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// A transport error rendered with its source chain joined by `": "`.
    #[error("{}", describe_error_chain(source.as_ref()))]
    TransportChain {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The proxy could not be reached.
    #[error("could not reach proxy {proxy} for {host}: {source}")]
    ProxyUnreachable {
        proxy: String,
        host: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The proxy refused the CONNECT.
    #[error("proxy {proxy} refused CONNECT to {host}: {reason}")]
    ProxyRefused {
        proxy: String,
        host: String,
        reason: ProxyRefusal,
    },
}

/// Why a proxy refused a CONNECT request.
#[derive(Debug, Error)]
pub enum ProxyRefusal {
    /// The reply head exceeded the fixed cap.
    #[error("response too large")]
    ResponseTooLarge,

    /// The proxy closed the connection before sending a complete head.
    #[error("connection closed")]
    ConnectionClosed,

    /// Reading or writing the proxy connection failed.
    #[error("{0}")]
    Io(#[source] std::io::Error),

    /// The reply had no status line.
    #[error("no status line")]
    MissingStatusLine,

    /// The proxy answered a non-2xx status.
    #[error("{line}")]
    StatusLine { line: String },
}

/// Renders an error and every cause below it, joined by `": "`.
fn describe_error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();

    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }

    message
}

/// Why an event failed id, signature, field or schema validation.
#[derive(Debug, Error)]
pub enum EventError {
    /// The base schema rejected the event.
    #[error("{0}")]
    Schema(SchemaViolation),

    /// A hex field had the wrong length.
    #[error("{field}: expected {expected} lowercase hex characters, got {actual}")]
    HexLength {
        field: &'static str,
        expected: usize,
        actual: usize,
    },

    /// A hex field contained a character outside lowercase hex.
    #[error("{field}: must be lowercase hexadecimal")]
    NotLowercaseHex { field: &'static str },

    /// A hex field failed to decode.
    #[error("{field}: {source}")]
    Hex {
        field: &'static str,
        #[source]
        source: hex::FromHexError,
    },

    /// The canonical event array could not be serialized.
    #[error("canonical serialization: {source}")]
    CanonicalSerialization {
        #[source]
        source: serde_json::Error,
    },

    /// The event's public key bytes are not a valid x-only key.
    #[error("pubkey: {source}")]
    Pubkey {
        #[source]
        source: secp256k1::Error,
    },

    /// The secret key bytes are not a valid secp256k1 secret key.
    #[error("secret key: {source}")]
    SecretKey {
        #[source]
        source: secp256k1::Error,
    },
}

/// One event-schema refusal, mirroring `eventSchema`'s own message.
#[derive(Debug, Error)]
pub enum SchemaViolation {
    /// `created_at` was negative.
    #[error("Number must be greater than or equal to 0")]
    CreatedAtBeforeEpoch,

    /// `created_at` was at or beyond the schema's upper bound.
    #[error("Invalid timestamp")]
    InvalidTimestamp,

    /// A tag tuple was empty.
    #[error("Array must contain at least 1 element(s)")]
    EmptyTag,

    /// A tag's name was empty.
    #[error("String must contain at least 1 character(s)")]
    EmptyTagName,

    /// A kind-7 reaction had no non-empty `e` or `a` tag.
    #[error("Reaction event (kind 7) must have at least one e or a tag")]
    ReactionMissingTarget,

    /// A kind-17 external content reaction lacked a non-empty `k` or `i` tag.
    #[error("External content reaction event (kind 17) must have k and i tags")]
    ExternalContentReactionMissingTags,

    /// A relay-list `r` tag was not a valid URL.
    #[error("Invalid relay URL")]
    InvalidRelayUrl,

    /// A `g` tag was not a valid geohash.
    #[error("Invalid geohash")]
    InvalidGeohash,
}

/// Why a NIP-44 or NIP-04 payload failed.
#[derive(Debug, Error)]
pub enum Nip44Error {
    /// The payload was empty or started with `#`.
    #[error("unknown version")]
    UnknownVersion,

    /// The payload's version byte was not 2.
    #[error("unknown version {version}")]
    UnknownVersionNumber { version: u8 },

    /// The payload was not a decodable or properly sized structure.
    #[error("invalid data size")]
    InvalidDataSize,

    /// The MAC did not match.
    #[error("invalid MAC")]
    InvalidMac,

    /// A cipher or MAC key had the wrong length.
    #[error("invalid key length: {source}")]
    InvalidKeyLength {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The plaintext length was outside the NIP-44 range.
    #[error("invalid plaintext length")]
    InvalidPlaintextLength,

    /// The decoded payload had invalid padding.
    #[error("invalid padding")]
    InvalidPadding,

    /// The base64 payload length was outside the NIP-44 range.
    #[error("invalid payload size")]
    InvalidPayloadSize,

    /// The conversation key was too short for HKDF.
    #[error("invalid conversation key: {source}")]
    InvalidConversationKey {
        #[source]
        source: hkdf::InvalidPrkLength,
    },

    /// HKDF expansion refused the requested output length.
    #[error("{source}")]
    HkdfExpand {
        #[source]
        source: hkdf::InvalidLength,
    },

    /// A NIP-04 payload had no `?iv=` separator.
    #[error("nip04 payload has no iv")]
    Nip04MissingIv,

    /// The NIP-04 ciphertext was not valid base64.
    #[error("nip04 ciphertext: {source}")]
    Nip04Ciphertext {
        #[source]
        source: base64::DecodeError,
    },

    /// The NIP-04 IV was not valid base64.
    #[error("nip04 iv: {source}")]
    Nip04Iv {
        #[source]
        source: base64::DecodeError,
    },

    /// The decoded NIP-04 IV was not 16 bytes.
    #[error("nip04 iv is {actual} bytes")]
    Nip04IvLength { actual: usize },

    /// NIP-04 PKCS#7 unpadding failed.
    #[error("nip04 plaintext: {error}")]
    Nip04Decrypt {
        error: cbc::cipher::block_padding::UnpadError,
    },

    /// The NIP-04 plaintext was not UTF-8.
    #[error("nip04 plaintext: {source}")]
    Nip04PlaintextUtf8 {
        #[source]
        source: std::string::FromUtf8Error,
    },
}

/// Why a NIP-98 `Authorization` header was rejected, matching the capture's reasons.
#[derive(Debug, Error)]
pub enum Nip98Error {
    #[error("missing authorization header")]
    MissingAuthorizationHeader,
    #[error("invalid authorization header")]
    InvalidAuthorizationHeader,
    #[error("invalid authorization encoding")]
    InvalidAuthorizationEncoding,
    #[error("invalid authorization event json")]
    InvalidAuthorizationEventJson,
    #[error("invalid authorization event")]
    InvalidAuthorizationEvent,
    #[error("invalid: auth event must be kind 27235")]
    WrongKind,
    #[error("invalid: created_at is too far from the current time")]
    CreatedAtOutOfRange,
    #[error("invalid: event id does not match")]
    EventIdMismatch,
    #[error("invalid: event signature verification failed")]
    SignatureFailed,
    #[error("invalid: missing u tag")]
    MissingUrlTag,
    #[error("invalid: u tag does not match request url")]
    UrlTagMismatch,
    #[error("invalid: missing method tag")]
    MissingMethodTag,
    #[error("invalid: method tag does not match request method")]
    MethodTagMismatch,
    #[error("invalid: missing payload tag")]
    MissingPayloadTag,
    #[error("invalid: payload tag does not match request body")]
    PayloadTagMismatch,
}

/// Why NIP-77 storage could not be built.
#[derive(Debug, Error)]
pub enum NegentropyStorageError {
    /// An item's `created_at` was negative or at the sentinel.
    #[error("bad timestamp for added item: {created_at}")]
    BadTimestamp { created_at: i64 },

    /// The storage refused an inserted item.
    #[error("{source}")]
    Insert {
        #[source]
        source: negentropy::Error,
    },

    /// The storage refused to seal.
    #[error("{source}")]
    Seal {
        #[source]
        source: negentropy::Error,
    },
}

/// Why a wire message, NIP-19 value, invite setting or random recording was rejected.
#[derive(Debug, Error)]
pub enum MessageError {
    /// Adaptive PoW was asked about a NaN event rate.
    #[error("adaptive pow: the event rate is not a number")]
    AdaptivePowRateNotNumber,

    /// A NIP-19 bech32 string did not decode.
    #[error("nip19: `{value}` is not bech32: {source}")]
    Nip19NotBech32 {
        value: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// A NIP-19 bech32 string had the wrong human-readable part.
    #[error("nip19: `{value}` is `{hrp}`, not an npub")]
    Nip19NotNpub { value: String, hrp: String },

    /// A NIP-19 value decoded to the wrong number of bytes.
    #[error("nip19: `{value}` decoded to {actual} bytes, not 32")]
    Nip19WrongLength { value: String, actual: usize },

    /// A NIP-19 hex pubkey was not hexadecimal.
    #[error("nip19: `{value}` is not hexadecimal: {source}")]
    Nip19NotHex {
        value: String,
        #[source]
        source: hex::FromHexError,
    },

    /// The `npub` human-readable part could not be built.
    #[error("nip19: npub prefix: {source}")]
    Nip19Prefix {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// The `npub` value could not be encoded.
    #[error("nip19: npub encode: {source}")]
    Nip19Encode {
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    /// An invite code resolved to zero remaining uses.
    #[error("remainingUses must be a positive integer")]
    InviteRemainingUsesNotPositive,

    /// The entropy source failed.
    #[error("entropy: {error}")]
    Entropy { error: getrandom::Error },

    /// A recorded draw had a different length than requested.
    #[error("recorded draw is {actual} bytes, {requested} were requested")]
    RecordedDrawLength { actual: usize, requested: usize },

    /// The recording ran out of draws.
    #[error("the recording has no draw left")]
    NoRecordedDraw,

    /// A NIP-77 `NEG-OPEN` frame could not be serialized.
    #[error("neg-open frame: {message}")]
    NegOpenEncoding { message: String },
}

/// Why a NIP-03 OpenTimestamps proof was rejected. Each variant is one NIP-03 rejection class,
/// and its `Display` is the capture's verbatim wire reason (`src/utils/nip03.ts`), because the
/// kind-1040 strategy puts it in the event's `OK` frame after `invalid: `.
#[derive(Debug, Error)]
pub enum OtsError {
    /// The proof was empty.
    #[error("empty ots file")]
    EmptyFile,

    /// The proof exceeded the size ceiling.
    #[error("ots file exceeds {max_bytes} bytes")]
    FileTooLarge { max_bytes: usize },

    /// The proof did not begin with the OpenTimestamps magic header.
    #[error("invalid ots magic header")]
    InvalidMagicHeader,

    /// The proof named a file format version this relay does not support.
    #[error("unsupported ots version {version}")]
    UnsupportedVersion { version: u64 },

    /// Bytes remained after the proof's root timestamp.
    #[error("trailing bytes after ots proof ({remaining} left)")]
    TrailingBytes { remaining: usize },

    /// The proof ended before the reader had the bytes it needed.
    #[error("unexpected end of input (need {count} bytes, have {remaining})")]
    UnexpectedEndOfInput { count: usize, remaining: usize },

    /// A varuint continued past the longest LEB128 encoding a `u64` can hold.
    #[error("varint overflow")]
    VarintOverflow,

    /// A varuint decoded past the capture's safe integer range.
    #[error("varint exceeds safe integer range")]
    VarintExceedsSafeInteger,

    /// A length-prefixed byte string declared more bytes than the ceiling allows.
    #[error("varbytes length {length} exceeds maximum {max}")]
    VarbytesTooLong { length: u64, max: usize },

    /// The proof's header named an op tag that is not a file hash op.
    #[error("unsupported file hash op 0x{op:02x}")]
    UnsupportedFileHashOp { op: u8 },

    /// A commitment-tree operation byte is not one of the defined ops.
    #[error("unknown op tag 0x{op:02x}")]
    UnknownOpTag { op: u8 },

    /// The commitment tree nested deeper than the recursion cap.
    #[error("timestamp tree too deep (>{max_depth})")]
    TimestampTreeTooDeep { max_depth: usize },

    /// The kind-1040 event had no content to validate.
    #[error("content is empty; expected base64-encoded ots file")]
    EmptyContent,

    /// The kind-1040 content was not valid base64.
    #[error("content is not valid base64")]
    InvalidBase64,

    /// The base64 content decoded to bytes that failed the `.ots` parser.
    #[error("invalid ots proof: {reason}")]
    InvalidProof { reason: Box<OtsError> },

    /// The proof hashed the timestamped file with an op other than sha256.
    #[error("ots proof must use sha256 file hash op (got {file_hash_op})")]
    UnsupportedHashOp { file_hash_op: &'static str },

    /// The proof's digest is not the attested event's id.
    #[error("ots proof digest does not match the referenced event id")]
    DigestMismatch,

    /// The proof carries no Bitcoin block-header attestation.
    #[error("ots proof must contain at least one bitcoin attestation")]
    MissingBitcoinAttestation,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_payloads_render_the_capture_strings_byte_for_byte() {
        assert_eq!(
            CoreError::Fetch(FetchError::BodyTooLarge { max_bytes: 4096 }).to_string(),
            "response body exceeds 4096 bytes"
        );
        assert_eq!(
            CoreError::Fetch(FetchError::TooManyRedirects).to_string(),
            "too many redirects"
        );
        assert_eq!(
            CoreError::Fetch(FetchError::UnsafeRedirect {
                target: "https://localhost/x".to_owned(),
            })
            .to_string(),
            "refused redirect to unsafe target: https://localhost/x"
        );
        assert_eq!(
            CoreError::InvalidEvent(EventError::Schema(SchemaViolation::InvalidTimestamp))
                .to_string(),
            "invalid event: Invalid timestamp"
        );
        assert_eq!(
            CoreError::InvalidNegentropyStorage(NegentropyStorageError::BadTimestamp {
                created_at: -1,
            })
            .to_string(),
            "invalid negentropy storage: bad timestamp for added item: -1"
        );
        assert_eq!(
            CoreError::Ots(OtsError::InvalidMagicHeader).to_string(),
            "invalid ots magic header"
        );
        assert_eq!(
            CoreError::Ots(OtsError::EmptyFile).to_string(),
            "empty ots file"
        );
        assert_eq!(
            CoreError::Ots(OtsError::FileTooLarge { max_bytes: 16384 }).to_string(),
            "ots file exceeds 16384 bytes"
        );
        assert_eq!(
            CoreError::Ots(OtsError::InvalidProof {
                reason: Box::new(OtsError::InvalidMagicHeader),
            })
            .to_string(),
            "invalid ots proof: invalid ots magic header"
        );
    }
}
