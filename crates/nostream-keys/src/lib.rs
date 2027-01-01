//! Storage keys, index ranges, fixed event headers and indexed filter predicates.
//!
//! [`filter`] ports the indexed clauses of `isEventMatchingFilter` from `src/utils/event.ts`
//! and the geohash wildcard helpers from `src/utils/filter.ts` at the TypeScript capture
//! (`242a3001`). `nostream-core` handles wire types, validation, generic tag selection and
//! in-memory NIP-50 search.
//!
//! `nostream-storage` converts Nostr public keys and kinds to `[u8; 32]` and `i32`.
//! For replaceable keys it passes strings verbatim as [`DedupPart::Text`] and
//! serializes other values with `serde_json` before passing them as [`DedupPart::Json`].
//! This keeps the codecs dependency-free so Kani checks the same code the relay uses.

use std::fmt;

pub mod filter;

#[cfg(kani)]
mod proofs;

/// The fixed event header before the JSON body: flags, `created_at`, `kind`, `expires_at`,
/// `pubkey` and one reserved byte, so a live test reads at most 55 bytes of a value.
pub const EVENT_HEADER_LEN: usize = 54;

/// The header's "this row is soft-deleted" bit.
const FLAG_DELETED: u8 = 1;

/// The header's "no expiry" sentinel: `expires_at` is a fixed `i64` slot.
const NO_EXPIRY: i64 = i64::MIN;

/// The number of bytes a `created_at ‖ event_id` key appends after the timestamp.
pub const EVENT_ID_LEN: usize = 32;

/// The width of the field a hex criterion is compared over: an id or a pubkey is 32 bytes.
pub const HEX_FIELD_LEN: usize = 32;

/// LMDB's maximum key length (`MDB_MAXKEYSIZE`, the default this environment is opened with).
///
/// It bounds every key this module builds. The `tags` key carries the tag value verbatim, so a
/// value longer than the room the key has left cannot be indexed and its event is refused at
/// the write: that is the one place this backend rejects a row Postgres would keep, and ADR
/// 0011 records it as a divergence. The `replaceable` key is the other variable-length key; its
/// components are length-prefixed ([`replaceable_key`]), which leaves it four bytes of room the
/// `tags` key does not have for the same value, so it refuses nothing the tag index keeps.
///
/// shortcut: the tag index carries the value verbatim in the key, so a value of 469 bytes or
/// more (with a one-byte tag name) cannot be indexed and its event is refused; upgrade when such
/// an event has to be stored, which needs the value hashed into the key plus a second lookup,
/// or a larger `max_key_size` at the open.
pub const MAX_KEY_LEN: usize = 511;

/// An `i32` ordered by its bytes, with the sign bit flipped so a negative value sorts before
/// zero rather than after every positive one.
pub fn i32_key(value: i32) -> [u8; 4] {
    ((value as u32) ^ (1 << 31)).to_be_bytes()
}

/// The inverse of [`i32_key`], and `None` when the bytes are not four long.
pub fn i32_from_key(bytes: &[u8]) -> Option<i32> {
    let raw = u32::from_be_bytes(bytes.try_into().ok()?);
    Some((raw ^ (1 << 31)) as i32)
}

/// An `i64` ordered by its bytes: the sign bit is flipped so a negative value sorts before
/// zero rather than after every positive one.
pub fn i64_key(value: i64) -> [u8; 8] {
    ((value as u64) ^ (1 << 63)).to_be_bytes()
}

/// The inverse of [`i64_key`].
pub fn i64_from_key(bytes: &[u8]) -> Option<i64> {
    let raw = u64::from_be_bytes(bytes.try_into().ok()?);
    Some((raw ^ (1 << 63)) as i64)
}

/// One event value's fixed header, decoded without touching the JSON body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventHeader {
    pub deleted: bool,
    pub created_at: i64,
    pub kind: i32,
    /// The v1 wire format reserves i64::MIN for None.
    pub expires_at: Option<i64>,
    pub pubkey: [u8; 32],
}

