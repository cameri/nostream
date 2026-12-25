//! Key and value codecs for the LMDB store: the format byte, the fixed event header, the
//! big-endian key layout, timestamp truncation and the hex/tag ranges the event queries seek
//! with. `docs/rewrite/decisions/0011-lmdb-backend.md` records why each shape was chosen.

use std::ops::Bound;

use chrono::{DateTime, Utc};
use nostream_core::{EventId, Kind, Pubkey};

use crate::error::StorageError;

/// The first byte of every value in every database (ADR 0003 revisit trigger 6): a row
/// written by a later field set cannot be decoded as this one.
pub(crate) const ROW_FORMAT_VERSION: u8 = 1;

/// The format version new `peering_payments` values carry.
///
/// Settlement history (`settled_invoice_ids`) was added after the first peering-payment rows
/// were written. Keeping those new values on version 1 would let an older writer decode the
/// JSON (ignoring the unknown field) and save a replacement without the history. Version 2
/// makes the older decoder refuse the value before it can save, while this decoder still reads
/// the version-1 rows written before history existed.
pub(crate) const PEERING_PAYMENT_ROW_FORMAT_VERSION: u8 = 2;

/// The fixed event header before the JSON body: flags, `created_at`, `kind`, `expires_at`,
/// `pubkey` and one reserved byte, so a live test reads at most 55 bytes of a value.
pub(crate) const EVENT_HEADER_LEN: usize = 54;

/// The header's "this row is soft-deleted" bit.
const FLAG_DELETED: u8 = 1;

/// The header's "no expiry" sentinel: `expires_at` is a fixed `i64` slot.
const NO_EXPIRY: i64 = i64::MIN;

/// The number of bytes a `created_at ‖ event_id` key appends after the timestamp.
const EVENT_ID_LEN: usize = 32;

/// The width of the field a hex criterion is compared over: an id or a pubkey is 32 bytes.
pub(crate) const HEX_FIELD_LEN: usize = 32;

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
const MAX_KEY_LEN: usize = 511;

/// An invalid stored value, naming the database it was read from.
pub(crate) fn invalid(table: &'static str, message: String) -> StorageError {
    StorageError::InvalidRow {
        table,
        column: "value",
        value: message,
    }
}

pub(crate) use crate::keys::{i32_key, micros};

/// An `i64` ordered by its bytes: the sign bit is flipped so a negative value sorts before
/// zero rather than after every positive one.
pub(crate) fn i64_key(value: i64) -> [u8; 8] {
    ((value as u64) ^ (1 << 63)).to_be_bytes()
}

/// The inverse of [`i64_key`].
pub(crate) fn i64_from_key(bytes: &[u8]) -> Result<i64, StorageError> {
    let raw = u64::from_be_bytes(fixed::<8>("events", bytes)?);
    Ok((raw ^ (1 << 63)) as i64)
}

/// The inverse of [`i32_key`]. The arithmetic lives in `crate::keys` with the forward one; the
/// error is this module's, so the message an operator sees is unchanged.
pub(crate) fn i32_from_key(bytes: &[u8]) -> Result<i32, StorageError> {
    crate::keys::i32_from_key(bytes)
        .ok_or_else(|| invalid("events", format!("4 bytes expected, {} found", bytes.len())))
}

fn fixed<const N: usize>(table: &'static str, bytes: &[u8]) -> Result<[u8; N], StorageError> {
    bytes
        .try_into()
        .map_err(|_| invalid(table, format!("{N} bytes expected, {} found", bytes.len())))
}

/// One event value's fixed header, decoded without touching the JSON body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EventHeader {
    pub deleted: bool,
    pub created_at: i64,
    pub kind: i32,
    pub expires_at: Option<i64>,
    pub pubkey: Pubkey,
}

/// Encodes the fixed header of an event value.
pub(crate) fn header_bytes(header: &EventHeader) -> [u8; EVENT_HEADER_LEN] {
    let mut bytes = [0u8; EVENT_HEADER_LEN];
    if header.deleted {
        bytes[0] = FLAG_DELETED;
    }
    bytes[1..9].copy_from_slice(&header.created_at.to_be_bytes());
    bytes[9..13].copy_from_slice(&header.kind.to_be_bytes());
    bytes[13..21].copy_from_slice(&header.expires_at.unwrap_or(NO_EXPIRY).to_be_bytes());
    bytes[21..53].copy_from_slice(header.pubkey.as_bytes());
    // bytes[53] is reserved and written as zero.
    bytes
}

