//! Run with `cargo kani -p nostream-keys`. Fixed-width fields are symbolic over
//! their full domain. Each variable-length proof states its bounds and a change
//! that should make it fail.

use super::*;

/// Four bytes plus the final comparison. Removing the sign flip breaks order at zero.
#[kani::proof]
#[kani::unwind(5)]
fn signed_32_order_and_inverse() {
    let (a, b): (i32, i32) = kani::any();
    assert_eq!(i32_key(a) < i32_key(b), a < b);
    assert_eq!(i32_from_key(&i32_key(a)), Some(a));
}

/// Eight bytes plus the final comparison. A little-endian key breaks ordering.
#[kani::proof]
#[kani::unwind(9)]
fn signed_64_order_and_inverse() {
    let (a, b): (i64, i64) = kani::any();
    assert_eq!(i64_key(a) < i64_key(b), a < b);
    assert_eq!(i64_from_key(&i64_key(a)), Some(a));
}

/// A version-one row reserves i64::MIN for no expiry. All representable headers
/// round-trip. Unwind the 32-byte pubkey comparison plus exit. Reading the creation
/// timestamp at the expiry offset breaks the round trip.
#[kani::proof]
#[kani::unwind(33)]
fn headers_round_trip() {
    let header = EventHeader {
        deleted: kani::any(),
        created_at: kani::any(),
        kind: kani::any(),
        expires_at: kani::any(),
        pubkey: kani::any(),
    };
    kani::assume(header.expires_at != Some(i64::MIN));
    let bytes = header_bytes(&header);
    assert_eq!(event_header(&bytes), Some(header));
    assert_eq!(bytes[53], 0);
}

/// All 54-byte inputs decode. Only bit zero carries the deleted flag, and the
/// reserved byte is ignored. Unwind 54 bytes plus exit. Reading flags as
/// `header[0] != 0` fails for a byte with just bit one set.
#[kani::proof]
#[kani::unwind(55)]
fn arbitrary_headers_decode() {
    let mut bytes: [u8; 54] = kani::any();
    let Some(header) = event_header(&bytes) else {
        unreachable!()
    };
    assert_ne!(header.expires_at, Some(i64::MIN));
    bytes[0] &= 1;
    bytes[53] = 0;
    assert_eq!(header_bytes(&header), bytes);
}

/// Every truncation, a complete header and up to two trailing body bytes.
/// Unwind 33 covers the pubkey comparison plus exit. Slicing unchecked
/// panics on short input, while requiring an exact length rejects a body.
#[kani::proof]
#[kani::unwind(33)]
fn event_header_bounds() {
    let bytes: [u8; EVENT_HEADER_LEN + 2] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let decoded = event_header(&bytes[..len]);
    assert_eq!(decoded.is_some(), len >= EVENT_HEADER_LEN);
    if len > EVENT_HEADER_LEN {
        assert_eq!(decoded, event_header(&bytes[..EVENT_HEADER_LEN]));
    }
}

/// Up to seven arbitrary bytes. Each iteration consumes one complete
/// pair, independently of earlier pairs. Unwind five covers three pairs
/// plus exit. Using `chunks(2)` instead reads past odd input.
#[kani::proof]
#[kani::unwind(5)]
fn odd_hex_input_is_safe() {
    let input: [u8; 7] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= input.len());
    let bytes = hex_bytes(&input[..len]);
    assert_eq!(bytes.len(), len / 2);
}

/// Up to four arbitrary bytes, including embedded NUL. Unwind five covers
/// all four bytes and the exit. Changing the separator to 1 breaks this
/// left inverse, which also proves that two accepted inputs cannot collide.
#[kani::proof]
#[kani::unwind(5)]
fn text_boundaries() {
    let bytes: [u8; 4] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    let raw = &bytes[..len];
    match text_part(raw) {
        Ok(part) => {
            assert!(!raw.contains(&0));
            assert_eq!(part.len(), len + 1);
            assert_eq!(&part[..len], raw);
            assert_eq!(part[len], 0);
        }
        Err(_) => {
            assert!(raw.contains(&0));
        }
    }
}