/// Encodes the fixed header of an event value.
pub fn header_bytes(header: &EventHeader) -> [u8; EVENT_HEADER_LEN] {
    let mut bytes = [0u8; EVENT_HEADER_LEN];
    if header.deleted {
        bytes[0] = FLAG_DELETED;
    }
    bytes[1..9].copy_from_slice(&header.created_at.to_be_bytes());
    bytes[9..13].copy_from_slice(&header.kind.to_be_bytes());
    bytes[13..21].copy_from_slice(&header.expires_at.unwrap_or(NO_EXPIRY).to_be_bytes());
    bytes[21..53].copy_from_slice(&header.pubkey);
    // bytes[53] is reserved and written as zero.
    bytes
}

/// Decode the bytes after the row version. Ignore the reserved byte and any JSON body.
pub fn event_header(bytes: &[u8]) -> Option<EventHeader> {
    let header = bytes.first_chunk::<EVENT_HEADER_LEN>()?;
    let expires_at = i64::from_be_bytes(header[13..21].try_into().ok()?);
    Some(EventHeader {
        deleted: header[0] & FLAG_DELETED != 0,
        created_at: i64::from_be_bytes(header[1..9].try_into().ok()?),
        kind: i32::from_be_bytes(header[9..13].try_into().ok()?),
        expires_at: (expires_at != NO_EXPIRY).then_some(expires_at),
        pubkey: header[21..53].try_into().ok()?,
    })
}

/// Key encoding failures. Implement the error traits directly to keep the crate dependency-free.
#[derive(Debug, PartialEq, Eq)]
pub enum KeysError {
    InteriorNul,
    ElementTooLong,
    KeyTooLong(usize),
}

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InteriorNul => f.write_str("a text key component contains a NUL byte"),
            Self::ElementTooLong => f.write_str("a deduplication element is 65536 bytes or longer"),
            Self::KeyTooLong(len) => write!(
                f,
                "the deduplication key is {len} bytes, more than the {MAX_KEY_LEN} a key may hold"
            ),
        }
    }
}

impl std::error::Error for KeysError {}

/// A NUL byte would end a text component early.
pub fn refuse_nul(value: &[u8]) -> Result<(), KeysError> {
    if value.contains(&0) {
        return Err(KeysError::InteriorNul);
    }
    Ok(())
}

/// A text component of a composite key, including its separator.
pub fn text_part(value: &[u8]) -> Result<Vec<u8>, KeysError> {
    refuse_nul(value)?;
    let mut bytes = Vec::with_capacity(value.len() + 1);
    bytes.extend_from_slice(value);
    bytes.push(0);
    Ok(bytes)
}