/// Checks the format byte and returns the value's body (the version byte and header gone).
pub(crate) fn body<'a>(table: &'static str, value: &'a [u8]) -> Result<&'a [u8], StorageError> {
    check_version(table, value)?;
    let start = 1 + EVENT_HEADER_LEN;
    value
        .get(start..)
        .filter(|body| !body.is_empty())
        .ok_or_else(|| {
            invalid(
                table,
                format!("the header is truncated at {} bytes", value.len()),
            )
        })
}

/// The 32-byte event id an index key or a database value carries.
pub(crate) fn event_id_from(bytes: &[u8]) -> Result<EventId, StorageError> {
    Ok(EventId::from_byte_array(fixed::<32>("events", bytes)?))
}

/// The 32-byte pubkey an index key carries.
pub(crate) fn pubkey_from(bytes: &[u8]) -> Result<Pubkey, StorageError> {
    Ok(Pubkey::from_byte_array(fixed::<32>("events", bytes)?))
}

/// One key range as the borrowed pair heed's `range` accepts. An empty bound is
/// [`Bound::Unbounded`]: LMDB answers `MDB_BAD_VALSIZE` for a zero-length seek key, and the
/// created-at path uses the empty bound to mean "from the first key".
pub(crate) fn bounds<'a>(lower: &'a [u8], upper: &'a [u8]) -> (Bound<&'a [u8]>, Bound<&'a [u8]>) {
    let start = if lower.is_empty() {
        Bound::Unbounded
    } else {
        Bound::Included(lower)
    };
    let end = if upper.is_empty() {
        Bound::Unbounded
    } else {
        Bound::Included(upper)
    };
    (start, end)
}

/// One key range that resumes after `after`, exclusive, when a previous batch stopped there.
pub(crate) fn resume_bounds<'a>(
    after: Option<&'a [u8]>,
    lower: &'a [u8],
    upper: &'a [u8],
) -> (Bound<&'a [u8]>, Bound<&'a [u8]>) {
    let (start, end) = bounds(lower, upper);
    let start = match after {
        Some(after) => Bound::Excluded(after),
        None => start,
    };
    (start, end)
}

/// Decodes an event value's fixed header, without its JSON body.
pub(crate) fn event_header(table: &'static str, value: &[u8]) -> Result<EventHeader, StorageError> {
    check_version(table, value)?;
    let end = 1 + EVENT_HEADER_LEN;
    let header = value.get(1..end).ok_or_else(|| {
        invalid(
            table,
            format!("the header is truncated at {} bytes", value.len()),
        )
    })?;
    let expires_at = i64::from_be_bytes(fixed::<8>(table, &header[13..21])?);
    Ok(EventHeader {
        deleted: header[0] & FLAG_DELETED != 0,
        created_at: i64::from_be_bytes(fixed::<8>(table, &header[1..9])?),
        kind: i32::from_be_bytes(fixed::<4>(table, &header[9..13])?),
        expires_at: (expires_at != NO_EXPIRY).then_some(expires_at),
        pubkey: Pubkey::from_byte_array(fixed::<32>(table, &header[21..53])?),
    })
}

/// Rejects a value written by a different row format, and one too short to carry a version.
pub(crate) fn check_version(table: &'static str, value: &[u8]) -> Result<(), StorageError> {
    check_versions(table, value, &[ROW_FORMAT_VERSION])
}

/// [`check_version`] for a row type whose decoder still reads earlier format versions.
pub(crate) fn check_versions(
    table: &'static str,
    value: &[u8],
    accepted: &[u8],
) -> Result<(), StorageError> {
    match value.split_first() {
        Some((version, _)) if accepted.contains(version) => Ok(()),
        Some((version, _)) => Err(invalid(
            table,
            format!("unsupported format version {version}"),
        )),
        None => Err(invalid(table, "the value is empty".to_owned())),
    }
}

/// Refuses a value a `text` column cannot hold.
///
/// PostgreSQL's `text` cannot store `0x00`, and this module's key separator is the same byte, so
/// one check serves a key component and a row's own text column: both backends reject the same
/// value rather than truncating it.
pub(crate) fn refuse_nul(
    table: &'static str,
    column: &'static str,
    value: &str,
) -> Result<(), StorageError> {
    if value.contains('\0') {
        return Err(StorageError::InvalidRow {
            table,
            column,
            value: value.to_owned(),
        });
    }
    Ok(())
}

