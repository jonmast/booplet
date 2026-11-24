//! The shared-media walk: paging a room's whole history for the Chat Info grid.
//!
//! The info panel used to show only the media of the timeline pages that were
//! already loaded, so an old photo was invisible until the reader scrolled the
//! conversation back to it. This module is the *policy* of the pass that fixes
//! that: what counts as grid media, how many tiles one request collects, and how
//! a page is de-duplicated. Both backends share it, exactly as the find bar and
//! the global index share [`crate::search_history`]:
//!
//! * the live adapter pages `/messages` backwards on its own task (the same
//!   read-only request the find bar uses, which decrypts encrypted rooms), and
//!   sends one [`Batch`] per request as [`crate::backend::BackendEvent`]s;
//! * the mock is synchronous, so the UI pumps one page per frame with
//!   [`crate::backend::Backend::older`] and feeds the same [`Walk`].
//!
//! A request is bounded ([`BATCH`] tiles, [`PAGE`] messages a page) and
//! resumable: the batch carries the `/messages` continuation (or the mock's
//! timestamp cursor), so the panel's "Load more" row continues from where the
//! last one stopped instead of starting over. Pagination can hand the same event
//! twice around a gap, and a chat's tail can overlap the loaded timeline, so a
//! walk keeps one row per event id.

use std::collections::HashSet;

use crate::model::{Media, Msg};

/// Messages per `/messages` page (and per mock page the UI pumps).
pub const PAGE: usize = 100;
/// Tiles one request collects before it stops and waits for "Load more". Small
/// enough that the first pass cannot download a room's whole photo archive, big
/// enough that the grid fills a panel or two.
pub const BATCH: usize = 48;
/// `/messages` pages one request may read before it returns what it has and
/// lets "Load more" continue. A text-heavy room must not make the first pass
/// read a whole history to find a handful of pictures.
pub const MAX_PAGES: usize = 32;

/// The kinds the info grid shows.
///
/// Beeper's grid is pictures and clips: photos, videos and stickers. A voice
/// note or a file is an attachment but not a *thumbnail*, and drawing one as a
/// square placeholder made the grid look broken (voice notes have no poster).
pub fn is_grid_media(media: Media) -> bool {
    matches!(media, Media::Image | Media::Video | Media::Sticker)
}

/// Whether a row belongs in the grid: grid media that is still there.
pub fn is_grid_row(msg: &Msg) -> bool {
    !msg.redacted && !msg.utd && is_grid_media(msg.media)
}

/// What to collect and where to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The caller's session id. A batch echoes it, so a walk for a chat the
    /// reader has left can never land in the new chat's grid.
    pub id: u64,
    pub chat_id: String,
    /// The `/messages` continuation from the previous batch (`None` starts at
    /// the tail).
    pub from: Option<String>,
    /// How many tiles this request collects.
    pub limit: usize,
}

/// One request's worth of result, as it crosses the backend boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub id: u64,
    pub chat_id: String,
    /// The grid rows found, newest first (the order `/messages` walks).
    pub tiles: Vec<Msg>,
    /// The continuation for the next request; `None` at the room's start.
    pub next: Option<String>,
    /// Messages examined by this request (for the trace and the tests).
    pub scanned: usize,
    /// This request reached the room's first message.
    pub at_start: bool,
    /// No further request will find anything.
    pub done: bool,
}

/// One bounded pass over the room's history.
#[derive(Clone, Debug)]
pub struct Walk {
    pub request: Request,
    pub tiles: Vec<Msg>,
    seen: HashSet<String>,
    pub scanned: usize,
    pub at_start: bool,
    pub done: bool,
}

impl Walk {
    pub fn new(request: Request) -> Walk {
        Walk {
            request,
            tiles: Vec::new(),
            seen: HashSet::new(),
            scanned: 0,
            at_start: false,
            done: false,
        }
    }

    /// Feed one page (newest first) and return the grid rows it added.
    ///
    /// A row is added once: `/messages` can repeat an event around a gap, and
    /// the loaded timeline overlaps the first page. Rows that are not grid media
    /// still count as scanned — they are what the walk had to read past.
    pub fn feed(&mut self, rows: &[Msg]) -> Vec<Msg> {
        let start = self.tiles.len();
        for msg in rows {
            self.scanned += 1;
            if self.done || !is_grid_row(msg) || !self.seen.insert(msg.id.clone()) {
                continue;
            }
            self.tiles.push(msg.clone());
            if self.tiles.len() >= self.request.limit {
                self.done = true;
            }
        }
        self.tiles.get(start..).unwrap_or(&[]).to_vec()
    }

    /// The driver reached the room's first message.
    pub fn reached_start(&mut self) {
        self.at_start = true;
        self.done = true;
    }

    /// Package the pass for the UI. `next` is the continuation the next request
    /// resumes from; a walk at the start has none.
    pub fn batch(&self, next: Option<String>) -> Batch {
        Batch {
            id: self.request.id,
            chat_id: self.request.chat_id.clone(),
            tiles: self.tiles.clone(),
            next: if self.at_start { None } else { next },
            scanned: self.scanned,
            at_start: self.at_start,
            done: self.at_start || self.tiles.len() >= self.request.limit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Tick;

    fn msg(id: &str, media: Media, ts: i64) -> Msg {
        let mut msg = Msg::new(id, "Maya", "", false, ts);
        msg.media = media;
        msg.tick = Tick::None;
        msg
    }

    fn request(limit: usize) -> Request {
        Request {
            id: 3,
            chat_id: "c".into(),
            from: None,
            limit,
        }
    }

    #[test]
    fn a_pass_accumulates_grid_media_and_dedupes_by_event_id() {
        let mut walk = Walk::new(request(4));
        let first = walk.feed(&[
            msg("a", Media::Image, 50),
            msg("b", Media::Voice, 49),
            msg("c", Media::Video, 48),
            msg("a", Media::Image, 50),
        ]);
        assert_eq!(
            first.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "c"],
            "voice notes are not thumbnails and a repeat is one row"
        );
        assert_eq!(walk.scanned, 4, "every examined row counts");
        assert!(!walk.done);

        let second = walk.feed(&[
            msg("c", Media::Video, 48),
            msg("d", Media::Sticker, 40),
            msg("e", Media::File, 30),
            msg("f", Media::Image, 20),
        ]);
        assert_eq!(
            second.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["d", "f"]
        );
        assert!(walk.done, "the tile cap ends the pass");
        assert_eq!(walk.tiles.len(), 4);
        let batch = walk.batch(Some("token".into()));
        assert!(!batch.at_start);
        assert!(batch.done);
        assert_eq!(batch.tiles.len(), 4);
        assert_eq!(batch.next.as_deref(), Some("token"));
    }

    #[test]
    fn the_start_ends_the_pass_and_clears_the_cursor() {
        let mut walk = Walk::new(request(10));
        walk.feed(&[msg("a", Media::Image, 5)]);
        walk.reached_start();
        let batch = walk.batch(Some("ignored".into()));
        assert!(batch.at_start && batch.done);
        assert_eq!(batch.next, None);
        assert!(walk.feed(&[msg("b", Media::Image, 1)]).is_empty());
    }

    #[test]
    fn redactions_and_undecryptable_rows_are_not_tiles() {
        let mut walk = Walk::new(request(10));
        let mut redacted = msg("r", Media::Image, 3);
        redacted.redacted = true;
        let mut utd = msg("u", Media::Video, 2);
        utd.utd = true;
        assert!(walk.feed(&[redacted, utd]).is_empty());
        assert_eq!(walk.scanned, 2);
    }
}
