//! Global message search across every chat (booplet-2th): the request/batch
//! shapes that cross the backend boundary, plus the merge rules.
//!
//! The live adapter answers from its persistent [`booplet_core::search_index`];
//! the mock is synchronous and keeps its in-memory index in
//! [`crate::search_hits::index`]. Both produce [`Batch`]es of the same
//! newest-first [`Hit`] rows, so the UI merges one way.
//!
//! A batch is stamped with the query generation *and* the needle. Typing
//! cancels by superseding: a late batch for an older generation, or for a
//! different needle, is dropped instead of appended to the new list. Rows are
//! messages, not indices, so a merge can add hits but never renumber the
//! selected one.

use crate::model::Network;
use crate::search_hits::Hit;

/// Where the next page of older hits starts: `(ts_ms, event_id)`, exclusive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub ts: i64,
    pub event_id: String,
}

/// The global search layer's narrowing (booplet-cup): a network, a DM/group
/// choice and an age window. Plain data so a request, a batch's continuation
/// and a test can compare it without a UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    /// Keep one network's rooms; `None` is every network.
    pub network: Option<Network>,
    /// `Some(true)` keeps DMs, `Some(false)` groups, `None` both.
    pub dm: Option<bool>,
    /// Inclusive lower bound on a message's timestamp, in milliseconds.
    pub since_ts: Option<i64>,
}

impl Filters {
    /// Whether this filter set keeps everything (no clause is added).
    pub fn any(&self) -> bool {
        self.network.is_none() && self.dm.is_none() && self.since_ts.is_none()
    }
}

/// One global message-search request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The UI's monotonic id for this query, echoed so a late batch cannot land
    /// in a newer list.
    pub generation: u64,
    /// Already trimmed; an empty needle is never sent.
    pub needle: String,
    /// `Some` for "search older": continue strictly below this cursor.
    pub after: Option<Cursor>,
    pub limit: usize,
    /// The filters this page was asked for. A continuation repeats them, so a
    /// "search older" never quietly widens a filtered result list.
    pub filters: Filters,
}

/// One page of global results.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    pub generation: u64,
    pub needle: String,
    /// New hits, newest first.
    pub hits: Vec<Hit>,
    /// Rows the backend decrypted and examined for this page.
    pub scanned: usize,
    /// The bounded scan stopped before the end of the index: more hits may exist
    /// older than `next`.
    pub more: bool,
    /// The continuation cursor; `Some` exactly when `more` is true.
    pub next: Option<Cursor>,
}