/// A text component of a composite key, terminated so the next component reads unambiguously.
///
/// The terminator is what every key *reader* in this module splits on, so the rule lives here
/// with the writers: a component that carries `0x00` cannot be read back, and the value is
/// refused by [`refuse_nul`] rather than truncated.
pub(crate) fn text_part(
    value: &str,
    table: &'static str,
    column: &'static str,
) -> Result<Vec<u8>, StorageError> {
    refuse_nul(table, column, value)?;
    let mut bytes = Vec::with_capacity(value.len() + 1);
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    Ok(bytes)
}

/// The text a composite key's component carries, refusing bytes a `text` column could not hold.
pub(crate) fn text_from<'a>(bytes: &'a [u8], table: &'static str) -> Result<&'a str, StorageError> {
    std::str::from_utf8(bytes).map_err(|_| StorageError::InvalidRow {
        table,
        column: "key",
        value: "not utf-8".to_owned(),
    })
}

/// A `created_at`-style timestamp component of a tail index key, in the microseconds every
/// PostgreSQL `timestamp` column carries.
pub(crate) fn stamp_key(value: DateTime<Utc>) -> [u8; 8] {
    i64_key(value.timestamp_micros())
}

/// `created_at ‖ event_id`.
pub(crate) fn created_at_key(created_at: i64, event_id: &EventId) -> Vec<u8> {
    let mut key = Vec::with_capacity(8 + EVENT_ID_LEN);
    key.extend_from_slice(&i64_key(created_at));
    key.extend_from_slice(event_id.as_bytes());
    key
}

/// `expires_at ‖ event_id` and `deleted_at ‖ event_id`, which have the same shape as a
/// `created_at` key.
pub(crate) fn time_key(value: i64, event_id: &EventId) -> Vec<u8> {
    created_at_key(value, event_id)
}

/// `pubkey ‖ kind ‖ created_at ‖ event_id`.
pub(crate) fn author_key(
    pubkey: &Pubkey,
    kind: i32,
    created_at: i64,
    event_id: &EventId,
) -> Vec<u8> {
    let mut key = Vec::with_capacity(32 + 4 + 8 + EVENT_ID_LEN);
    key.extend_from_slice(pubkey.as_bytes());
    key.extend_from_slice(&i32_key(kind));
    key.extend_from_slice(&i64_key(created_at));
    key.extend_from_slice(event_id.as_bytes());
    key
}

/// The tag a deduplication key's string element is written behind: its own bytes.
const DEDUP_STRING: u8 = 0;

/// The tag any other deduplication element is written behind: its `serde_json` text.
const DEDUP_JSON: u8 = 1;

/// `pubkey ‖ kind ‖ (tag u8 ‖ len u16 ‖ bytes)*`, one element per deduplication value: a string
/// as its own bytes, and anything else as its `serde_json` text behind a different tag.
///
/// The length prefixes are what keep the key bounded by the value rather than by its JSON
/// escaping — a quote byte is one key byte, not two — and a key past [`MAX_KEY_LEN`] is refused
/// here, naming the column, before LMDB can reject the write. For the same `d` value this key
/// is four bytes shorter than the `tags` key, so the tag index is the one that refuses first.
// shortcut: a non-string element is written as its `serde_json` text, so `1` and `1.0` differ
// where `jsonb` would not; upgrade when a caller can pass a hand-built JSON number, which
// today's two callers cannot (spec Assumption 11).
pub(crate) fn replaceable_key(
    pubkey: &Pubkey,
    kind: i32,
    deduplication: &[serde_json::Value],
) -> Result<Vec<u8>, StorageError> {
    fn invalid(value: String) -> StorageError {
        StorageError::InvalidRow {
            table: "events",
            column: "event_deduplication",
            value,
        }
    }
    fn length(len: usize) -> Result<u16, StorageError> {
        u16::try_from(len)
            .map_err(|_| invalid("a deduplication element is 65536 bytes or longer".to_owned()))
    }

    let mut key = Vec::with_capacity(32 + 4 + deduplication.len() * 3);
    key.extend_from_slice(pubkey.as_bytes());
    key.extend_from_slice(&i32_key(kind));
    for value in deduplication {
        match value {
            serde_json::Value::String(text) => {
                key.push(DEDUP_STRING);
                key.extend_from_slice(&length(text.len())?.to_be_bytes());
                key.extend_from_slice(text.as_bytes());
            }
            other => {
                let json = serde_json::to_vec(other).map_err(|error| invalid(error.to_string()))?;
                key.push(DEDUP_JSON);
                key.extend_from_slice(&length(json.len())?.to_be_bytes());
                key.extend_from_slice(&json);
            }
        }
    }
    if key.len() > MAX_KEY_LEN {
        return Err(invalid(format!(
            "the deduplication key is {} bytes, more than the {MAX_KEY_LEN} a key may hold",
            key.len()
        )));
    }
    Ok(key)
}

