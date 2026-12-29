//! The kind ranges from `src/utils/event.ts` and the upsert rule from
//! `src/repositories/event-repository.ts` at the TypeScript capture.
//!
//! Only the numeric decisions live here. Core owns the event types and the
//! relay selects the individual strategy. Keeping this crate dependency-free
//! lets Kani verify the same code those callers and the store use.

#[cfg(kani)]
mod proofs;

/// The four disjoint kind families used by the relay and storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Replaceable,
    Ephemeral,
    ParameterizedReplaceable,
    DvmJobRequest,
    Other,
}

impl Class {
    /// Both forms of replacement use the store's unique index.
    pub fn has_replacement_key(self) -> bool {
        matches!(self, Self::Replaceable | Self::ParameterizedReplaceable)
    }
}

/// Wire kinds are `u64`. A negative `i32` from a storage header belongs to no family.
pub fn classify(kind: impl TryInto<u64>) -> Class {
    match kind.try_into() {
        Ok(0 | 3 | 41 | 10_000..=19_999) => Class::Replaceable,
        Ok(20_000..=29_999) => Class::Ephemeral,
        Ok(30_000..=39_999) => Class::ParameterizedReplaceable,
        Ok(5_000..=5_999) => Class::DvmJobRequest,
        _ => Class::Other,
    }
}

/// A newer event wins. At the same timestamp only a strictly smaller ID wins.
pub fn supersedes(
    candidate_created_at: i64,
    candidate_id: &[u8; 32],
    stored_created_at: i64,
    stored_id: &[u8; 32],
) -> bool {
    candidate_created_at > stored_created_at
        || (candidate_created_at == stored_created_at && candidate_id < stored_id)
}