/// Recover the author, kind and both frames. The first part is text or
/// JSON, the second one or two arbitrary bytes. Recovering both payloads
/// and types rules out collisions, even for 1|23 versus 12|3.
fn check_parts(first: &str) {
    let pubkey: [u8; 32] = kani::any();
    let kind: i32 = kani::any();
    let bytes: [u8; 2] = kani::any();
    let second_len = 1 + usize::from(kani::any::<bool>());
    let json: bool = kani::any();
    let part = if json {
        DedupPart::Json(first.as_bytes())
    } else {
        DedupPart::Text(first)
    };
    let parts = [part, DedupPart::Json(&bytes[..second_len])];
    let Ok(key) = replaceable_key(pubkey, kind, &parts) else {
        unreachable!()
    };
    let i = usize::from(kani::any::<u8>()) % pubkey.len();
    assert_eq!(key[i], pubkey[i]);
    assert_eq!(i32_from_key(&key[32..36]), Some(kind));
    let first_len = first.len();
    assert_eq!(&key[36..39], &[u8::from(json), 0, first_len as u8]);
    assert_eq!(&key[39..39 + first_len], first.as_bytes());
    let tail = &key[39 + first_len..];
    assert_eq!(&tail[..3], &[1, 0, second_len as u8]);
    assert_eq!(&tail[3..], &bytes[..second_len]);
}

/// Unwind five covers both parts, three-byte headers and exit. Giving
/// both types the same marker breaks recovery.
#[kani::proof]
#[kani::unwind(5)]
fn replaceable_fields() {
    check_parts("1");
    check_parts("12");
}

/// Every UTF-8 d value of at most three bytes, including empty and trailing
/// spaces. Unwind five covers UTF-8 validation, payload comparison and exit.
/// Trimming "x " would give it the same key as "x".
#[kani::proof]
#[kani::unwind(5)]
fn addressable_key() {
    let bytes: [u8; 3] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= bytes.len());
    if let Ok(d) = std::str::from_utf8(&bytes[..len]) {
        let Ok(key) = replaceable_key([11; 32], 30_023, &[DedupPart::Text(d)]) else {
            unreachable!()
        };
        assert_eq!(key.len(), 39 + len);
        assert_eq!(&key[36..39], &[0, 0, len as u8]);
        assert_eq!(&key[39..], &bytes[..len]);
    }
}

/// A single frame costs 39 bytes. Unwind three covers its one iteration
/// and the two-byte length comparison plus exit. Replacing `>` by `>=` rejects the last legal key.
#[kani::proof]
#[kani::unwind(3)]
fn replaceable_limit() {
    let payload = [0; 473];
    let len: usize = kani::any();
    kani::assume(len <= payload.len());
    let result = replaceable_key([0; 32], 0, &[DedupPart::Json(&payload[..len])]);
    match result {
        Ok(key) => {
            assert_eq!(&key[37..39], &(len as u16).to_be_bytes());
            assert_eq!(key.len(), len + 39);
            assert!(key.len() <= 511);
        }
        Err(_) => {
            assert!(len + 39 > 511);
        }
    }
}

/// A symbolic 32-byte field plus an arbitrary 40-byte index suffix. Four
/// digits cover the even case, five the odd case. Unwind the 72-byte
/// comparison plus exit. A zero rather than f upper nibble drops matches.
#[kani::proof]
#[kani::unwind(73)]
fn hex_prefix_coverage() {
    let key: [u8; 72] = kani::any();
    let hex = b"0123456789abcdef";
    let prefix = [
        hex[(key[0] >> 4) as usize],
        hex[(key[0] & 15) as usize],
        hex[(key[1] >> 4) as usize],
        hex[(key[1] & 15) as usize],
        hex[(key[2] >> 4) as usize],
    ];
    let (low, high) = hex_range(&prefix[..4], 0);
    assert_eq!((low.len(), high.len()), (32, 32));
    assert_eq!(&low[..2], &key[..2]);
    assert_eq!(&high[..2], &key[..2]);
    assert!(low.as_slice() <= &key[..32] && &key[..32] <= high.as_slice());
    let (low, high) = hex_range(&prefix, 40);
    assert_eq!((low.len(), high.len()), (32, 72));
    assert_eq!(low[2], key[2] & 0xf0);
    assert_eq!(high[2], key[2] | 0x0f);
    assert!(low.as_slice() <= key.as_slice() && key.as_slice() <= high.as_slice());
}

/// Check both public ranges, including every byte after the prefix.
/// Unwind five covers two criteria, three compared bytes and exit.
/// Taking only the first criterion silently loses the second interval.
#[kani::proof]
#[kani::unwind(5)]
fn hex_family() {
    let ranges = hex_ranges(&["abcd1".to_owned(), "bcde".to_owned()], 0);
    let [(lo, hi), (second_lo, second_hi)] = ranges.as_slice() else {
        unreachable!()
    };
    assert_eq!(
        (lo.len(), hi.len(), second_lo.len(), second_hi.len()),
        (32, 32, 32, 32)
    );
    assert_eq!(&lo[..3], &[0xab, 0xcd, 0x10]);
    assert_eq!(&hi[..3], &[0xab, 0xcd, 0x1f]);
    assert_eq!(&second_lo[..2], &[0xbc, 0xde]);
    assert_eq!(&second_hi[..2], &[0xbc, 0xde]);
    let i: usize = kani::any();
    kani::assume(i < 32);
    if i >= 3 {
        assert_eq!((lo[i], hi[i]), (0, 255));
    }
    if i >= 2 {
        assert_eq!((second_lo[i], second_hi[i]), (0, 255));
    }
}