/// Non-string values arrive as their serialized JSON bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupPart<'a> {
    Text(&'a str),
    Json(&'a [u8]),
}

/// `pubkey ‖ kind ‖ (tag u8 ‖ len u16 ‖ bytes)*`. The tag distinguishes text from JSON,
/// and the length preserves element boundaries even when the payload contains NULs.
pub fn replaceable_key(
    pubkey: [u8; 32],
    kind: i32,
    parts: &[DedupPart<'_>],
) -> Result<Vec<u8>, KeysError> {
    let mut key = Vec::with_capacity(32 + 4 + parts.len() * 3);
    key.extend_from_slice(&pubkey);
    key.extend_from_slice(&i32_key(kind));
    for part in parts {
        let (tag, bytes) = match *part {
            DedupPart::Text(text) => (0, text.as_bytes()),
            DedupPart::Json(json) => (1, json),
        };
        let len = u16::try_from(bytes.len()).map_err(|_| KeysError::ElementTooLong)?;
        key.push(tag);
        key.extend_from_slice(&len.to_be_bytes());
        key.extend_from_slice(bytes);
    }
    if key.len() > MAX_KEY_LEN {
        return Err(KeysError::KeyTooLong(key.len()));
    }
    Ok(key)
}

/// Whether `bytes` starts with `prefix`, compared one nibble at a time with the same digit
/// mapping [`hex_bytes`] gives the range that selected the row, so a criterion means the same
/// thing to the matcher as to the index it was sought in.
pub fn hex_matches(bytes: &[u8], prefix: &str) -> bool {
    hex_matches_by(bytes, prefix.as_bytes(), |digit, nibble| {
        hex_digit(digit) == nibble
    })
}

fn hex_matches_by(bytes: &[u8], prefix: &[u8], matches: impl Fn(u8, u8) -> bool) -> bool {
    if prefix.len() > bytes.len() * 2 {
        return false;
    }
    prefix
        .iter()
        .copied()
        .enumerate()
        .all(|(index, character)| {
            let byte = bytes[index / 2];
            let nibble = if index % 2 == 0 {
                byte >> 4
            } else {
                byte & 0x0f
            };
            matches(character, nibble)
        })
}

/// Hex to bytes, mapping an invalid digit to zero exactly as the SQL composer does.
pub fn hex_bytes(value: impl AsRef<[u8]>) -> Vec<u8> {
    let digits = value.as_ref();
    let mut bytes = Vec::with_capacity(digits.len() / 2);
    for pair in digits.as_chunks::<2>().0 {
        bytes.push((hex_digit(pair[0]) << 4) | hex_digit(pair[1]));
    }
    bytes
}

fn hex_digit(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        b'A'..=b'F' => digit - b'A' + 10,
        _ => 0,
    }
}

/// An out-of-range kind has no index key. Clamping would select a different event.
pub fn stored_kind(kind: u64) -> Option<i32> {
    i32::try_from(kind).ok()
}

/// Inclusive bounds for the created_at ‖ event_id index.
pub fn created_at_range(since: Option<i64>, until: Option<i64>) -> (Vec<u8>, Vec<u8>) {
    let lower = match since {
        Some(since) => i64_key(since).to_vec(),
        None => Vec::new(),
    };
    let upper = match until {
        Some(until) => {
            let mut upper = i64_key(until).to_vec();
            upper.extend([0xff; EVENT_ID_LEN]);
            upper
        }
        None => vec![0xff; 64],
    };
    (lower, upper)
}

/// The inclusive key ranges one hex criterion family covers, over a 32-byte id or pubkey.
///
/// A 64-character criterion is one equality range; an even prefix compares its bytes; an odd
/// one compares the bytes of the nibble range `0` to `f`, as `sql.rs` composes it. Both bounds
/// are widened to [`HEX_FIELD_LEN`] bytes, so a prefix is compared against its own field and
/// nothing a key carries after it; `suffix` is the number of bytes the index key carries after
/// the field.
pub fn hex_ranges(criteria: &[String], suffix: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
    disjoint(
        criteria
            .iter()
            .map(|s| hex_range(s.as_bytes(), suffix))
            .collect(),
    )
}

fn hex_range(criterion: &[u8], suffix: usize) -> (Vec<u8>, Vec<u8>) {
    let mut lower = hex_bytes(criterion);
    let mut upper = lower.clone();
    if criterion.len() % 2 == 1 {
        let high = hex_digit(criterion[criterion.len() - 1]) << 4;
        lower.push(high);
        upper.push(high | 0x0f);
    }
    let padding = HEX_FIELD_LEN.saturating_sub(lower.len());
    lower.extend_from_slice(&[0; HEX_FIELD_LEN][..padding]);
    upper.extend_from_slice(&[0xff; HEX_FIELD_LEN][..padding]);
    upper.extend(std::iter::repeat_n(0xff, suffix));
    (lower, upper)
}

/// Coalesce overlapping inclusive ranges so a count sees each key just once.
/// Prefixes normally nest, but two intervals may also overlap at one endpoint.
pub fn disjoint(mut ranges: Vec<(Vec<u8>, Vec<u8>)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    ranges.sort_by(|left, right| left.0.cmp(&right.0));
    let mut kept: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(ranges.len());
    for (low, high) in ranges {
        if let Some((_, end)) = kept.last_mut()
            && low <= *end
        {
            if high > *end {
                *end = high;
            }
        } else {
            kept.push((low, high));
        }
    }
    kept
}

/// One inclusive key range a plan seeks, with the tag criterion that built it.
///
/// A `tags` walk can reach one row more than once — two criteria, or two values of one `#g`
/// prefix — so a count past its id cap asks the criterion which keys of the row came earlier in
/// the walk. The criterion travels with the range it built, so the pairing cannot drift.
pub struct KeyRange<'a> {
    /// The criterion this range was built from, and the family's criteria before it in the
    /// search order. `None` for a range another index built.
    pub tag: Option<(&'a [String], &'a str)>,
    pub low: Vec<u8>,
    pub high: Vec<u8>,
}

impl<'a> KeyRange<'a> {
    /// A range another index built: no tag criterion answers for the keys in it.
    pub fn plain((low, high): (Vec<u8>, Vec<u8>)) -> Self {
        Self {
            tag: None,
            low,
            high,
        }
    }
}