/// `tag_name ‖ 0x00 ‖ tag_value ‖ 0x00 ‖ created_at ‖ event_id`.
///
/// A name or value carrying `0x00` is unrepresentable in the capture's `text` columns and would
/// make the separator ambiguous; [`text_part`] owns that refusal, so both components get it.
pub(crate) fn tag_key(
    name: &str,
    value: &str,
    created_at: i64,
    event_id: &EventId,
) -> Result<Vec<u8>, StorageError> {
    let mut key = text_part(name, "event_tags", "tag_name")?;
    key.extend_from_slice(&text_part(value, "event_tags", "tag_value")?);
    key.extend_from_slice(&i64_key(created_at));
    key.extend_from_slice(event_id.as_bytes());
    Ok(key)
}

/// The tag value a [`tag_key`] carries: the bytes between its two `0x00` separators.
///
/// A query that walked the `tags` index has already been told the value by the key, so it does
/// not have to decode the event's body to check the criterion that selected the row.
pub(crate) fn tag_value(key: &[u8]) -> Result<&str, StorageError> {
    let Some(name_end) = key.iter().position(|byte| *byte == 0) else {
        return Err(invalid("tags", "a key without a name separator".to_owned()));
    };
    let rest = &key[name_end + 1..];
    let Some(value_end) = rest.iter().position(|byte| *byte == 0) else {
        return Err(invalid(
            "tags",
            "a key without a value separator".to_owned(),
        ));
    };
    text_from(&rest[..value_end], "tags")
}

/// The tag rows the capture's trigger writes: one per element whose name is exactly one
/// character and whose value is present and non-empty, and never beyond the second element.
pub(crate) fn tag_entries(record: &crate::repositories::EventRecord) -> Vec<(&str, &str)> {
    let mut entries = Vec::new();
    for tag in &record.event.tags {
        let (Some(name), Some(value)) = (tag.first(), tag.get(1)) else {
            continue;
        };
        if name.chars().count() == 1 && !value.is_empty() {
            entries.push((name.as_str(), value.as_str()));
        }
    }
    entries
}

/// Whether the capture's conflict-target predicate covers a kind: its replaceable and its
/// parameterized-replaceable kinds, which `records::replacement_key` gates the same way.
pub(crate) fn replaceable_kind(kind: i32) -> bool {
    let Ok(kind) = u64::try_from(kind) else {
        return false;
    };
    let kind = Kind(kind);
    kind.is_replaceable() || kind.is_parameterized_replaceable()
}

/// Whether `bytes` starts with `prefix`, compared one nibble at a time with the same digit
/// mapping [`hex_bytes`] gives the range that selected the row, so a criterion means the same
/// thing to the matcher as to the index it was sought in.
pub(crate) fn hex_matches(bytes: &[u8], prefix: &str) -> bool {
    if prefix.len() > bytes.len() * 2 {
        return false;
    }
    prefix.bytes().enumerate().all(|(index, character)| {
        let byte = bytes[index / 2];
        let nibble = if index % 2 == 0 {
            byte >> 4
        } else {
            byte & 0x0f
        };
        nibble == hex_digit(character)
    })
}

