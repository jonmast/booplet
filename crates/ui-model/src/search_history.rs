//! The incremental full-history search walk, shared by the backends and the UI.
//!
//! Rooms are encrypted, so a server-side `/search` cannot see most of them. The
//! one honest way to find an old message is to walk the room's decrypted history
//! backwards page by page: the SDK's event cache and `/messages` for live rooms,
//! the fixture pages for the mock. This module is the *policy* of that walk —
//! what counts as a hit, how far to go, and the progress numbers — kept plain so
//! both backends and the find bar agree.
//!
//! Two drivers use it:
//!
//! * the live adapter runs it on its own task, paging `/messages` (which
//!   decrypts), and sends [`Batch`]es as [`crate::backend::BackendEvent`]s;
//! * the mock is synchronous, so the UI pumps one page per frame with
//!   [`crate::backend::Backend::older`] and feeds the same [`Walk`].
//!
//! A walk stops at the first of: `max_hits` matches, the start of the room, or
//! cancellation (the driver just drops it). Hits are messages, not indices: the
//! find bar keeps them by id, so a page prepended above them cannot renumber
//! them. The same walk is what a future global index backfills with
//! (booplet-2th); only the candidate rooms differ.

use crate::model::Msg;
use crate::search_hits;

/// How many matches a walk keeps before it stops. A very common word in a huge
/// room must not materialise tens of thousands of rows; the count says the list
/// is capped.
pub const DEFAULT_MAX_HITS: usize = 200;

/// Messages per `/messages` page on a live walk (and per mock page the UI
/// pumps).
pub const PAGE: usize = 100;

/// What to search and how far to go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The caller's session id. Batches echo it, so a cancelled or superseded
    /// walk can never land in the wrong list.
    pub id: u64,
    pub chat_id: String,
    /// Already trimmed by the UI; an empty needle never starts a walk.
    pub needle: String,
    pub max_hits: usize,
}

/// One step's worth of result, as it crosses the backend boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub search_id: u64,
    pub chat_id: String,
    /// Newly found messages since the previous batch, newest first within the
    /// page (the page's own order).
    pub hits: Vec<Msg>,
    /// Messages examined so far, cumulative (for the progress line).
    pub scanned: usize,
    /// This batch reached the room's first message.
    pub at_start: bool,
    /// No further batch will arrive: the cap, the start, or a failure.
    pub done: bool,
}

/// One walk in progress.
#[derive(Clone, Debug)]
pub struct Walk {
    pub request: Request,
    pub hits: Vec<Msg>,
    pub scanned: usize,
    pub at_start: bool,
    pub done: bool,
}

impl Walk {
    pub fn new(request: Request) -> Walk {
        Walk {
            request,
            hits: Vec::new(),
            scanned: 0,
            at_start: false,
            done: false,
        }
    }

    /// Feed one page (in any order) and return the rows that matched in it.
    ///
    /// Ids are de-duplicated: pagination can hand the same event twice around a
    /// gap, and a hit list must stay one row per message.
    pub fn feed(&mut self, rows: &[Msg]) -> Vec<Msg> {
        let start = self.hits.len();
        for msg in rows {
            if self.done {
                break;
            }
            self.scanned += 1;
            if !search_hits::searchable(msg)
                || !search_hits::matches(&msg.body, &self.request.needle)
            {
                continue;
            }
            if self.hits.iter().any(|seen| seen.id == msg.id) {
                continue;
            }
            self.hits.push(msg.clone());
            if self.hits.len() >= self.request.max_hits {
                self.done = true;
            }
        }
        self.hits.get(start..).unwrap_or(&[]).to_vec()
    }

    /// The driver reached the room's first message.
    pub fn reached_start(&mut self) {
        self.at_start = true;
        self.done = true;
    }

    /// Package one step for the UI: the new hits plus the running counters.
    pub fn batch(&self, hits: Vec<Msg>) -> Batch {
        Batch {
            search_id: self.request.id,
            chat_id: self.request.chat_id.clone(),
            hits,
            scanned: self.scanned,
            at_start: self.at_start,
            done: self.done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            id: 7,
            chat_id: "c".into(),
            needle: "radiator".into(),
            max_hits: 3,
        }
    }

    fn msg(id: &str, body: &str, ts: i64) -> Msg {
        Msg::new(id, "Maya", body, false, ts)
    }

    #[test]
    fn pages_accumulate_matches_and_progress_across_chunks() {
        let mut walk = Walk::new(request());
        let first = walk.feed(&[
            msg("a", "the radiator again", 30),
            msg("b", "nothing here", 20),
        ]);
        assert_eq!(first.len(), 1);
        assert_eq!(walk.scanned, 2);
        assert!(!walk.done);

        let more = walk.feed(&[
            msg("c", "RADIATOR parts", 10),
            msg("d", "the radiator hums", 5),
        ]);
        assert_eq!(
            more.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["c", "d"]
        );
        assert!(walk.done, "the cap of three matches stopped the walk");
        assert_eq!(walk.scanned, 4, "every examined message counts");
    }

    #[test]
    fn the_start_and_the_cap_end_the_walk() {
        let mut walk = Walk::new(request());
        walk.feed(&[msg("a", "hello", 1)]);
        walk.reached_start();
        assert!(walk.done && walk.at_start);
        let batch = walk.batch(Vec::new());
        assert!(batch.done && batch.at_start);
        assert_eq!(batch.scanned, 1);
        assert_eq!(batch.search_id, 7);

        // A new page after the cap cannot add a match, so a driver that races
        // the end never grows the list.
        assert!(walk.feed(&[msg("b", "radiator", 2)]).is_empty());
    }

    #[test]
    fn notices_redactions_utds_and_duplicates_are_not_hits() {
        let mut walk = Walk::new(request());
        let notice = msg("n", "the radiator joined", 4);
        let mut notice = notice;
        notice.notice = true;
        let mut redacted = msg("r", "the radiator", 3);
        redacted.redacted = true;
        let rows = walk.feed(&[
            notice,
            redacted,
            msg("a", "the radiator", 2),
            msg("a", "the radiator", 2),
        ]);
        assert_eq!(rows.len(), 1, "only the real message, once");
        assert_eq!(rows[0].id, "a");
    }
}
