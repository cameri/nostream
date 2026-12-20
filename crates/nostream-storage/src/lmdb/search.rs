//! NIP-50 over the embedded store: the term index, the tokeniser both directions share, the
//! proximity rank, and the rebuild that gives a store written before this module existed its
//! index on its next open.
//!
//! The index is `events_by_term`, keyed `term ‖ 0x00 ‖ event_id` with an empty value, so one term's
//! postings are one byte range in id order. It is maintained on every write path, whether or not
//! the NIP-50 gate is on, because the gate is a read gate: a store written with the feature off
//! answers a search the moment it is turned on.
//!
//! The index narrows candidates; it never decides. A query term finds the postings its key
//! holds, and the row's own body answers whether the term is *the* token or merely shares the
//! key — two tokens that share their first [`SEARCH_TERM_MAX_LEN`] bytes are one key and two
//! verdicts. `docs/rewrite/decisions/0012-nip50-search-index.md` records the decisions (D1–D9):
//! the index's shape, the tokeniser, the candidate-then-body predicate, the ranker and its
//! divergence from `ts_rank`, the marker, the rebuild on open, the gate-off rules, the language
//! guard, and the per-store lock that serialises two opens' rebuilds. ADR 0011 keeps the store
//! these live in.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::Bound;

use heed::{Env, RoTxn, RwTxn};
use nostream_core::{EventId, Filter};

use super::encoding;
use super::events::Matcher;
use super::rows;
use super::{Databases, Gates};
use crate::error::StorageError;
use crate::repositories::EventRecord;

/// The name of the term index database: `term ‖ 0x00 ‖ event_id`, value empty, one posting per key.
pub const SEARCH_INDEX_DB: &str = "events_by_term";

/// The version of the index's contents, written into `meta` under [`SEARCH_INDEX_MARKER`] after
/// a rebuild. A store whose marker holds another value is rebuilt on the next open.
pub const SEARCH_INDEX_VERSION: u8 = 2;

/// The `meta` key that records [`SEARCH_INDEX_VERSION`].
pub const SEARCH_INDEX_MARKER: &[u8] = b"search-index-version";

/// The one text-search configuration this index reproduces: Postgres' `simple`, which has no
/// stemmer and no stop list, so a token is a token and `the` is an ordinary word.
pub(crate) const SEARCH_LANGUAGE: &str = "simple";

/// How many bytes of a term a key carries. A longer token is truncated on a `char` boundary, so
/// the index can only ever hold more candidates than the body accepts, never fewer.
pub(crate) const SEARCH_TERM_MAX_LEN: usize = 64;

/// How many rows one rebuild write transaction indexes.
pub(crate) const SEARCH_REINDEX_BATCH: usize = 1000;

/// The default `nip50.maxQueryLength` (`src/repositories/event-repository.ts:50-52`).
pub(crate) const DEFAULT_MAX_SEARCH_QUERY_LENGTH: u64 = 256;

/// The message a language the index cannot reproduce is refused with.
const LANGUAGE_REFUSAL: &str =
    "nip50.language must be the simple text-search configuration the lmdb store indexes with";

/// One term index key, as the write path composes it and the walk reads it.
///
/// The term is cut to [`SEARCH_TERM_MAX_LEN`] bytes on a `char` boundary and terminated by
/// `0x00`, so an exact-term range is a true equality range; the id tail keeps a term's postings
/// contiguous and in id order, which is what makes the range seekable and its order stable.
pub fn term_key(term: &str, id: &EventId) -> Vec<u8> {
    let bytes = term_bytes(term);
    let mut key = Vec::with_capacity(bytes.len() + 1 + 32);
    key.extend_from_slice(bytes);
    key.push(0);
    key.extend_from_slice(id.as_bytes());
    key
}

/// The bytes one term occupies in a key, cut to [`SEARCH_TERM_MAX_LEN`] on a `char` boundary.
fn term_bytes(term: &str) -> &[u8] {
    let mut end = 0;
    for (offset, character) in term.char_indices() {
        let next = offset + character.len_utf8();
        if next > SEARCH_TERM_MAX_LEN {
            break;
        }
        end = next;
    }
    &term.as_bytes()[..end]
}

/// The bounds of one term's postings: the term's bytes followed by `0x00`, then the same bytes
/// followed by `0x00` and the largest possible id. Because the term is terminated, the range is
/// an exact-term equality range: it covers every posting for this exact term prefix without
/// visiting longer tokens that merely share the prefix.
pub fn term_range(term: &str) -> (Vec<u8>, Vec<u8>) {
    let bytes = term_bytes(term);
    let mut low = Vec::with_capacity(bytes.len() + 1);
    low.extend_from_slice(bytes);
    low.push(0);
    let mut high = Vec::with_capacity(bytes.len() + 1 + 32);
    high.extend_from_slice(bytes);
    high.push(0);
    high.extend([0xff; 32]);
    (low, high)
}