/// Hex to bytes, mapping an invalid digit to zero exactly as the SQL composer does.
pub(crate) fn hex_bytes(value: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(value.len() / 2);
    let digits = value.as_bytes();
    let mut index = 0;
    while index + 1 < digits.len() {
        bytes.push((hex_digit(digits[index]) << 4) | hex_digit(digits[index + 1]));
        index += 2;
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

/// The inclusive key ranges one hex criterion family covers, over a 32-byte id or pubkey.
///
/// A 64-character criterion is one equality range; an even prefix compares its bytes; an odd
/// one compares the bytes of the nibble range `0` to `f`, as `sql.rs` composes it. Both bounds
/// are widened to [`HEX_FIELD_LEN`] bytes, so a prefix is compared against its own field and
/// nothing a key carries after it; `suffix` is the number of bytes the index key carries after
/// the field.
pub(crate) fn hex_ranges(criteria: &[String], suffix: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut ranges = Vec::with_capacity(criteria.len());
    for criterion in criteria {
        let (mut lower, mut upper) = match criterion.len() % 2 {
            1 => (
                hex_bytes(&format!("{criterion}0")),
                hex_bytes(&format!("{criterion}f")),
            ),
            _ => {
                let prefix = hex_bytes(criterion);
                (prefix.clone(), prefix)
            }
        };
        if lower.len() < HEX_FIELD_LEN {
            lower.resize(HEX_FIELD_LEN, 0x00);
        }
        if upper.len() < HEX_FIELD_LEN {
            upper.resize(HEX_FIELD_LEN, 0xff);
        }
        upper.extend(std::iter::repeat_n(0xff, suffix));
        ranges.push((lower, upper));
    }
    disjoint(ranges)
}

/// The ranges no key is selected by more than once.
///
/// Two criteria can select the same keys — `ab` and `abcd` nest, a digit the [range
/// builder](hex_ranges) maps to zero does the same, and a repeated kind composes the same author
/// range twice — and a walk that reads one key twice would count an event twice. Dropping a
/// range another already covers keeps every range a set of keys it alone selects.
pub(crate) fn disjoint(mut ranges: Vec<(Vec<u8>, Vec<u8>)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    ranges.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| right.1.cmp(&left.1)));
    let mut kept: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(ranges.len());
    for range in ranges {
        let covered = kept
            .last()
            .is_some_and(|last| last.0 <= range.0 && range.1 <= last.1);
        if !covered {
            kept.push(range);
        }
    }
    kept
}

/// One inclusive key range a plan seeks, with the tag criterion that built it.
///
/// A `tags` walk can reach one row more than once — two criteria, or two values of one `#g`
/// prefix — so a count past its id cap asks the criterion which keys of the row came earlier in
/// the walk. The criterion travels with the range it built, so the pairing cannot drift.
pub(crate) struct KeyRange<'a> {
    /// The criterion this range was built from, and the family's criteria before it in the
    /// search order. `None` for a range another index built.
    pub(crate) tag: Option<(&'a [String], &'a str)>,
    pub(crate) low: Vec<u8>,
    pub(crate) high: Vec<u8>,
}