/// The next byte after a matching geohash prefix is a NUL or a UTF-8
/// byte less than ff. This covers every continuation, even the empty
/// one. The exact key has an arbitrary 40-byte tail. Unwind 47 covers
/// all 46 comparison bytes and exit. A short exact suffix or a literal
/// star on g loses matches.
#[kani::proof]
#[kani::unwind(47)]
fn tag_coverage() {
    let mut key: [u8; 46] = kani::any();
    key[..6].copy_from_slice(b"g\0u4x\0");
    let criteria = ["u4x".to_owned(), "u4*".to_owned()];
    let ranges = tag_ranges("g", &criteria);
    let [exact, prefix] = ranges.as_slice() else {
        unreachable!()
    };
    assert_eq!(exact.low.as_slice(), &key[..6]);
    assert_eq!(exact.high.len(), 46);
    assert!(exact.low.as_slice() <= key.as_slice() && key.as_slice() <= exact.high.as_slice());
    assert_eq!(prefix.low.as_slice(), &key[..4]);
    assert_eq!(prefix.high.len(), 511);
    let next: u8 = kani::any();
    kani::assume(next < 0xff);
    key[4] = next;
    assert!(prefix.low.as_slice() < &key[..5]);
    assert!(&key[..5] < &prefix.high[..5]);
}

/// A non-g tag always includes the literal star and the NUL separator.
/// Unwind seven covers the six-byte head plus exit. Dropping the name
/// check in tag_ranges would select a prefix here.
#[kani::proof]
#[kani::unwind(7)]
fn literal_star() {
    let criteria = ["u4*".to_owned()];
    let ranges = tag_ranges("t", &criteria);
    let [range] = ranges.as_slice() else {
        unreachable!()
    };
    assert_eq!(range.low.as_slice(), b"t\0u4*\0");
    assert_eq!(range.high.len(), 46);
    assert_eq!(&range.high[..6], b"t\0u4*\0");
    let i: usize = kani::any();
    kani::assume((6..46).contains(&i));
    assert_eq!(range.high[i], 0xff);
}

/// Three arbitrary inclusive intervals exercise nesting, duplicates, a
/// bridge and a disjoint third range. One-byte ranks model all relative
/// orders of the endpoints and probe. Unwind four covers the three ranges
/// plus exit. Dropping only contained ranges double counts a crossing.
#[kani::proof]
#[kani::unwind(4)]
fn interval_union() {
    let [a, b, c, d, e, f, point]: [u8; 7] = kani::any();
    kani::assume(a <= b && c <= d && e <= f);
    let key = |v| vec![v];
    let ranges = disjoint(vec![(key(a), key(b)), (key(c), key(d)), (key(e), key(f))]);

    let mut hits = 0;
    for (low, high) in &ranges {
        assert_eq!((low.len(), high.len()), (1, 1));
        assert!(low[0] <= high[0]);
        if low[0] <= point && point <= high[0] {
            hits += 1;
        }
    }
    assert_eq!(
        hits,
        i32::from((a..=b).contains(&point) || (c..=d).contains(&point) || (e..=f).contains(&point))
    );
}

/// Both four and five independent lowercase digits. Removing the odd
/// nibble admits keys with the wrong fifth digit. Unwind five plus exit.
#[kani::proof]
#[kani::unwind(6)]
fn hex_agreement() {
    let key: [u8; 32] = kani::any();
    let prefix: [u8; 5] = kani::any();
    for digit in prefix {
        kani::assume(matches!(digit, b'0'..=b'9' | b'a'..=b'f'));
    }
    let digits = &prefix[..if kani::any() { 4 } else { 5 }];
    let (low, high) = hex_range(digits, 0);
    assert_eq!((low.len(), high.len()), (32, 32));
    // Every byte after the third is unconstrained, even on a boundary tie.
    let i: usize = kani::any();
    kani::assume((3..32).contains(&i));
    assert_eq!((low[i], high[i]), (0, 255));
    assert_eq!(
        low[..3] <= key[..3] && key[..3] <= high[..3],
        filter::hex_prefix_matches(&key, digits)
    );
}