/// The 32-byte id tail of an index key.
fn posting_id(key: &[u8]) -> Result<EventId, StorageError> {
    let Some(id) = key.len().checked_sub(32).and_then(|start| key.get(start..)) else {
        return Err(encoding::invalid(
            SEARCH_INDEX_DB,
            format!("a key of {} bytes", key.len()),
        ));
    };
    encoding::event_id_from(id)
}

/// Calls `visit(position, token)` for each lowercase alphanumeric token in `text`, in order.
///
/// One statement of the token rule shared by [`terms`] and [`SearchQuery::verdict`], so the
/// index and the body predicate cannot disagree on a token.
///
/// The ASCII fast path scans `&[u8]` directly and reuses `token_buf` without allocating per
/// token; tokens exceeding `max_token_bytes` still advance `position` (so proximity ranks stay
/// identical) without copying or matching. Non-ASCII inputs lowercase into the reusable
/// `lower_buf` so multi-character mappings like `İ` (`\u{130}` → `i` + combining dot) keep the
/// exact split behaviour.
fn for_each_token(
    text: &str,
    token_buf: &mut String,
    lower_buf: &mut String,
    max_token_bytes: Option<usize>,
    mut visit: impl FnMut(usize, &str),
) {
    if text.is_ascii() {
        let bytes = text.as_bytes();
        let mut position = 0usize;
        let mut start = None;
        for (index, byte) in bytes.iter().enumerate() {
            if byte.is_ascii_alphanumeric() {
                if start.is_none() {
                    start = Some(index);
                }
            } else if let Some(begin) = start.take() {
                let slice = &text[begin..index];
                if max_token_bytes.is_none_or(|cap| slice.len() <= cap) {
                    token_buf.clear();
                    token_buf.push_str(slice);
                    token_buf.make_ascii_lowercase();
                    visit(position, token_buf.as_str());
                }
                position += 1;
            }
        }
        if let Some(begin) = start {
            let slice = &text[begin..];
            if max_token_bytes.is_none_or(|cap| slice.len() <= cap) {
                token_buf.clear();
                token_buf.push_str(slice);
                token_buf.make_ascii_lowercase();
                visit(position, token_buf.as_str());
            }
        }
        return;
    }

    lower_buf.clear();
    lower_buf.reserve(text.len());
    if text.contains('Σ') {
        // Greek capital sigma has context-sensitive final-sigma mapping (`Σ` → `ς` vs `σ`) in
        // `str::to_lowercase`. Writing the rule into the reusable buffer keeps the whole-text
        // casing without the fresh `String` per body that `to_lowercase` would allocate
        // (#1557): a Σ is final when the character before it is cased and the one after it is
        // not. Characters adjacent to Σ decide it; `to_lowercase` also looks past case-ignorable
        // marks, which this scan does not — no text in the tree exercises that difference.
        let mut characters = text.chars().peekable();
        let mut preceded_by_cased = false;
        while let Some(character) = characters.next() {
            if character == 'Σ' {
                let followed_by_cased = characters.peek().is_some_and(|next| is_cased(*next));
                lower_buf.push(if preceded_by_cased && !followed_by_cased {
                    'ς'
                } else {
                    'σ'
                });
            } else {
                lower_buf.extend(character.to_lowercase());
            }
            preceded_by_cased = is_cased(character);
        }
    } else {
        for character in text.chars() {
            lower_buf.extend(character.to_lowercase());
        }
    }

    let mut position = 0usize;
    let mut start = None;
    for (offset, character) in lower_buf.char_indices() {
        if character.is_alphanumeric() {
            if start.is_none() {
                start = Some(offset);
            }
        } else if let Some(begin) = start.take() {
            let slice = &lower_buf[begin..offset];
            if max_token_bytes.is_none_or(|cap| slice.len() <= cap) {
                visit(position, slice);
            }
            position += 1;
        }
    }
    if let Some(begin) = start {
        let slice = &lower_buf[begin..];
        if max_token_bytes.is_none_or(|cap| slice.len() <= cap) {
            visit(position, slice);
        }
    }
}

/// Whether `character` is a cased letter for the Greek final-sigma rule: a letter that has
/// lowercase or uppercase case (the Unicode Cased set includes titlecase letters such as `ǅ`,
/// which are neither `is_lowercase` nor `is_uppercase` but do case-fold to `ǆ`).
fn is_cased(character: char) -> bool {
    character.is_lowercase()
        || character.is_uppercase()
        || character.is_alphabetic() && character.to_lowercase().ne(core::iter::once(character))
}

/// The tokens one text is searched by: the text lowercased by Unicode case mapping, then split
/// into maximal runs of [`char::is_alphanumeric`] characters, duplicates dropped.
///
/// One statement of the rule, called by the write path that indexes a body and the read path
/// that asks whether a row carries a query's terms, so the index cannot disagree with the
/// predicate about a token. There is no stemming and no stop list, which is `simple`.
pub fn terms(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    let mut token_buf = String::new();
    let mut lower_buf = String::new();
    for_each_token(text, &mut token_buf, &mut lower_buf, None, |_, token| {
        if !seen.contains(token) {
            let owned = token.to_owned();
            seen.insert(owned.clone());
            terms.push(owned);
        }
    });
    terms
}