impl<'a> KeyRange<'a> {
    /// A range another index built: no tag criterion answers for the keys in it.
    pub(crate) fn plain((low, high): (Vec<u8>, Vec<u8>)) -> Self {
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
pub(crate) fn tag_ranges<'a>(name: &str, criteria: &'a [String]) -> Vec<KeyRange<'a>> {
    let is_geohash = name == "g";
    let mut ranges = Vec::with_capacity(criteria.len());
    for (index, criterion) in criteria.iter().enumerate() {
        let mut head = Vec::with_capacity(name.len() + 1 + criterion.len());
        head.extend_from_slice(name.as_bytes());
        head.push(0);
        let (lower, upper) = match criterion.strip_suffix('*').filter(|_| is_geohash) {
            Some(prefix) => {
                head.extend_from_slice(prefix.as_bytes());
                if head.len() > MAX_KEY_LEN {
                    continue;
                }
                let mut upper = head.clone();
                upper.resize(MAX_KEY_LEN, 0xff);
                (head, upper)
            }
            None => {
                head.extend_from_slice(criterion.as_bytes());
                head.push(0);
                let mut upper = head.clone();
                upper.extend(std::iter::repeat_n(0xff, 8 + EVENT_ID_LEN));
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
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn id(byte: u8) -> EventId {
        EventId::from_byte_array([byte; 32])
    }

    #[test]
    fn a_timestamp_key_sorts_numerically() {
        let low = created_at_key(-5, &id(1));
        let zero = created_at_key(0, &id(1));
        let high = created_at_key(1_700_000_000, &id(1));
        assert!(low < zero);
        assert!(zero < high);
        assert_eq!(i64_from_key(&high[..8]).unwrap(), 1_700_000_000);
        assert_eq!(i64_from_key(&low[..8]).unwrap(), -5);
    }

    #[test]
    fn a_kind_key_sorts_numerically() {
        assert!(i32_key(-1) < i32_key(0));
        assert!(i32_key(0) < i32_key(1));
        assert_eq!(i32_from_key(&i32_key(30_023)).unwrap(), 30_023);
    }

    #[test]
    fn an_even_prefix_is_one_range_and_an_odd_one_is_one_nibble_range() {
        let ranges = hex_ranges(&["abcd".to_owned(), "abef".to_owned()], 40);
        assert_eq!(ranges.len(), 2, "two disjoint criteria seek two ranges");
        let mut low = vec![0xab, 0xcd];
        low.resize(HEX_FIELD_LEN, 0x00);
        let mut high = vec![0xab, 0xcd];
        high.resize(HEX_FIELD_LEN, 0xff);
        high.extend(std::iter::repeat_n(0xff, 40));
        assert_eq!(ranges[0].0, low);
        assert_eq!(
            ranges[0].1, high,
            "the upper bound widens to the field, so a longer key under the prefix is in range"
        );
        assert_eq!(ranges[1].0[..2], [0xab, 0xef]);

        let odd = hex_ranges(&["abcde".to_owned()], 40);
        assert_eq!(odd[0].0[..3], [0xab, 0xcd, 0xe0]);
        assert_eq!(odd[0].1, {
            let mut high = vec![0xab, 0xcd, 0xef];
            high.resize(HEX_FIELD_LEN, 0xff);
            high.extend(std::iter::repeat_n(0xff, 40));
            high
        });
    }

    #[test]
    fn a_criterion_another_range_covers_seeks_no_range_of_its_own() {
        // `abcd` selects every key `abcde` does, so a walk that read both would visit those
        // keys twice and count them twice.
        let nested = hex_ranges(&["abcd".to_owned(), "abcde".to_owned()], 40);
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].0[..2], [0xab, 0xcd]);

        // Two criteria that decode to the same bytes are one range too.
        let duplicate = hex_ranges(&["zz".to_owned(), "z0".to_owned()], 0);
        assert_eq!(duplicate.len(), 1, "both criteria map to the zero digit");
    }

    #[test]
    fn a_tag_key_names_the_value_that_selected_it() {
        let key = tag_key("t", "perfprobe", 1_700_000_000, &id(9)).unwrap();
        assert_eq!(tag_value(&key).unwrap(), "perfprobe");
        // A value shorter than the key's tail is still read up to its own separator.
        let key = tag_key("t", "a", 0, &id(1)).unwrap();
        assert_eq!(tag_value(&key).unwrap(), "a");
        assert!(tag_value(b"t").is_err());
        assert!(tag_value(b"t\0a").is_err());
    }

    #[test]
    fn a_criterion_too_long_for_a_key_seeks_nothing() {
        // A key carrying it could not be written, so no stored row can match it; seeking it
        // would fail the read with LMDB's key-length error instead of answering it.
        let long = "x".repeat(MAX_KEY_LEN);
        assert!(tag_ranges("t", std::slice::from_ref(&long)).is_empty());
        let short = "x".repeat(64);
        assert_eq!(tag_ranges("t", std::slice::from_ref(&short)).len(), 1);
    }

    #[test]
    fn a_geohash_criterion_is_a_prefix_range_and_another_tag_is_exact() {
        let criteria = vec!["u4pru*".to_owned()];
        let geohash = tag_ranges("g", &criteria);
        assert_eq!(geohash[0].low, b"g\0u4pru".to_vec());
        let exact = tag_ranges("e", &criteria);
        assert_eq!(exact[0].low, b"e\0u4pru*\0".to_vec());
    }

    #[test]
    fn a_tag_range_carries_the_criterion_that_built_it() {
        // A criterion too long to seek builds no range, but it still precedes the criteria
        // after it, so a count asks it too — it matches nothing the store holds.
        let criteria = vec!["x".repeat(MAX_KEY_LEN), "a".to_owned(), "b".to_owned()];
        let ranges = tag_ranges("t", &criteria);
        assert_eq!(ranges.len(), 2, "the oversized criterion seeks nothing");
        assert_eq!(ranges[0].tag, Some((&criteria[..1], "a")));
        assert_eq!(ranges[1].tag, Some((&criteria[..2], "b")));
    }

    #[test]
    fn a_long_geohash_prefix_still_seeks_the_values_it_names() {
        // The prefix's own key fits; padding it with a fixed 64 bytes would not, and dropping
        // the range would miss every value the prefix names.
        let prefix = "u".repeat(447);
        let criteria = vec![format!("{prefix}*")];
        let ranges = tag_ranges("g", &criteria);
        assert_eq!(ranges.len(), 1, "the prefix names a range");
        let (lower, upper) = (&ranges[0].low, &ranges[0].high);
        assert_eq!(upper.len(), MAX_KEY_LEN, "the upper bound is a legal key");
        let mut expected = b"g\0".to_vec();
        expected.extend_from_slice(prefix.as_bytes());
        assert_eq!(lower, &expected);

        // The key of a stored value that is exactly the prefix: the separator, the timestamp
        // and the id follow it, and the whole key is 490 bytes.
        let mut stored = lower.clone();
        stored.extend_from_slice(&[0; 1 + 8 + EVENT_ID_LEN]);
        assert!(stored.len() <= MAX_KEY_LEN, "such an event can be stored");
        assert!(stored.as_slice() >= lower.as_slice());
        assert!(
            stored.as_slice() <= upper.as_slice(),
            "and the range selects it"
        );
    }

    #[test]
    fn a_nanosecond_instant_is_truncated_to_microseconds() {
        let instant = DateTime::<Utc>::from_timestamp_nanos(1_700_000_000_123_456_789);
        let truncated = micros(instant);
        assert_eq!(truncated.timestamp_micros(), 1_700_000_000_123_456);
        assert_eq!(
            truncated.timestamp_subsec_nanos(),
            123_456_000,
            "the sub-microsecond digits are dropped, as a PostgreSQL timestamp drops them (V38)"
        );
    }

    #[test]
    fn the_header_round_trips_without_its_body() {
        let header = EventHeader {
            deleted: true,
            created_at: 1_700_000_000,
            kind: 30_023,
            expires_at: Some(2_000_000_000),
            pubkey: Pubkey::from_byte_array([7; 32]),
        };
        let mut value = vec![ROW_FORMAT_VERSION];
        value.extend_from_slice(&header_bytes(&header));
        assert_eq!(event_header("events", &value).unwrap(), header);
    }

    #[test]
    fn an_unsupported_format_version_names_the_version() {
        let error = check_version("events", &[2, 0]).expect_err("version 2");
        match error {
            StorageError::InvalidRow { value, .. } => {
                assert_eq!(value, "unsupported format version 2");
            }
            other => panic!("expected InvalidRow, got {other:?}"),
        }
    }

    #[test]
    fn a_truncated_header_is_an_invalid_row() {
        let error = event_header("events", &[ROW_FORMAT_VERSION, 0]).expect_err("truncated");
        assert!(matches!(error, StorageError::InvalidRow { .. }));
    }

    #[test]
    fn a_tag_name_or_value_carrying_a_separator_is_rejected() {
        let error = tag_key("e", "a\0b", 0, &id(1)).expect_err("a separator in the value");
        assert!(matches!(
            error,
            StorageError::InvalidRow {
                column: "tag_value",
                ..
            }
        ));
        let error = tag_key("e\0", "ab", 0, &id(1)).expect_err("a separator in the name");
        assert!(matches!(
            error,
            StorageError::InvalidRow {
                column: "tag_name",
                ..
            }
        ));
    }

    #[test]
    fn only_the_trigger_s_tag_shape_is_indexed() {
        use nostream_core::Event;

        let event: Event = serde_json::from_value(serde_json::json!({
            "id": "0d684e8ec2431de586aa3cafbee2f6d308d19b28805e53deabcac3220e9136a5",
            "pubkey": "f43c1f9bff677b8f27b602725ea0ad51af221344f69a6b352a74991a4479bac3",
            "created_at": 1660407625i64,
            "kind": 1,
            "tags": [["e", "x", "y"], ["", "x"], ["e", ""], ["ab", "c"], ["p", "q"]],
            "content": "",
            "sig": "ab".repeat(64)
        }))
        .expect("a wire event");
        let record = crate::repositories::EventRecord::from_event(&event);
        assert_eq!(tag_entries(&record), vec![("e", "x"), ("p", "q")]);
    }

    #[test]
    fn the_replaceable_kind_set_matches_the_conflict_target() {
        for kind in [0, 3, 41, 10_000, 19_999, 30_000, 39_999] {
            assert!(replaceable_kind(kind), "{kind} is replaceable");
        }
        for kind in [1, 2, 4, 9_999, 20_000, 29_999, 40_000] {
            assert!(!replaceable_kind(kind), "{kind} is not replaceable");
        }
    }

    #[test]
    fn a_hex_prefix_compares_the_nibbles_the_range_builder_sought() {
        assert!(hex_matches(&[0xab, 0xcd], "abcd"));
        assert!(hex_matches(&[0xab, 0xcd], "abc"));
        assert!(
            hex_matches(&[0xab, 0xcd], "ABC"),
            "an uppercase digit names the same nibble the range was built from"
        );
        assert!(
            hex_matches(&[0x0a], "z"),
            "an invalid digit maps to zero, as the capture's decode does"
        );
        assert!(!hex_matches(&[0xab, 0xcd], "abce"));
        assert!(!hex_matches(&[0xab, 0xcd], "abcdef"));
    }

    #[test]
    fn a_deduplication_value_is_not_inflated_by_json_escaping() {
        let pubkey = Pubkey::from_byte_array([5; 32]);
        // 235 quote bytes are 470 bytes of JSON text once escaped; the key must not grow with
        // the escapes, or a value Postgres and the tag index both keep is refused.
        let value = "\"".repeat(235);
        let key = replaceable_key(&pubkey, 30_023, &[serde_json::Value::String(value.clone())])
            .expect("the pointer");
        assert!(
            key.len() <= MAX_KEY_LEN,
            "the key is {} bytes for a {}-byte value",
            key.len(),
            value.len()
        );
    }

    #[test]
    fn a_deduplication_value_past_the_key_bound_is_refused() {
        let pubkey = Pubkey::from_byte_array([5; 32]);
        let longest = "x".repeat(MAX_KEY_LEN - 39);
        assert!(
            replaceable_key(&pubkey, 30_023, &[serde_json::Value::String(longest)]).is_ok(),
            "the longest value a pointer key holds is stored"
        );
        let too_long = "x".repeat(MAX_KEY_LEN - 39 + 1);
        let error = replaceable_key(&pubkey, 30_023, &[serde_json::Value::String(too_long)])
            .expect_err("one byte past the bound");
        assert!(matches!(
            error,
            StorageError::InvalidRow {
                column: "event_deduplication",
                ..
            }
        ));
    }

    #[test]
    fn the_replaceable_key_never_refuses_a_value_the_tag_key_accepts() {
        let pubkey = Pubkey::from_byte_array([5; 32]);
        let value = "x".repeat(MAX_KEY_LEN - 43 + 1);
        assert!(
            tag_key("d", &value, 0, &id(1)).expect("the tag key").len() > MAX_KEY_LEN,
            "the tag key is the tighter bound for the same value"
        );
        assert!(replaceable_key(&pubkey, 30_023, &[serde_json::Value::String(value)]).is_ok());
    }

    #[test]
    fn a_deduplication_string_and_a_number_of_the_same_text_do_not_collide() {
        let pubkey = Pubkey::from_byte_array([5; 32]);
        let string = replaceable_key(
            &pubkey,
            30_023,
            &[serde_json::Value::String("1".to_owned())],
        )
        .expect("a string element");
        let number = replaceable_key(&pubkey, 30_023, &[serde_json::Value::from(1)])
            .expect("a number element");
        assert_ne!(string, number);
    }

    #[test]
    fn a_value_a_text_column_cannot_hold_is_refused() {
        // PostgreSQL's `text` cannot store `0x00`, so the check refuses it wherever a writer meets
        // the value: a key component here, a row's own text column in the delivery log.
        for value in ["a\0b", "\0", "ab\0"] {
            let error = text_part(value, "delivery_log_by_outbox", "outbox_id")
                .expect_err("a NUL in a key component");
            assert!(matches!(
                error,
                StorageError::InvalidRow {
                    table: "delivery_log_by_outbox",
                    column: "outbox_id",
                    ..
                }
            ));
            let error = refuse_nul("notification_delivery_log", "target_id", value)
                .expect_err("a NUL in a text column");
            assert!(matches!(
                error,
                StorageError::InvalidRow {
                    table: "notification_delivery_log",
                    column: "target_id",
                    ..
                }
            ));
        }
        assert_eq!(
            text_part(
                "https://example.test",
                "delivery_log_by_outbox",
                "outbox_id"
            )
            .unwrap(),
            b"https://example.test\0".to_vec()
        );
        refuse_nul(
            "notification_delivery_log",
            "target_id",
            "https://example.test",
        )
        .expect("a target a text column can hold");
    }
}