fn geohash_in_range(criteria: &[String], value: &str) -> bool {
    let mut key: [u8; 45] = kani::any();
    key[..5].copy_from_slice(&[b'g', 0, value.as_bytes()[0], value.as_bytes()[1], 0]);
    let ranges = tag_ranges("g", criteria);
    let [range] = ranges.as_slice() else {
        unreachable!()
    };
    range.low.as_slice() <= key.as_slice() && key.as_slice() <= range.high.as_slice()
}

/// Two geohash families (u4/u* or v5/v*) and any independent pair of
/// non-NUL ASCII bytes. Unwind the five-byte head plus exit. Forgetting
/// the wildcard drops "u5" for "u*".
#[kani::proof]
#[kani::unwind(6)]
fn tag_agreement() {
    let raw: [u8; 2] = kani::any();
    kani::assume(raw.is_ascii() && !raw.contains(&0));
    let Ok(value) = std::str::from_utf8(&raw) else {
        unreachable!()
    };
    let (literal, wildcard) = if kani::any() {
        ("u4", "u*")
    } else {
        ("v5", "v*")
    };
    let criteria = [literal.to_owned(), wildcard.to_owned()];
    let ranges = tag_ranges("g", &criteria);
    let [exact, prefix] = ranges.as_slice() else {
        unreachable!()
    };
    let head = [b'g', 0, raw[0], raw[1], 0];
    // Even on a tie, every timestamp and id fits under the upper bound.
    let i: usize = kani::any();
    kani::assume((5..45).contains(&i));
    assert_eq!((exact.high[i], prefix.high[i]), (255, 255));
    let exact_hit = exact.low.as_slice() <= head.as_slice() && head[..] <= exact.high[..5];
    let prefix_hit = prefix.low.as_slice() <= head.as_slice() && head[..] <= prefix.high[..5];
    assert_eq!(exact_hit, filter::tag_matches(true, &criteria[0], value));
    assert_eq!(prefix_hit, filter::tag_matches(true, &criteria[1], value));
}

/// Both endpoints are optional, inclusive and independent, even when
/// reversed. Unwind 40 bytes plus exit. Omitting the id suffix loses ties.
#[kani::proof]
#[kani::unwind(41)]
fn time_agreement() {
    let (since, until, time) = kani::any();
    let mut key = i64_key(time).to_vec();
    key.extend(kani::any::<[u8; 32]>());
    let (low, high) = created_at_range(since, until);
    assert_eq!(
        low <= key && key <= high,
        filter::time_matches(since, until, time)
    );
}

/// A stored event has a nonnegative i32 kind. Unwind four bytes plus
/// exit. Clamping a larger criterion to i32::MAX matches the wrong event.
#[kani::proof]
#[kani::unwind(5)]
fn kind_agreement() {
    let stored: i32 = kani::any();
    kani::assume(stored >= 0);
    let kinds = [kani::any::<u64>()];
    let filter = filter::Criteria {
        kinds: Some(&kinds),
        ..Default::default()
    };
    let indexed = stored_kind(kinds[0]).is_some_and(|k| i32_key(k) == i32_key(stored));
    assert_eq!(
        indexed,
        filter.matches(
            &[0; 32],
            stored as u64,
            0,
            &[0; 32],
            &[],
            std::iter::empty()
        )
    );
}

/// LMDB seeks one index and checks the remaining clauses on the row.
/// Each extra conjunct intersects the previous result with another
/// agreeing predicate, so the implication extends by induction. Using
/// OR for the tag instead of AND fails even with these two families.
/// Unwind the 45-byte tag key plus exit.
#[kani::proof]
#[kani::unwind(46)]
fn hex_and_tag_agree() {
    let id: [u8; 32] = kani::any();
    let ids = ["abcde".to_owned()];
    let filter = filter::Criteria {
        ids: Some(&ids),
        ..Default::default()
    };
    let values = ["u*".to_owned()];
    let value = if kani::any() { "u4" } else { "v5" };
    let tags = [vec!["g".to_owned(), value.to_owned()]];
    let queries = std::iter::once(("g", values.as_slice()));
    let (lo, hi) = hex_range(ids[0].as_bytes(), 0);
    let indexed = lo.as_slice() <= id.as_slice()
        && id.as_slice() <= hi.as_slice()
        && geohash_in_range(&values, value);
    assert_eq!(
        indexed,
        filter.matches(&id, 0u64, 0, &[0; 32], &tags, queries)
    );
}