/// The terms a filter's search resolves to, or why it cannot be answered.
///
/// `None` is "this filter is not a search": the gate is off, `search` is absent, or it trims to
/// nothing — the read then behaves as it does without the field, which is what Postgres does. An
/// empty list is a search that selects nothing: every token of a punctuation-only query was
/// dropped, which is the empty tsquery `plainto_tsquery` builds for it.
pub(crate) fn query_terms(
    filter: &Filter,
    gates: &Gates,
) -> Result<Option<Vec<String>>, StorageError> {
    if !gates.nip50 {
        return Ok(None);
    }
    let Some(search) = filter.search.as_deref() else {
        return Ok(None);
    };
    let query = search.trim();
    if query.is_empty() {
        return Ok(None);
    }
    if !gates.language_simple {
        return Err(StorageError::InvalidArgument {
            message: LANGUAGE_REFUSAL,
        });
    }
    let limit = usize::try_from(gates.max_query_length).unwrap_or(usize::MAX);
    let query: String = query.chars().take(limit).collect();
    Ok(Some(terms(&query)))
}

/// A prepared NIP-50 query whose term lookup map and scratch buffers live once per query so
/// candidate rows do not rebuild the map or allocate per body token.
pub struct SearchQuery {
    terms: Vec<String>,
    wanted: HashMap<String, usize>,
    max_term_bytes: usize,
    scratch: RefCell<SearchScratch>,
}

struct SearchScratch {
    hits: Vec<(usize, usize)>,
    counts: Vec<usize>,
    token_buf: String,
    lower_buf: String,
}

impl SearchQuery {
    /// Builds the term lookup map and pre-sizes the per-query scratch buffers once.
    pub fn new(terms: Vec<String>) -> Self {
        let max_term_bytes = terms.iter().map(String::len).max().unwrap_or(0);
        let term_count = terms.len();
        let wanted = terms
            .iter()
            .enumerate()
            .map(|(index, term)| (term.clone(), index))
            .collect();
        let scratch = SearchScratch {
            hits: Vec::with_capacity(term_count.max(16)),
            counts: vec![0usize; term_count],
            token_buf: String::with_capacity(max_term_bytes),
            lower_buf: String::new(),
        };
        Self {
            terms,
            wanted,
            max_term_bytes,
            scratch: RefCell::new(scratch),
        }
    }

    pub(crate) fn terms(&self) -> &[String] {
        &self.terms
    }

    /// The rank a body earns for this query's terms, or `None` when the body lacks one of them.
    ///
    /// The rank is the smallest window of consecutive tokens that contains every distinct term, so
    /// two adjacent terms rank 2 however far apart their characters are, and a term repeated in the
    /// body does not shorten a window the others stretch. Tokens are compared whole: the index may
    /// have proposed the row on a shared 64-byte prefix, and only the full tokens decide.
    pub fn verdict(&self, content: &str) -> Option<u32> {
        if self.terms.is_empty() {
            return None;
        }
        let mut scratch = self.scratch.borrow_mut();
        let SearchScratch {
            hits,
            counts,
            token_buf,
            lower_buf,
        } = &mut *scratch;
        hits.clear();
        counts.fill(0);

        for_each_token(
            content,
            token_buf,
            lower_buf,
            Some(self.max_term_bytes),
            |position, token| {
                if let Some(&index) = self.wanted.get(token) {
                    hits.push((position, index));
                }
            },
        );

        let mut covered = 0usize;
        let mut left = 0usize;
        let mut best: Option<usize> = None;
        for right in 0..hits.len() {
            let (position, term) = hits[right];
            counts[term] += 1;
            if counts[term] == 1 {
                covered += 1;
            }
            while covered == self.terms.len() {
                let (first, first_term) = hits[left];
                let span = position - first + 1;
                best = Some(best.map_or(span, |kept: usize| kept.min(span)));
                counts[first_term] -= 1;
                if counts[first_term] == 0 {
                    covered -= 1;
                }
                left += 1;
            }
        }
        best.map(|span| u32::try_from(span).unwrap_or(u32::MAX))
    }
}

/// Convenience helper for standalone calls that pass an ad-hoc term slice.
#[cfg(test)]
pub(crate) fn verdict(content: &str, terms: &[String]) -> Option<u32> {
    SearchQuery::new(terms.to_vec()).verdict(content)
}

/// Writes one row's postings: one key per distinct token of its content.
///
/// Returns how many keys it wrote, which only the rebuild reports.
pub(crate) fn index_event(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
) -> Result<usize, StorageError> {
    let id = record.event.id;
    let mut written = 0;
    for term in terms(&record.event.content) {
        databases
            .events_by_term
            .put(txn, &term_key(&term, &id), &[])?;
        written += 1;
    }
    Ok(written)
}

/// Removes one row's postings: the same keys [`index_event`] wrote for it.
pub(crate) fn remove_event(
    txn: &mut RwTxn<'_>,
    databases: &Databases,
    record: &EventRecord,
) -> Result<(), StorageError> {
    let id = record.event.id;
    for term in terms(&record.event.content) {
        databases
            .events_by_term
            .delete(txn, &term_key(&term, &id))?;
    }
    Ok(())
}

