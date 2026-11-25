//! The two search surfaces, as state: the in-chat find bar and the global
//! search layer.
//!
//! Both are driven by one query ([`Search::query`]) and one `AppMsg` family
//! ([`SearchMsg`] through `AppMsg::Search`), so the chord that opens them, the
//! field itself and the tests all take the same path. The matching rules live in
//! [`crate::search_hits`]; this module owns *which* list is current and what a
//! jump does.
//!
//! ## The find bar holds hits by id, not by index
//!
//! A hit list is derived from the timeline, and the timeline grows upward when
//! older pages load. If the current hit were an index into that list, a prepend
//! would silently move the reader to a different message. So [`Search::current`]
//! is a message id: a prepend re-derives the list, the count in the bar grows
//! ("3 of 12" → "9 of 20") and the same message stays current. The viewport's
//! own `scroll_anchor()` keeps the row the reader was on where it is, so the
//! page load does not jump either; `tests/search.rs` asserts both at once.
//!
//! ## The whole chat, not only the loaded page
//!
//! Rooms are encrypted, so a server-side search cannot see them. The bar
//! therefore walks the room's decrypted history (see
//! [`booplet_ui_model::search_history`]): a live backend pages `/messages` on its
//! own cancellable task, the mock is pumped one page per frame from
//! [`AppState::search_tick`]. Both produce the same batches, and the UI merges
//! them into the one hit list **by message id** — so a page load, a late batch
//! or a chat switch can add hits but never renumber the current one. The walk
//! stops at a hit cap or at the start of the room; the bar shows how far it has
//! looked, and Stop cancels it.
//!
//! ## The chord belongs to P7
//!
//! `shortcuts::ROWS` owns Ctrl+F (it maps to the quick switcher today). These
//! messages are the entry points it needs: `AppMsg::Search(SearchMsg::FindInChat)`
//! for Ctrl+F and `AppMsg::Search(SearchMsg::Open)` for a global search. The find
//! bar closes on Escape from its own field (the field always keeps focus, as the
//! composer's picker does), so the bar works today without touching the table.
//!
//! The history walk state lives in `history.rs`, the filter chips in `filters.rs`,
//! the row/request shapes in `state.rs` and the `AppState` handlers in `app.rs`
//! (booplet-8zm); `mod.rs` keeps [`Search`] itself.

use booplet_ui_model::global_search;
use booplet_ui_model::model::{Chat, Network};
use booplet_ui_model::search_history::{self, Batch, Request, Walk};
use rune::TextEdit;

use crate::app::AppState;
use crate::search_hits::{ChatHit, Hit, Indexed};

/// How many chats the global index covers (mock only).
pub const GLOBAL_CHATS: usize = 40;
/// How many chats and messages one global result list shows.
pub const GLOBAL_CHAT_ROWS: usize = 4;
pub const GLOBAL_MESSAGE_ROWS: usize = 10;
/// The "search older" row is one more row under the message results.
pub const GLOBAL_MESSAGE_ROWS_WITH_OLDER: usize = GLOBAL_MESSAGE_ROWS + 1;
/// How many rows the history walk keeps. The bar says the list is capped; a
/// common word in a huge room must not materialise everything.
pub const MAX_HISTORY_HITS: usize = search_history::DEFAULT_MAX_HITS;
/// A backstop on the mock pump: the fixture's room start is the real bound, but
/// a future backend that keeps answering would still stop.
const MAX_HISTORY_PAGES: usize = 4096;

mod app;
mod filters;
mod history;
mod state;

pub use filters::{ChatKind, Scope, TimeRange};
pub use history::{History, HistoryState};
pub use state::{IndexState, Remote, Row, SearchMsg};

