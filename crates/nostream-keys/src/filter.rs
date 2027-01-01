//! Indexed clauses of `isEventMatchingFilter` (`src/utils/event.ts:39-107`) and the
//! NIP-12 geohash prefix and wildcard rules (`src/utils/filter.ts:12-20`).
//! Core handles the wire keys and search. The index only stores non-empty tag values.

/// Borrow the filter without converting its kind list or allocating a second copy.
#[derive(Default)]
pub struct Criteria<'a, K> {
    pub ids: Option<&'a [String]>,
    pub kinds: Option<&'a [K]>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub authors: Option<&'a [String]>,
}

impl<K: PartialEq> Criteria<'_, K> {
    /// Every family must match, but any one criterion in a family suffices.
    /// `queries` contains only generic tag names, without the leading '#'.
    pub fn matches<'a>(
        &self,
        id: &[u8; 32],
        kind: K,
        created_at: i64,
        author: &[u8; 32],
        tags: &[Vec<String>],
        mut queries: impl Iterator<Item = (&'a str, &'a [String])>,
    ) -> bool {
        self.ids
            .is_none_or(|ids| ids.iter().any(|s| hex_prefix_matches(id, s)))
            && self.kinds.is_none_or(|kinds| kinds.contains(&kind))
            && time_matches(self.since, self.until, created_at)
            && self
                .authors
                .is_none_or(|authors| authors.iter().any(|s| hex_prefix_matches(author, s)))
            && queries.all(|(name, criteria)| {
                tags.iter().any(|tag| {
                    matches!(tag.as_slice(), [key, value, ..] if key == name
                        && criteria.iter().any(|s| tag_matches(name == "g", s, value)))
                })
            })
    }
}

/// The event's hex representation is lowercase. Unlike SQL digit conversion,
/// an uppercase or malformed criterion cannot match it.
pub fn hex_prefix_matches(bytes: &[u8], prefix: impl AsRef<[u8]>) -> bool {
    super::hex_matches_by(bytes, prefix.as_ref(), |digit, nibble| {
        matches!(digit, b'0'..=b'9' | b'a'..=b'f') && super::hex_digit(digit) == nibble
    })
}

pub fn time_matches(since: Option<i64>, until: Option<i64>, created_at: i64) -> bool {
    since.is_none_or(|start| created_at >= start) && until.is_none_or(|end| created_at <= end)
}

/// Only a geohash treats a trailing star as a prefix.
pub fn tag_matches(is_geohash: bool, criterion: &str, value: &str) -> bool {
    match criterion.strip_suffix('*').filter(|_| is_geohash) {
        Some(prefix) => value.starts_with(prefix),
        None => value == criterion,
    }
}