/// One row the search page keeps, ordered so a max-heap roots at the worst kept row: the largest
/// rank, then the largest id. Popping that root while the heap holds more than the limit leaves
/// the rank-best rows, and [`BinaryHeap::into_sorted_vec`] drains them in the order the page is
/// returned in.
#[derive(Clone, Copy)]
struct SearchKept {
    rank: u32,
    id: EventId,
    created_at: i64,
}

impl Ord for SearchKept {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank
            .cmp(&other.rank)
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for SearchKept {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SearchKept {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SearchKept {}

/// The page a searched filter returns: the rank-best `limit` rows, in `(rank, event_id)` order.
///
/// The page keeps its own heap because the index's key order is id order and rank order is not —
/// this is the one read whose order the page cannot take from the key it walked.
pub(crate) fn page(
    txn: &RoTxn<'_>,
    databases: &Databases,
    matcher: &Matcher<'_>,
    terms: &[String],
    limit: usize,
) -> Result<Vec<(i64, EventId)>, StorageError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut kept = BinaryHeap::new();
    walk(txn, databases, matcher, terms, |id, created_at, rank| {
        kept.push(SearchKept {
            rank,
            id,
            created_at,
        });
        while kept.len() > limit {
            kept.pop();
        }
        Ok(())
    })?;
    Ok(kept
        .into_sorted_vec()
        .into_iter()
        .map(|kept| (kept.created_at, kept.id))
        .collect())
}

/// Walks the postings of the first query term and hands every row the matcher accepts, with its
/// rank, to `keep`.
///
/// The first term's range is the candidate list because a term's postings are one contiguous
/// range in id order. The range is an exact equality range: a key is `term ‖ 0x00 ‖ event_id`,
/// so the bounds [`term_range`] builds admit only postings whose term equals the first term's
/// bytes (up to truncation). The walk also enforces term identity before other terms are probed
/// by exact key and before any body is decoded. The verdict is the row's own
/// (`Matcher::matches`): the walk narrows by equality and the body decides.
///
/// shortcut: the walk is bounded by the first query term's postings, not by the rarest term —
/// there are no statistics to choose one; upgrade when the benchmark rig can measure a corpus
/// and a stored document frequency, or an intersection of two ranges, is worth the second index.
pub(crate) fn walk<F>(
    txn: &RoTxn<'_>,
    databases: &Databases,
    matcher: &Matcher<'_>,
    terms: &[String],
    mut keep: F,
) -> Result<(), StorageError>
where
    F: FnMut(EventId, i64, u32) -> Result<(), StorageError>,
{
    let Some((first, others)) = terms.split_first() else {
        return Ok(());
    };
    let first_bytes = term_bytes(first);
    let (low, high) = term_range(first);
    let bounds = encoding::bounds(&low, &high);
    'postings: for entry in databases.events_by_term.range(txn, &bounds)? {
        let (key, _) = entry?;
        let id = posting_id(key)?;
        let term_len = key.len().saturating_sub(33);
        if key.get(..term_len) != Some(first_bytes) || key.get(term_len) != Some(&0) {
            continue;
        }
        for other in others {
            if databases
                .events_by_term
                .get(txn, &term_key(other, &id))?
                .is_none()
            {
                continue 'postings;
            }
        }
        let Some(verdict) = matcher.matches(txn, databases, &id)? else {
            continue;
        };
        let Some(rank) = verdict.rank else {
            continue;
        };
        keep(id, verdict.header.created_at, rank)?;
    }
    Ok(())
}

/// Rebuilds the index from the rows the store holds: clear, then index in
/// [`SEARCH_REINDEX_BATCH`]-row write transactions, then the marker.
///
/// The clear is what makes the rebuild a replacement rather than an extension — an add-only pass
/// would keep every key a previous tokeniser wrote, and the body verdict would mask the stale
/// postings forever. The marker is written after the last batch, so a rebuild interrupted part
/// way leaves no valid marker and the next open runs it again.
///
/// Each batch reads its keys inside the write transaction that indexes them, and the first of
/// those transactions is the one that clears. Writers do not take the rebuild lock (a second
/// handle in this process, or another process on the store), so a write can commit at any point
/// between two of the rebuild's transactions: one before the clear is in the rows the first batch
/// reads, and one after it has already written its own postings into the cleared index. Reading
/// the batch outside its transaction left a write between that read and the clear with its
/// postings swept and its row never read (#1111).
pub(crate) fn rebuild(env: &Env, databases: &Databases) -> Result<(), StorageError> {
    let started = std::time::Instant::now();
    let path = env.path();
    tracing::info!(
        path = %path.display(),
        "the lmdb search index is being rebuilt"
    );

    let mut after: Option<Vec<u8>> = None;
    let mut indexed = 0;
    let mut keys_written = 0;
    let mut cleared = false;
    loop {
        #[cfg(test)]
        if !cleared {
            probes::pause(path);
        }
        let mut transaction = env.write_txn()?;
        if !cleared {
            databases.events_by_term.clear(&mut transaction)?;
            cleared = true;
        }
        let keys = batch_keys(&transaction, databases, after.as_deref())?;
        let mut written = 0;
        for key in &keys {
            let id = posting_id(key)?;
            let Some(value) = databases.events.get(&transaction, id.as_bytes())? else {
                continue;
            };
            let record = rows::decode_event(value)?;
            written += index_event(&mut transaction, databases, &record)?;
        }
        transaction.commit()?;
        if keys.is_empty() {
            break;
        }
        #[cfg(test)]
        probes::batch(path, indexed + keys.len());
        #[cfg(test)]
        probes::put_keys(path, written);
        indexed += keys.len();
        keys_written += written;
        if keys.len() < SEARCH_REINDEX_BATCH {
            break;
        }
        after = keys.last().cloned();
    }

    let mut transaction = env.write_txn()?;
    databases.meta.put(
        &mut transaction,
        SEARCH_INDEX_MARKER,
        &[SEARCH_INDEX_VERSION],
    )?;
    transaction.commit()?;
    #[cfg(test)]
    probes::marker(path, indexed);

    tracing::info!(
        path = %path.display(),
        rows = indexed,
        keys = keys_written,
        elapsed_ms = started.elapsed().as_millis(),
        "the lmdb search index is rebuilt"
    );
    Ok(())
}

/// The next [`SEARCH_REINDEX_BATCH`] `created_at ‖ event_id` keys of the store, after `after`, as
/// the transaction that will index them sees the store.
fn batch_keys(
    transaction: &RoTxn<'_>,
    databases: &Databases,
    after: Option<&[u8]>,
) -> Result<Vec<Vec<u8>>, StorageError> {
    let start = match after {
        Some(after) => Bound::Excluded(after),
        None => Bound::Unbounded,
    };
    let mut keys = Vec::with_capacity(SEARCH_REINDEX_BATCH);
    for entry in databases
        .events_by_created_at
        .range(transaction, &(start, Bound::Unbounded))?
    {
        let (key, _) = entry?;
        keys.push(key.to_vec());
        if keys.len() == SEARCH_REINDEX_BATCH {
            break;
        }
    }
    Ok(keys)
}

/// The ordered record of a rebuild's commits, for the test that reads the order back. Process
/// wide and keyed by the store's canonical path, because the rebuild runs on the blocking pool's
/// thread and a sibling test rebuilds another store.
#[cfg(test)]
pub(crate) mod probes {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{LazyLock, Mutex};
    use std::time::Duration;