/// The inclusive key ranges one tag criterion covers, one range per criterion that fits a key
/// and in the criteria's order.
///
/// An exact value is the range from the value's own separator, and a `#g` prefix is the range
/// over every value that starts with the prefix, padded to the longest key the store can hold
/// so a prefix long enough to leave little room still covers its own values.
///
/// Each range carries the criterion that built it, preceded by the family's earlier criteria,
/// so a count can ask which keys of one row this walk has already reached.
///
/// A criterion whose lower bound does not fit [`MAX_KEY_LEN`] selects nothing: a key carrying
/// it could not be written, so seeking it would fail the read rather than answer it.
pub fn tag_ranges<'a>(name: &str, criteria: &'a [String]) -> Vec<KeyRange<'a>> {
    let is_geohash = name == "g";
    let mut ranges = Vec::with_capacity(criteria.len());
    for (index, criterion) in criteria.iter().enumerate() {
        // A separator in the criterion would let it match bytes of the timestamp.
        if refuse_nul(criterion.as_bytes()).is_err() {
            continue;
        }
        let mut head = Vec::with_capacity(name.len() + 1 + criterion.len());
        head.extend_from_slice(name.as_bytes());
        head.push(0);
        let (lower, upper) = match criterion.strip_suffix('*').filter(|_| is_geohash) {
            Some(prefix) => {
                head.extend_from_slice(prefix.as_bytes());
                if head.len() > MAX_KEY_LEN {
                    continue;
                }
                let mut upper = [0xff; MAX_KEY_LEN].to_vec();
                upper[..head.len()].copy_from_slice(&head);
                (head, upper)
            }
            None => {
                head.extend_from_slice(criterion.as_bytes());
                head.push(0);
                let mut upper = head.clone();
                upper.extend_from_slice(&[0xff; 8 + EVENT_ID_LEN]);
                (head, upper)
            }
        };
        if lower.len() <= MAX_KEY_LEN && upper.len() <= MAX_KEY_LEN {
            ranges.push(KeyRange {
                tag: Some((&criteria[..index], criterion)),
                low: lower,
                high: upper,
            });
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partially_overlapping_ranges_are_visited_once() {
        let ranges = vec![(vec![5], vec![8]), (vec![9], vec![9]), (vec![1], vec![6])];
        assert_eq!(
            disjoint(ranges),
            vec![(vec![1], vec![8]), (vec![9], vec![9])]
        );
    }

    #[test]
    fn a_bridge_joins_two_ranges_with_a_common_prefix() {
        let ranges = vec![
            (vec![1, 5], vec![1, 8]),
            (vec![1], vec![1, 2]),
            (vec![1, 2], vec![1, 5]),
        ];
        assert_eq!(disjoint(ranges), vec![(vec![1], vec![1, 8])]);
    }

    #[test]
    fn version_one_header_layout_is_stable() {
        let header = EventHeader {
            deleted: true,
            created_at: 0x0102_0304_0506_0708,
            kind: 0x0102_0304,
            expires_at: None,
            pubkey: [7; 32],
        };
        let mut bytes = [0; 54];
        bytes[..14].copy_from_slice(&[1, 1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 4, 0x80]);
        bytes[21..53].fill(7);
        assert_eq!(header_bytes(&header), bytes);
        assert_eq!(event_header(&bytes), Some(header));

        // In v1 the minimum i64 and a missing expiry have the same representation.
        let alias = EventHeader {
            expires_at: Some(i64::MIN),
            ..header
        };
        assert_eq!(header_bytes(&alias), bytes);
    }

    #[test]
    fn every_prefix_width_includes_the_id_and_excludes_its_neighbours() {
        let id = [0xab; HEX_FIELD_LEN];
        let hex = "ab".repeat(HEX_FIELD_LEN);
        for length in 1..=hex.len() {
            let criterion = &hex[..length];
            let ranges = hex_ranges(&[criterion.to_owned()], 0);
            assert_eq!(ranges.len(), 1);
            let (low, high) = &ranges[0];
            assert!(low.as_slice() <= id.as_slice() && id.as_slice() <= high.as_slice());
            assert!(filter::hex_prefix_matches(&id, criterion));
            let mut other = id;
            other[(length - 1) / 2] ^= if length % 2 == 1 { 0x10 } else { 1 };
            assert!(!hex_matches(&other, criterion));
            assert!(!filter::hex_prefix_matches(&other, criterion));
            assert!(other.as_slice() < low.as_slice() || other.as_slice() > high.as_slice());
        }
    }

    #[test]
    fn a_tag_query_cannot_cross_the_value_separator() {
        assert!(tag_ranges("t", &["a\0".to_owned()]).is_empty());
        assert!(tag_ranges("g", &["u\0*".to_owned()]).is_empty());
    }

    #[test]
    fn a_full_id_still_covers_the_last_index_suffix() {
        let ranges = hex_ranges(&["FF".repeat(32)], 40);
        assert_eq!(ranges, vec![(vec![0xff; 32], vec![0xff; 72])]);
    }

    #[test]
    fn trailing_space_distinguishes_addressable_events() -> Result<(), KeysError> {
        let key = |d: &str| replaceable_key([11; 32], 30_023, &[DedupPart::Text(d)]);
        assert_ne!(key("x")?, key("x ")?);
        Ok(())
    }

    #[test]
    fn replacement_lengths_include_every_frame() -> Result<(), KeysError> {
        use DedupPart::{Json, Text};
        use KeysError::{ElementTooLong, KeyTooLong};

        let encode = |parts: &[DedupPart<'_>]| replaceable_key([0; 32], 0, parts);
        let text = "x".repeat(65_536);
        let single = |len| encode(&[Text(&text[..len])]);
        assert_eq!(&single(255)?[36..39], &[0, 0, 255]);
        assert_eq!(&single(256)?[36..39], &[0, 1, 0]);
        assert_eq!(single(472)?.len(), 511);
        assert_eq!(single(473), Err(KeyTooLong(512)));
        assert_eq!(single(65_535), Err(KeyTooLong(65_535 + 39)));
        assert_eq!(single(65_536), Err(ElementTooLong));

        let pair = |len| encode(&[Text(&text[..len]), Json(b"1")]);
        assert_eq!(pair(468)?.len(), 511);
        assert_eq!(pair(469), Err(KeyTooLong(512)));
        assert_ne!(
            encode(&[Text("a"), Text("bc")])?,
            encode(&[Text("ab"), Text("c")])?
        );
        Ok(())
    }

    #[test]
    fn each_matching_id_is_visited_once() {
        let ranges = hex_ranges(&["abcd".into(), "bcde".into()], 0);
        for (prefix, hits) in [([0xab, 0xcd], 1), ([0xbc, 0xde], 1), ([0xbc, 0xdd], 0)] {
            let mut id = vec![0; 32];
            id[..2].copy_from_slice(&prefix);
            let visits = ranges.iter().filter(|(lo, hi)| lo <= &id && &id <= hi);
            assert_eq!(visits.count(), hits);
        }
        let nested = ["abcd0", "bcde", "abcd", "abcd"].map(String::from);
        assert_eq!(hex_ranges(&nested, 0), ranges);
        assert_eq!(ranges.len(), 2);
    }

    #[test]
    fn tag_ranges_cover_the_last_legal_key() {
        let criteria = ["u".repeat(469), "u".repeat(468), "u*".into()];
        let ranges = tag_ranges("g", &criteria);
        assert_eq!(ranges.len(), 2);
        let mut key = format!("g\0{}\0", criteria[1]).into_bytes();
        key.extend([0xff; 40]);
        assert_eq!(ranges[0].tag, Some((&criteria[..1], criteria[1].as_str())));
        assert_eq!(ranges[0].low, &key[..471]);
        assert_eq!(ranges[0].high, key);
        assert!(ranges[1].low <= key && key <= ranges[1].high);
        let oversized = format!("{}*", "u".repeat(510));
        assert!(tag_ranges("g", &[oversized]).is_empty());
    }

    #[test]
    fn a_star_is_literal_outside_geohashes() {
        let criteria = ["rust*".to_owned()];
        let ranges = tag_ranges("t", &criteria);
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].low, b"t\0rust*\0");
        assert!(ranges[0].high.as_slice() < b"t\0rusty\0".as_slice());
    }

    #[test]
    fn long_inputs_are_scanned_to_the_end() {
        let mut text = [b'x'; 468];
        text[466] = 0;
        assert_eq!(text_part(&text), Err(KeysError::InteriorNul));
        let odd = "aB".repeat(31) + "c";
        assert_eq!(hex_bytes(odd), [0xab; 31]);
    }
}