/// The search surfaces' whole state.
pub struct Search {
    /// The global layer is up.
    pub open: bool,
    /// The in-chat find bar is up.
    pub find: bool,
    pub scope: Scope,
    /// The global layer's filters (booplet-cup). The chip choice is a
    /// preference, persisted in the settings store (booplet-qql); the absolute
    /// time bound is re-anchored when the layer opens.
    pub network: Option<Network>,
    pub kind: ChatKind,
    pub time: TimeRange,
    /// The instant the current time window is measured from. Set when the layer
    /// opens and when a time chip is picked, so a query and its continuation use
    /// one absolute bound (and the window does not creep while typing).
    pub time_anchor: i64,
    pub query: TextEdit,
    /// In-chat hits over the loaded timeline, oldest first.
    pub hits: Vec<Hit>,
    /// The message id of the current hit — an id, so a prepend cannot move it.
    pub current: Option<String>,
    /// Global results, chats first.
    pub rows: Vec<Row>,
    pub active: usize,
    /// Mock message index for global search (empty on a live backend).
    pub index: Vec<Indexed>,
    /// Live global message results, from the persistent local index.
    pub remote: Remote,
    /// Monotonic id for the next index query.
    pub next_index: u64,
    /// What `hits` was computed from: (chat id, timeline length, first id). A
    /// change re-derives the list on the next frame instead of at every one of
    /// the timeline's mutation sites.
    pub stamp: (String, usize, String),
    /// The full-history walk behind the loaded page.
    pub history: History,
    /// Monotonic id for the next walk, so a superseded batch cannot land.
    pub next_search: u64,
}

impl Search {
    pub fn new() -> Search {
        let mut query = TextEdit::new("");
        query.focused = true;
        Search {
            open: false,
            find: false,
            scope: Scope::All,
            network: None,
            kind: ChatKind::Any,
            time: TimeRange::Any,
            time_anchor: 0,
            query,
            hits: Vec::new(),
            current: None,
            rows: Vec::new(),
            active: 0,
            index: Vec::new(),
            remote: Remote::default(),
            next_index: 1,
            stamp: (String::new(), 0, String::new()),
            history: History::default(),
            next_search: 1,
        }
    }

    /// Whether either surface is showing (the shell draws a scrim/card for it).
    pub fn any(&self) -> bool {
        self.open || self.find
    }

    /// The current hit's 0-based position, if it is still in the list.
    pub fn position(&self) -> Option<usize> {
        let current = self.current.as_deref()?;
        self.hits.iter().position(|h| h.msg_id == current)
    }

    /// `3 of 12`, `12 results`, `No results` — the bar's count readout.
    pub fn count_label(&self) -> String {
        let n = self.hits.len();
        if n == 0 {
            return match self.history.state {
                HistoryState::Running => "Searching…".to_string(),
                _ => "No results".to_string(),
            };
        }
        match self.position() {
            Some(i) => format!("{} of {}", i + 1, n),
            None => format!("{n} results"),
        }
    }

    /// Whether the bar should show a Stop control: a walk is still running.
    pub fn searching(&self) -> bool {
        self.find && self.history.state == HistoryState::Running
    }

    /// What the bar says under the field about the walk behind the hit list.
    ///
    /// Empty while there is nothing to say (the loaded page is all there is), so
    /// the card keeps its old height in the common short chat.
    pub fn progress_label(&self) -> String {
        let h = &self.history;
        match h.state {
            HistoryState::Idle | HistoryState::Unavailable => String::new(),
            HistoryState::Running => {
                if h.scanned == 0 {
                    "Searching older messages…".to_string()
                } else {
                    format!("Searching older messages · {} scanned", h.scanned)
                }
            }
            HistoryState::Done if h.capped => {
                format!("Hit limit reached · {} messages searched", h.scanned)
            }
            HistoryState::Done if h.at_start => {
                format!("Searched the whole chat · {} messages", h.scanned)
            }
            HistoryState::Done => format!("Searched {} older messages", h.scanned),
            HistoryState::Stopped => {
                format!("Search stopped after {} messages", h.scanned)
            }
        }
    }

    /// The hit the arrows are on.
    pub fn current_hit(&self) -> Option<&Hit> {
        let current = self.current.as_deref()?;
        self.hits.iter().find(|h| h.msg_id == current)
    }

    /// Whether every filter is at its widest (no chip is narrowing).
    pub fn filters_any(&self) -> bool {
        self.network.is_none() && self.kind == ChatKind::Any && self.time == TimeRange::Any
    }
}

impl Default for Search {
    fn default() -> Self {
        Search::new()
    }
}