    /// One commit of a rebuild: a batch's, or the marker's.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Step {
        Batch,
        Marker,
    }

    #[derive(Debug, Default)]
    struct Records {
        events: Vec<(Step, usize)>,
        keys: usize,
    }

    static RECORDS: LazyLock<Mutex<HashMap<PathBuf, Records>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    fn with<R>(path: &Path, work: impl FnOnce(&mut Records) -> R) -> R {
        let mut records = RECORDS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        work(records.entry(path.to_path_buf()).or_default())
    }

    /// Drops what the store's path has recorded, so the next rebuild is read alone.
    pub(crate) fn reset(path: &Path) {
        with(path, |records| *records = Records::default());
    }

    /// The `(step, rows indexed so far)` list, in the order the commits happened.
    pub(crate) fn events(path: &Path) -> Vec<(Step, usize)> {
        with(path, |records| records.events.clone())
    }

    /// How many index keys the rebuilds at this path have written.
    pub(crate) fn keys(path: &Path) -> usize {
        with(path, |records| records.keys)
    }

    pub(super) fn batch(path: &Path, rows: usize) {
        with(path, |records| records.events.push((Step::Batch, rows)));
    }

    pub(super) fn marker(path: &Path, rows: usize) {
        with(path, |records| records.events.push((Step::Marker, rows)));
    }

    pub(super) fn put_keys(path: &Path, written: usize) {
        with(path, |records| records.keys += written);
    }

    /// The test's side of an armed pause: it learns the rebuild has stopped on `reached`, and lets
    /// it go on by sending on `release` (or by dropping it).
    ///
    /// Channels rather than barriers, so a test that fails part way can never leave the rebuild,
    /// or itself, waiting forever: the rebuild's wait ends when `release` is dropped, and the
    /// test's wait on `reached` takes a timeout.
    pub(crate) struct Pause {
        pub(crate) reached: Receiver<()>,
        pub(crate) release: Sender<()>,
    }

    /// The rebuild's side: it reports on the first and waits on the second.
    type Armed = (Sender<()>, Receiver<()>);

    static PAUSES: LazyLock<Mutex<HashMap<PathBuf, Armed>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    /// The longest an armed rebuild waits to be released, should the test neither send nor drop.
    const RELEASE_TIMEOUT: Duration = Duration::from_secs(30);

    /// Arms the next rebuild at `path` to stop before its first write transaction, and hands the
    /// test its side of the pause.
    pub(crate) fn arm_pause(path: &Path) -> Pause {
        let (reached_tx, reached) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        PAUSES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(path.to_path_buf(), (reached_tx, release_rx));
        Pause { reached, release }
    }

    /// Stops an armed rebuild until the test releases it. An unarmed path returns at once, and an
    /// armed one is disarmed by the rebuild that takes it.
    pub(super) fn pause(path: &Path) {
        let armed = PAUSES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(path);
        if let Some((reached, release)) = armed {
            // Either side may be gone already (a failed test); the rebuild goes on regardless.
            let _ = reached.send(());
            let _ = release.recv_timeout(RELEASE_TIMEOUT);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    use crate::LmdbBackend;
    use crate::lmdb::rendezvous;
    use crate::repositories::EventRepository;

    /// A store on a temporary directory, with the NIP-50 gate on.
    async fn backend() -> (tempfile::TempDir, LmdbBackend) {
        let directory = tempfile::tempdir().expect("tempdir");
        let backend = LmdbBackend::open(directory.path())
            .await
            .expect("the store opens");
        (directory, backend)
    }

    #[test]
    fn the_tokenizer_reduces_content_to_lowercase_alphanumeric_runs() {
        assert_eq!(terms("Bitcoin Lightning"), vec!["bitcoin", "lightning"]);
        assert_eq!(
            terms("#Bitcoin & Lightning Network"),
            vec!["bitcoin", "lightning", "network"]
        );
        assert_eq!(terms("#LightningNetwork"), vec!["lightningnetwork"]);
        assert_eq!(terms("⚡"), Vec::<String>::new());
        assert_eq!(terms("bitcoin bitcoin"), vec!["bitcoin"]);
        assert_eq!(terms("study"), vec!["study"]);
        assert_eq!(terms("studies"), vec!["studies"]);
        assert_ne!(terms("study"), terms("studies"));
        // R3's order is lowercase, then split: `İ` (U+0130) lowers to `i` plus a combining dot,
        // which is not alphanumeric, so the run ends between it and the `x`. Splitting first and
        // lowercasing each run yields the one token `i̇x`.
        assert_eq!(terms("\u{130}x"), vec!["i", "x"]);
        // Whole-text lowercasing preserves contextual final sigma (`ΟΣ` -> `ος`, not `οσ`).
        assert_eq!(terms("ΟΣ"), vec!["ος"]);
        assert_eq!(terms("ος"), vec!["ος"]);
        // The rule without the temporary: final only after a cased letter and not before one.
        assert_eq!(terms("ΣΣ"), vec!["σς"]);
        assert_eq!(terms("ΟΣΑ"), vec!["οσα"]);
        assert_eq!(terms("Σ"), vec!["σ"]);
        // Titlecase letters are cased too: `ǅ` (U+01C5) is neither lowercase nor uppercase.
        assert_eq!(terms("ǅΣ"), vec!["ǆς"]);
        // A caseless letter is not cased, so Σ after it is not final.
        assert_eq!(terms("かΣ"), vec!["かσ"]);
    }

    #[test]
    fn the_rank_is_the_smallest_cover_span_then_the_event_id() {
        let query = terms("bitcoin lightning");
        assert_eq!(verdict("bitcoin lightning", &query), Some(2));
        assert_eq!(verdict("lightning bitcoin", &query), Some(2));
        assert_eq!(verdict("bitcoin x y lightning", &query), Some(4));
        assert_eq!(verdict("bitcoininveniice bitcoinisland", &query), None);
        assert_eq!(verdict("lightning", &query), None);

        // Two tokens that share their first 64 bytes are one index key and two verdicts.
        let first = format!("{}x", "c".repeat(64));
        let second = format!("{}y", "c".repeat(64));
        assert_eq!(terms(&first), vec![first.clone()]);
        assert_eq!(verdict(&second, std::slice::from_ref(&first)), None);
        assert_eq!(verdict(&first, std::slice::from_ref(&first)), Some(1));

        let greek = terms("ΟΣ");
        assert_eq!(verdict("ος", &greek), Some(1));
        assert_eq!(verdict("ΟΣ", &terms("ος")), Some(1));
    }

    #[test]
    fn term_range_is_exact_equality_range_excluding_longer_prefixes() {
        let (low, high) = term_range("cat");
        assert_eq!(low, b"cat\x00");
        let mut expected_high = b"cat\x00".to_vec();
        expected_high.extend([0xff; 32]);
        assert_eq!(high, expected_high);

        let id = EventId::from_byte_array([0; 32]);
        let cat_key = term_key("cat", &id);
        assert!(cat_key.as_slice() >= low.as_slice());
        assert!(cat_key.as_slice() <= high.as_slice());

        // A longer token sharing the prefix sorts strictly past high
        let cats_key = term_key("cats", &id);
        assert!(cats_key.as_slice() > high.as_slice());
    }

    #[tokio::test]
    async fn two_concurrent_opens_rebuild_the_index_once() {
        let (directory, backend) = backend().await;
        // 1 500 rows, so one rebuild is two batches (1 000 then 500) and a second rebuild would
        // be two more commits and a second marker: the counts tell one rebuild from two.
        let records: Vec<EventRecord> = (0..1_500)
            .map(|index| {
                let mut event = nostream_core::Event {
                    id: EventId::from_byte_array([0; 32]),
                    pubkey: nostream_core::Pubkey::from_byte_array([0; 32]),
                    created_at: 1_700_000_000 + index as i64,
                    kind: nostream_core::Kind(1),
                    tags: Vec::new(),
                    content: format!("token{index}"),
                    sig: nostream_core::Signature::from_byte_array([0; 64]),
                };
                nostream_core::crypto::sign_event(&[3; 32], &mut event).expect("the event signs");
                EventRecord::from_event(&event)
            })
            .collect();
        backend
            .create_many(&records)
            .await
            .expect("the events store");

        let path = backend.env().path().to_path_buf();
        probes::reset(&path);
        // The C16 way: clear the index and delete the marker, so the next open rebuilds.
        {
            let env = backend.env();
            let read = env.read_txn().expect("a read transaction");
            let index = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(
                    &read,
                    Some(SEARCH_INDEX_DB),
                )
                .expect("the index opens")
                .expect("the index exists");
            let meta = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(&read, Some("meta"))
                .expect("meta opens")
                .expect("meta exists");
            drop(read);
            let mut write = env.write_txn().expect("a write transaction");
            index.clear(&mut write).expect("the index clears");
            meta.delete(&mut write, SEARCH_INDEX_MARKER)
                .expect("the marker clears");
            write.commit().expect("the commit");
        }
        drop(backend);

        // Both opens are past `Env::open` before either reads the marker, so the second is not
        // merely late — it is inside the window an unserialised read-modify-write loses.
        rendezvous::arm(&path, 2);
        let (first, second) = tokio::join!(
            LmdbBackend::open(directory.path()),
            LmdbBackend::open(directory.path())
        );
        let first = first.expect("the first store opens");
        let second = second.expect("the second store opens");

        let steps = probes::events(&path);
        let batches = steps
            .iter()
            .filter(|(step, _)| *step == probes::Step::Batch)
            .count();
        let markers = steps
            .iter()
            .filter(|(step, _)| *step == probes::Step::Marker)
            .count();
        assert_eq!(batches, 2, "one rebuild writes two batches: {steps:?}");
        assert_eq!(markers, 1, "and one marker: {steps:?}");
        assert_eq!(
            steps.last(),
            Some(&(probes::Step::Marker, 1_500)),
            "the marker carries the whole store, written after the batches"
        );
        drop((first, second));
    }

    /// #1111: a second handle on one store shares its `Env`, and its writes do not take the
    /// rebuild lock. A write that commits after the rebuild has started — once it could have read
    /// the rows it is about to index, and before it clears the old index — must still be in the
    /// index the marker vouches for, or a later open skips the rebuild and search never finds it.
    #[tokio::test]
    async fn a_write_from_a_second_handle_during_a_rebuild_keeps_its_postings() {
        fn signed(index: i64, content: &str) -> EventRecord {
            let mut event = nostream_core::Event {
                id: EventId::from_byte_array([0; 32]),
                pubkey: nostream_core::Pubkey::from_byte_array([0; 32]),
                created_at: 1_700_000_000 + index,
                kind: nostream_core::Kind(1),
                tags: Vec::new(),
                content: content.to_owned(),
                sig: nostream_core::Signature::from_byte_array([0; 64]),
            };
            nostream_core::crypto::sign_event(&[3; 32], &mut event).expect("the event signs");
            EventRecord::from_event(&event)
        }

        let (directory, writer) = backend().await;
        let earlier: Vec<EventRecord> = (0..3)
            .map(|index| signed(index, &format!("token{index}")))
            .collect();
        writer
            .create_many(&earlier)
            .await
            .expect("the events store");

        // The C16 way: clear the index and delete the marker, so the next open rebuilds.
        let path = writer.env().path().to_path_buf();
        {
            let env = writer.env();
            let read = env.read_txn().expect("a read transaction");
            let index = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(
                    &read,
                    Some(SEARCH_INDEX_DB),
                )
                .expect("the index opens")
                .expect("the index exists");
            let meta = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(&read, Some("meta"))
                .expect("meta opens")
                .expect("meta exists");
            drop(read);
            let mut write = env.write_txn().expect("a write transaction");
            index.clear(&mut write).expect("the index clears");
            meta.delete(&mut write, SEARCH_INDEX_MARKER)
                .expect("the marker clears");
            write.commit().expect("the commit");
        }

        // The writer stays open, so the reopen below is a second handle on the same `Env`, and
        // its rebuild stops before its first write transaction until the late write is in.
        let pause = probes::arm_pause(&path);
        let root = directory.path().to_path_buf();
        let reopening = tokio::spawn(async move { LmdbBackend::open(root).await });
        let probes::Pause { reached, release } = pause;
        tokio::task::spawn_blocking(move || {
            reached.recv_timeout(std::time::Duration::from_secs(10))
        })
        .await
        .expect("the task ran")
        .expect("the rebuild reaches the window");

        let late = signed(10, "latecomer");
        writer
            .create_many(std::slice::from_ref(&late))
            .await
            .expect("the late event stores");

        release
            .send(())
            .expect("the rebuild is still waiting to be released");
        let reopened = tokio::time::timeout(std::time::Duration::from_secs(10), reopening)
            .await
            .expect("the reopen finishes")
            .expect("the task ran")
            .expect("the store reopens");

        let env = reopened.env();
        let read = env.read_txn().expect("a read transaction");
        let index = env
            .open_database::<heed::types::Bytes, heed::types::Bytes>(&read, Some(SEARCH_INDEX_DB))
            .expect("the index opens")
            .expect("the index exists");
        let meta = env
            .open_database::<heed::types::Bytes, heed::types::Bytes>(&read, Some("meta"))
            .expect("meta opens")
            .expect("meta exists");
        assert_eq!(
            meta.get(&read, SEARCH_INDEX_MARKER)
                .expect("the marker reads"),
            Some(&[SEARCH_INDEX_VERSION][..]),
            "the rebuild finished and vouches for the index"
        );
        assert!(
            index
                .get(&read, &term_key("latecomer", &late.event.id))
                .expect("the index reads")
                .is_some(),
            "the late write's posting survives the rebuild the marker vouches for"
        );
        for record in &earlier {
            let term = &terms(&record.event.content)[0];
            assert!(
                index
                    .get(&read, &term_key(term, &record.event.id))
                    .expect("the index reads")
                    .is_some(),
                "the rows the rebuild read are indexed too"
            );
        }
        drop(read);
        drop((reopened, writer));
    }

    #[tokio::test]
    async fn a_rebuild_indexes_in_batches_and_marks_last() {
        let (directory, backend) = backend().await;
        let records: Vec<EventRecord> = (0..SEARCH_REINDEX_BATCH + 1)
            .map(|index| {
                let mut event = nostream_core::Event {
                    id: EventId::from_byte_array([0; 32]),
                    pubkey: nostream_core::Pubkey::from_byte_array([0; 32]),
                    created_at: 1_700_000_000 + index as i64,
                    kind: nostream_core::Kind(1),
                    tags: Vec::new(),
                    content: format!("token{index}"),
                    sig: nostream_core::Signature::from_byte_array([0; 64]),
                };
                nostream_core::crypto::sign_event(&[3; 32], &mut event).expect("the event signs");
                EventRecord::from_event(&event)
            })
            .collect();
        backend
            .create_many(&records)
            .await
            .expect("the events store");

        let path = backend.env().path().to_path_buf();
        probes::reset(&path);
        // The C16 way: clear the index and delete the marker, so the next open rebuilds.
        {
            let env = backend.env();
            let read = env.read_txn().expect("a read transaction");
            let index = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(
                    &read,
                    Some(SEARCH_INDEX_DB),
                )
                .expect("the index opens")
                .expect("the index exists");
            let meta = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(&read, Some("meta"))
                .expect("meta opens")
                .expect("meta exists");
            drop(read);
            let mut write = env.write_txn().expect("a write transaction");
            index.clear(&mut write).expect("the index clears");
            meta.delete(&mut write, SEARCH_INDEX_MARKER)
                .expect("the marker clears");
            write.commit().expect("the commit");
        }
        drop(backend);

        let reopened = LmdbBackend::open(directory.path())
            .await
            .expect("the store reopens");
        assert_eq!(
            probes::events(&path),
            vec![
                (probes::Step::Batch, 1000),
                (probes::Step::Batch, 1001),
                (probes::Step::Marker, 1001)
            ],
            "two batch commits, then the marker carrying the whole store's row count"
        );
        assert!(
            probes::keys(&path) >= 1001,
            "the rebuild wrote a key per token: {}",
            probes::keys(&path)
        );
        {
            let env = reopened.env();
            let read = env.read_txn().expect("a read transaction");
            let meta = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(&read, Some("meta"))
                .expect("meta opens")
                .expect("meta exists");
            assert_eq!(
                meta.get(&read, SEARCH_INDEX_MARKER)
                    .expect("the marker reads"),
                Some(&[SEARCH_INDEX_VERSION][..])
            );
        }
        drop(reopened);

        probes::reset(&path);
        let reopened = LmdbBackend::open(directory.path())
            .await
            .expect("the store reopens again");
        assert_eq!(
            probes::events(&path),
            Vec::new(),
            "a valid marker skips the rebuild"
        );
        assert_eq!(probes::keys(&path), 0, "and writes no key");
        {
            let env = reopened.env();
            let read = env.read_txn().expect("a read transaction");
            let index = env
                .open_database::<heed::types::Bytes, heed::types::Bytes>(
                    &read,
                    Some(SEARCH_INDEX_DB),
                )
                .expect("the index opens")
                .expect("the index exists");
            assert_eq!(
                index.len(&read).expect("the index's length"),
                SEARCH_REINDEX_BATCH as u64 + 1,
                "the index still holds its keys"
            );
        }
    }
}
