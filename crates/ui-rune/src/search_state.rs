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

use booplet_ui_model::global_search;
use booplet_ui_model::model::{Chat, Network};
use booplet_ui_model::search_history::{self, Batch, Request, Walk};
use rune::{TextEdit, Tx};

use crate::app::{AppMsg, AppState};
use crate::keys::{ComposerKey, FindHitKey, FindInputKey, MessageRowKey, SearchInputKey};
use crate::search_hits::{self, ChatHit, Hit, Indexed, merge_hits};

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

/// Where a history walk is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HistoryState {
    /// No walk has been started (an empty query, or the bar is closed).
    #[default]
    Idle,
    /// Pages are still arriving.
    Running,
    /// The whole room was examined, or the hit cap was reached.
    Done,
    /// The reader stopped it; the hits found so far stay.
    Stopped,
    /// This backend cannot search beyond the loaded page.
    Unavailable,
}

/// One full-history search in the find bar.
///
/// The hit list itself lives in [`Search::hits`] (one list for both sources);
/// this is the walk's progress and whatever the driver needs to resume it. The
/// live adapter owns its own walk on the backend task; the mock's is here,
/// because its pages are synchronous.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub state: HistoryState,
    /// The session id sent to the backend, so a late batch is recognisable.
    pub id: u64,
    pub chat_id: String,
    pub needle: String,
    /// Messages examined so far (one progress line says so).
    pub scanned: usize,
    pub pages: usize,
    /// The walk reached the room's first message.
    pub at_start: bool,
    /// It stopped at [`MAX_HISTORY_HITS`] rather than the start.
    pub capped: bool,
    /// The mock pump's page cursor (the oldest timestamp examined).
    pub cursor: Option<i64>,
    /// The mock's walk; `None` when the live backend runs it.
    pub walk: Option<Walk>,
}

/// What the global layer searches.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scope {
    #[default]
    All,
    Chats,
    Messages,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::All, Scope::Chats, Scope::Messages];

    pub fn label(self) -> &'static str {
        match self {
            Scope::All => "All",
            Scope::Chats => "Chats",
            Scope::Messages => "Messages",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Chats => "chats",
            Scope::Messages => "messages",
        }
    }
}

/// The DM/group filter (booplet-cup): a stored room kind, never a membership
/// guess, so a bridge room with two members still counts as a group.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ChatKind {
    #[default]
    Any,
    Dms,
    Groups,
}

impl ChatKind {
    pub const ALL: [ChatKind; 3] = [ChatKind::Any, ChatKind::Dms, ChatKind::Groups];

    pub fn label(self) -> &'static str {
        match self {
            ChatKind::Any => "Any chat",
            ChatKind::Dms => "DMs",
            ChatKind::Groups => "Groups",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            ChatKind::Any => "any",
            ChatKind::Dms => "dms",
            ChatKind::Groups => "groups",
        }
    }

    /// The saved form ([`ChatKind::id`]); an unknown value is "any".
    pub fn from_id(value: &str) -> ChatKind {
        match value {
            "dms" => ChatKind::Dms,
            "groups" => ChatKind::Groups,
            _ => ChatKind::Any,
        }
    }

    /// The index's `dm` bound: `Some(true)` DMs, `Some(false)` groups.
    pub fn dm(self) -> Option<bool> {
        match self {
            ChatKind::Any => None,
            ChatKind::Dms => Some(true),
            ChatKind::Groups => Some(false),
        }
    }

    pub fn matches(self, chat: &Chat) -> bool {
        match self {
            ChatKind::Any => true,
            ChatKind::Dms => chat.is_dm,
            ChatKind::Groups => !chat.is_dm,
        }
    }
}

/// The time window of the global search (booplet-cup). Anchored at the frame's
/// clock, so a frozen mock clock and a live wall clock take the same path.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TimeRange {
    #[default]
    Any,
    Day,
    Week,
    Month,
    Year,
}

impl TimeRange {
    pub const ALL: [TimeRange; 5] = [
        TimeRange::Any,
        TimeRange::Day,
        TimeRange::Week,
        TimeRange::Month,
        TimeRange::Year,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TimeRange::Any => "Any time",
            TimeRange::Day => "Past day",
            TimeRange::Week => "Past week",
            TimeRange::Month => "Past month",
            TimeRange::Year => "Past year",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            TimeRange::Any => "any",
            TimeRange::Day => "day",
            TimeRange::Week => "week",
            TimeRange::Month => "month",
            TimeRange::Year => "year",
        }
    }

    /// The saved form ([`TimeRange::id`]); an unknown value is "any time".
    pub fn from_id(value: &str) -> TimeRange {
        match value {
            "day" => TimeRange::Day,
            "week" => TimeRange::Week,
            "month" => TimeRange::Month,
            "year" => TimeRange::Year,
            _ => TimeRange::Any,
        }
    }

    /// The inclusive lower bound in seconds, or `None` for "any time".
    pub fn since_secs(self, now: i64) -> Option<i64> {
        let days = match self {
            TimeRange::Any => return None,
            TimeRange::Day => 1,
            TimeRange::Week => 7,
            TimeRange::Month => 30,
            TimeRange::Year => 365,
        };
        Some(now.saturating_sub(days * 86_400))
    }
}

/// Everything the two surfaces can ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchMsg {
    /// Open the find bar over the open chat (P7's Ctrl+F).
    FindInChat,
    /// Open the global search layer (P7's Ctrl+Shift+F, or the find bar's
    /// "All chats" button).
    Open,
    /// Close whichever surface is open.
    Close,
    /// The query text changed.
    Changed,
    /// Pick what the global layer searches.
    Scope(Scope),
    /// Narrow the global results to one network (`None` is every network).
    FilterNetwork(Option<Network>),
    /// Narrow the global results to DMs or groups.
    FilterKind(ChatKind),
    /// Narrow the global results to a time window.
    FilterTime(TimeRange),
    /// Next / previous hit in the chat (Enter / Shift+Enter, or the arrows).
    Next,
    Prev,
    /// Stop the full-history walk. The hits found so far stay; the bar says so.
    Stop,
    /// Jump to one hit by message id (a click on a result row).
    Jump(String),
    /// Move the global selection by ±1.
    Move(i32),
    /// Open the selected global result.
    Accept,
    /// Open result `index` (a click on a row).
    Pick(usize),
    /// Continue the global message results past the bounded scan's end.
    Older,
}

/// One row of the global result list.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Chat(ChatHit),
    Message(Hit),
    /// "Search older messages": the bounded index scan stopped before the end of
    /// the history, and this continues from the keyset cursor.
    Older,
}

impl Row {
    /// The element key. Prefixed by kind so a chat and a message can never
    /// collide (both are ids, and a message id may start with a chat id).
    pub fn key(&self) -> String {
        match self {
            Row::Chat(hit) => format!("chat-{}", hit.chat_id),
            Row::Message(hit) => format!("msg-{}", hit.msg_id),
            Row::Older => "older".to_string(),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Row::Chat(hit) => &hit.name,
            Row::Message(hit) => &hit.chat_name,
            Row::Older => "Search older messages",
        }
    }
}

/// Where the live index query is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum IndexState {
    /// No query has run (empty needle), or the last one was abandoned.
    #[default]
    Idle,
    /// The index task is answering.
    Running,
    /// A page arrived; `hits` is the current list.
    Ready,
}

/// Global message results from the backend's local index (booplet-2th).
///
/// The loaded open chat's matches are not stored here: they are derived from the
/// timeline on every frame ([`Search::compose_global_rows`]), because they are
/// authoritative for the rows the reader can see. This holds what only the index
/// knows: messages in chats that are not open.
#[derive(Clone, Debug, Default)]
pub struct Remote {
    pub state: IndexState,
    /// The request generation the backend echoes; a late batch for an older one
    /// is dropped.
    pub generation: u64,
    /// The needle these hits belong to (the query may have changed since).
    pub needle: String,
    pub hits: Vec<Hit>,
    /// The continuation cursor, when the bounded scan stopped early.
    pub next: Option<global_search::Cursor>,
    /// The filters this list was requested with. A continuation repeats them;
    /// a chip change is a new list with a new generation.
    pub filters: global_search::Filters,
    /// Messages decrypted and examined so far.
    pub scanned: usize,
}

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

impl AppState {
    pub fn apply_search(&mut self, msg: SearchMsg, tx: &mut Tx) {
        match msg {
            SearchMsg::FindInChat => {
                self.search.find = true;
                self.search.open = false;
                // The global layer is closing; a live indexer may resume its
                // backfill (booplet-8id).
                self.backend.set_search_active(false);
                // The two share the conversation's top corner: opening one closes
                // the other, and the info panel's media pass stops with it.
                self.info_close();
                self.close_composer_layers();
                // A fresh bar starts at the first hit of what is already typed.
                self.search.current = None;
                self.run_find();
                self.focus_search(tx);
            }
            SearchMsg::Open => {
                self.search.open = true;
                self.search.find = false;
                // A live indexer pauses its /messages backfill while the layer
                // is up, so the reader's queries never queue behind it
                // (booplet-8id).
                self.backend.set_search_active(true);
                self.close_composer_layers();
                // The time window is measured from the moment the layer opened,
                // not from every keystroke.
                self.search.time_anchor = self.now;
                self.build_index();
                self.search.active = 0;
                self.run_global();
                self.focus_search(tx);
            }
            SearchMsg::Close => {
                self.cancel_history();
                self.search.find = false;
                self.search.open = false;
                self.search.current = None;
                self.search.rows.clear();
                // The layer is gone: a live indexer may resume its backfill.
                self.backend.set_search_active(false);
                self.composer.focused = true;
                tx.focus(ComposerKey::raw().as_str(), false);
            }
            SearchMsg::Changed => {
                self.search.active = 0;
                self.search.current = None;
                if self.search.find {
                    self.run_find();
                    // Typing is not a jump: the list follows, the reader stays put.
                    self.search.current = self.search.hits.first().map(|h| h.msg_id.clone());
                } else {
                    self.run_global();
                }
            }
            SearchMsg::Scope(scope) => {
                self.search.scope = scope;
                self.search.active = 0;
                self.run_global();
            }
            SearchMsg::FilterNetwork(network) => {
                // A second press on the active network clears it: one chip is
                // both the filter and its own off switch.
                self.search.network = if self.search.network == network {
                    None
                } else {
                    network
                };
                self.search.active = 0;
                self.persist_search_filters();
                self.run_global();
            }
            SearchMsg::FilterKind(kind) => {
                self.search.kind = if self.search.kind == kind {
                    ChatKind::Any
                } else {
                    kind
                };
                self.search.active = 0;
                self.persist_search_filters();
                self.run_global();
            }
            SearchMsg::FilterTime(time) => {
                self.search.time = if self.search.time == time {
                    TimeRange::Any
                } else {
                    time
                };
                // Picking a window starts it now, so "past day" means the day
                // before the press, not the day before some later keystroke.
                self.search.time_anchor = self.now;
                self.search.active = 0;
                self.persist_search_filters();
                self.run_global();
            }
            SearchMsg::Next => self.step_find(1, tx),
            SearchMsg::Prev => self.step_find(-1, tx),
            SearchMsg::Stop => self.stop_history(),
            SearchMsg::Jump(id) => self.jump_find(&id, tx),

            SearchMsg::Move(step) => {
                let n = self.search.rows.len();
                if n == 0 {
                    return;
                }
                let next = self.search.active as i32 + step;
                self.search.active = next.clamp(0, n as i32 - 1) as usize;
                if let Some(row) = self.search.rows.get(self.search.active) {
                    tx.scroll_into_view(crate::keys::SearchRowKey::new(row.key()).as_str());
                }
            }
            SearchMsg::Accept => self.accept_global(tx),
            SearchMsg::Pick(index) => {
                if index < self.search.rows.len() {
                    self.search.active = index;
                    self.accept_global(tx);
                }
            }
            SearchMsg::Older => {
                if self.search_older() {
                    self.compose_global_rows();
                }
            }
        }
    }

    /// Re-derive the find bar's hits when the timeline changed underneath it, and
    /// advance a synchronous history walk by one page. Called once per frame from
    /// `poll`; the timeline check is two cheap comparisons, so the bar follows a
    /// prepend without every timeline mutation having to know search exists.
    pub fn search_tick(&mut self) -> bool {
        if !self.search.find {
            return false;
        }
        let mut changed = false;
        if self.search.stamp != self.timeline_stamp() {
            self.run_find();
            changed = true;
        }
        if self.pump_history() {
            changed = true;
        }
        changed
    }

    fn timeline_stamp(&self) -> (String, usize, String) {
        (
            self.selected.clone(),
            self.timeline.len(),
            self.timeline
                .first()
                .map(|m| m.id.clone())
                .unwrap_or_default(),
        )
    }

    /// Open a search surface with its own field focused and the composer's
    /// surfaces out of the way, so typing goes to the query and nowhere else.
    fn close_composer_layers(&mut self) {
        self.picker.open = false;
        self.attach_menu = false;
        self.completion.close();
        self.composer.focused = false;
    }

    fn focus_search(&mut self, tx: &mut Tx) {
        self.search.query.focused = true;
        self.search.query.set_caret(self.search.query.text.len());
        let key = if self.search.find {
            FindInputKey::raw().to_string()
        } else {
            SearchInputKey::raw().to_string()
        };
        tx.focus(key, false);
    }

    /// Recompute the in-chat hits: the loaded timeline's matches, merged with
    /// whatever the history walk has already found.
    ///
    /// The loaded page is authoritative for messages it holds (an edit updates a
    /// snippet); walk-only hits stay. When the query or the chat changed, the old
    /// walk is cancelled and its hits dropped, and a new walk starts. When only
    /// the timeline changed (a prepend), the walk continues untouched, which is
    /// what keeps the current hit's id and place stable.
    fn run_find(&mut self) {
        let needle = self.search.query.text.trim().to_string();
        let chat = self.selected_chat().cloned();
        let keep_history = !needle.is_empty()
            && self.search.history.needle == needle
            && self.search.history.chat_id == self.selected
            && self.search.history.state != HistoryState::Idle;
        if !keep_history {
            self.cancel_history();
            self.search.hits.clear();
        }
        let mut hits = std::mem::take(&mut self.search.hits);
        if let Some(chat) = chat.as_ref()
            && !needle.is_empty()
        {
            merge_hits(
                &mut hits,
                search_hits::in_chat(chat, &self.timeline, &needle),
            );
        }
        self.search.hits = hits;
        self.search.stamp = self.timeline_stamp();
        if !keep_history && !needle.is_empty() {
            self.start_history(&needle);
        }
        let keep = self
            .search
            .current
            .as_deref()
            .is_some_and(|id| self.search.hits.iter().any(|h| h.msg_id == id));
        if !keep {
            self.search.current = self.search.hits.first().map(|h| h.msg_id.clone());
        }
    }

    /// Start a full-history walk for `needle` in the open chat, if the backend
    /// can. A live backend runs it on its own task and streams batches; the mock
    /// is pumped by [`AppState::search_tick`].
    fn start_history(&mut self, needle: &str) {
        if !self.backend.can_search_history() || self.selected.is_empty() {
            self.search.history.state = if needle.is_empty() {
                HistoryState::Idle
            } else {
                HistoryState::Unavailable
            };
            self.search.history.needle = needle.to_string();
            self.search.history.chat_id = self.selected.clone();
            return;
        }
        let id = self.search.next_search;
        self.search.next_search = self.search.next_search.wrapping_add(1).max(1);
        let request = Request {
            id,
            chat_id: self.selected.clone(),
            needle: needle.to_string(),
            max_hits: MAX_HISTORY_HITS,
        };
        let mock = !self.backend.is_live();
        self.search.history = History {
            state: HistoryState::Running,
            id,
            chat_id: self.selected.clone(),
            needle: needle.to_string(),
            scanned: 0,
            pages: 0,
            at_start: false,
            capped: false,
            cursor: self.timeline.first().map(|m| m.ts),
            walk: mock.then(|| Walk::new(request.clone())),
        };
        if !mock {
            self.backend.search_history(request);
        }
    }

    /// Abandon the walk (a new query, a chat switch, the bar closing). Hits stay
    /// in [`Search::hits`] until the caller clears them; the backend work stops.
    fn cancel_history(&mut self) {
        if self.search.history.state == HistoryState::Running {
            self.backend.cancel_search(self.search.history.id);
        }
        self.search.history = History::default();
    }

    /// Stop is the reader's choice: keep what was found, say where it stopped.
    fn stop_history(&mut self) {
        if self.search.history.state != HistoryState::Running {
            return;
        }
        self.backend.cancel_search(self.search.history.id);
        self.search.history.state = HistoryState::Stopped;
        self.search.history.walk = None;
    }

    /// Finish a walk: mark its end and release the walk state.
    fn finish_history(&mut self, at_start: bool, capped: bool) {
        let h = &mut self.search.history;
        h.state = HistoryState::Done;
        h.at_start = at_start;
        h.capped = capped;
        h.walk = None;
    }

    /// Advance a synchronous (mock) walk by one page. Live walks arrive as
    /// events instead. Returns whether anything changed.
    fn pump_history(&mut self) -> bool {
        if self.backend.is_live() || self.search.history.state != HistoryState::Running {
            return false;
        }
        let chat_id = self.search.history.chat_id.clone();
        let Some(chat) = self.chat(&chat_id).cloned() else {
            self.finish_history(true, false);
            return true;
        };
        let cursor = self
            .search
            .history
            .cursor
            .or_else(|| self.timeline.first().map(|m| m.ts))
            .unwrap_or_else(crate::util::now_secs);
        let rows = self.backend.older(&chat_id, cursor, search_history::PAGE);
        if rows.is_empty() {
            self.finish_history(true, false);
            return true;
        }
        let oldest = rows.iter().map(|m| m.ts).min().unwrap_or(cursor);
        let floor = self.backend.history_start(&chat_id);
        // Feed the shared walk, then merge only the new matches into the bar.
        let delta = self
            .search
            .history
            .walk
            .as_mut()
            .map(|walk| walk.feed(&rows))
            .unwrap_or_default();
        let scanned = self
            .search
            .history
            .walk
            .as_ref()
            .map(|walk| walk.scanned)
            .unwrap_or(rows.len());
        let hit_cap = self
            .search
            .history
            .walk
            .as_ref()
            .is_some_and(|walk| walk.done);
        self.search.history.pages += 1;
        self.search.history.scanned = scanned;
        self.search.history.cursor = Some(oldest);
        let needle = self.search.history.needle.clone();
        merge_hits(
            &mut self.search.hits,
            delta
                .iter()
                .filter_map(|m| Hit::make(&chat.id, &chat.name, m, &needle)),
        );
        // The loaded page grew? Keep the count readout honest without a jump.
        if self.search.hits.len() >= MAX_HISTORY_HITS || hit_cap {
            self.finish_history(false, self.search.hits.len() >= MAX_HISTORY_HITS);
            return true;
        }
        if floor.is_some_and(|floor| oldest <= floor) {
            self.finish_history(true, false);
            return true;
        }
        if self.search.history.pages >= MAX_HISTORY_PAGES {
            self.finish_history(false, false);
        }
        true
    }

    /// Apply one batch from a live walk. A batch for a superseded search, another
    /// chat or after Stop is dropped: the drill is by id, never by "the latest".
    /// Returns whether the bar changed (the caller settles the frame).
    pub fn apply_history_batch(&mut self, batch: Batch) -> bool {
        if !self.search.find
            || batch.search_id != self.search.history.id
            || batch.chat_id != self.selected
            || batch.chat_id != self.search.history.chat_id
        {
            return false;
        }
        if self.search.history.state != HistoryState::Running {
            return false;
        }
        let Some(chat) = self.chat(&batch.chat_id).cloned() else {
            return false;
        };
        let needle = self.search.history.needle.clone();
        merge_hits(
            &mut self.search.hits,
            batch
                .hits
                .iter()
                .filter_map(|m| Hit::make(&chat.id, &chat.name, m, &needle)),
        );
        self.search.history.scanned = batch.scanned;
        if batch.done || batch.at_start {
            self.finish_history(batch.at_start, self.search.hits.len() >= MAX_HISTORY_HITS);
            // A batch can complete the first page's list; keep "current" valid.
            if self
                .search
                .current
                .as_deref()
                .is_some_and(|id| self.search.hits.iter().all(|h| h.msg_id != id))
            {
                self.search.current = self.search.hits.first().map(|h| h.msg_id.clone());
            }
            self.search.stamp = self.timeline_stamp();
        }
        true
    }

    /// Step to the next/previous hit, wrapping at the ends (Safari's behaviour)
    /// and gliding there: `scroll_center` mounts a virtual row first and the
    /// glide runs on Rune's scroll spring, so a hit three screens up arrives as
    /// a movement, not a cut.
    fn step_find(&mut self, step: i32, tx: &mut Tx) {
        let n = self.search.hits.len();
        if n == 0 {
            return;
        }
        let next = match self.search.position() {
            Some(i) => (i as i32 + step).rem_euclid(n as i32) as usize,
            None if step >= 0 => 0,
            None => n - 1,
        };
        let Some(hit) = self.search.hits.get(next) else {
            return;
        };
        let id = hit.msg_id.clone();
        self.search.current = Some(id.clone());
        self.jump_to_message(&id, tx);
    }

    /// A click on a hit row: make it current and go there.
    fn jump_find(&mut self, msg_id: &str, tx: &mut Tx) {
        if self.search.hits.iter().all(|h| h.msg_id != msg_id) {
            return;
        }
        self.search.current = Some(msg_id.to_string());
        self.jump_to_message(msg_id, tx);
    }

    /// Scroll a message into the middle of the viewport and ring it, so the eye
    /// finds what the scroll moved.
    ///
    /// A hit can be older than anything loaded. The mock pages back to it
    /// synchronously (the same page chain the history walk used, so the ids
    /// match); a live backend asks for a context window around it, because
    /// paging every message between here and there would be slow and would load
    /// history the reader never asked to see.
    fn jump_to_message(&mut self, msg_id: &str, tx: &mut Tx) {
        if self.timeline.iter().any(|m| m.id == msg_id) {
            tx.scroll_center(MessageRowKey::new(msg_id).as_str());
            self.flash_message(msg_id);
            return;
        }
        if self.backend.is_live() {
            self.pending_context = Some(msg_id.to_string());
            self.backend.request_context(&self.selected, msg_id);
            return;
        }
        if self.load_until(msg_id) {
            tx.scroll_center(MessageRowKey::new(msg_id).as_str());
            self.flash_message(msg_id);
        } else {
            self.toast("That message is not in the loaded history".into());
        }
    }

    /// Page the mock's history back until `msg_id` is loaded or the room starts.
    /// Bypasses [`MAX_PAGES`]: that cap is the scroll's (one page per gesture),
    /// while a jump must reach a message the user explicitly picked. It also
    /// leaves the scroll's page count alone, so later scrolls still page.
    fn load_until(&mut self, msg_id: &str) -> bool {
        let chat_id = self.selected.clone();
        let floor = self.backend.history_start(&chat_id);
        let mut cursor = self
            .timeline
            .first()
            .map(|m| m.ts)
            .unwrap_or_else(crate::util::now_secs);
        let mut guard = 0;
        while self.timeline.iter().all(|m| m.id != msg_id) && guard < MAX_HISTORY_PAGES {
            guard += 1;
            let mut rows = self.backend.older(&chat_id, cursor, search_history::PAGE);
            if rows.is_empty() {
                break;
            }
            // `older` answers newest-first; the timeline is oldest-first.
            rows.reverse();
            let oldest = rows.first().map(|m| m.ts).unwrap_or(cursor);
            self.timeline.splice(0..0, rows);
            cursor = oldest;
            if floor.is_some_and(|floor| oldest <= floor) {
                break;
            }
        }
        self.timeline.iter().any(|m| m.id == msg_id)
    }

    /// Build the mock message index the global layer scans. Never built on a
    /// live backend: the mock's bodies would be a fabrication there. A live
    /// build answers message search from the persistent local index
    /// (booplet-2th) instead.
    fn build_index(&mut self) {
        #[cfg(feature = "live")]
        {
            self.search.index = Vec::new();
        }
        #[cfg(not(feature = "live"))]
        {
            self.search.index = if self.backend.is_live() {
                Vec::new()
            } else {
                search_hits::index(&self.chats, GLOBAL_CHATS)
            };
        }
    }

    /// Recompute the global result list: chat hits, then message hits newest
    /// first. The open chat's loaded timeline is authoritative for the rows it
    /// holds (local echoes, fresh edits); the backend's index adds the rest. Both
    /// are merged by message id, so a message the index saw yesterday and the
    /// timeline shows today is one row.
    fn run_global(&mut self) {
        self.request_messages();
        self.compose_global_rows();
    }

    /// The filter set the backend is asked for. The time chip is turned into an
    /// absolute bound here, once per query, so a page and its continuation use
    /// the same instant.
    pub fn search_filters(&self) -> global_search::Filters {
        global_search::Filters {
            network: self.search.network,
            dm: self.search.kind.dm(),
            since_ts: self
                .search
                .time
                .since_secs(self.search.time_anchor)
                .map(|secs| secs.saturating_mul(1000)),
        }
    }

    /// Whether a chat survives the layer's network and DM/group filters.
    fn chat_matches_kind_filters(&self, chat: &Chat) -> bool {
        self.search
            .network
            .is_none_or(|network| chat.network == network)
            && self.search.kind.matches(chat)
    }

    /// Whether a chat row survives every filter. A chat's own clock is its newest
    /// activity (`Chat::ts`); a *message* row is bounded by its own timestamp in
    /// the scan, so an old chat can still show a recent message.
    pub fn chat_matches_filters(&self, chat: &Chat) -> bool {
        self.chat_matches_kind_filters(chat)
            && self
                .search
                .time
                .since_secs(self.search.time_anchor)
                .is_none_or(|since| chat.ts >= since)
    }

    /// Ask the backend's index for a page when the query (or the scope) needs
    /// one. A backend without an index (the mock, or a live session whose index
    /// has not opened yet) is left to the in-memory path.
    fn request_messages(&mut self) {
        if !self.backend.can_search_messages() {
            self.search.remote = Remote::default();
            return;
        }
        let needle = self.search.query.text.trim().to_string();
        if needle.is_empty() {
            self.search.remote = Remote::default();
            return;
        }
        if self.search.scope == Scope::Chats {
            // The messages are not shown; keep a ready list for when the reader
            // switches back to All/Messages, but never leave a stale needle or
            // a stale filter set behind it.
            if self.search.remote.needle != needle
                || self.search.remote.filters != self.search_filters()
            {
                self.search.remote = Remote::default();
            }
            return;
        }
        let filters = self.search_filters();
        let same_query =
            self.search.remote.needle == needle && self.search.remote.filters == filters;
        if same_query
            && matches!(
                self.search.remote.state,
                IndexState::Running | IndexState::Ready
            )
        {
            return;
        }
        let generation = self.search.next_index;
        self.search.next_index = self.search.next_index.wrapping_add(1).max(1);
        self.search.remote = Remote {
            state: IndexState::Running,
            generation,
            needle: needle.clone(),
            filters,
            ..Remote::default()
        };
        self.backend.search_messages(global_search::Request {
            generation,
            needle,
            after: None,
            limit: GLOBAL_MESSAGE_ROWS,
            filters,
        });
    }

    /// The "search older" continuation: one more page below the cursor, with the
    /// filters the list was requested with — never the chips' current state, so
    /// a page can never mix two filter sets. A chip change has already replaced
    /// `remote` (new generation, no cursor), so a stale continuation cannot run.
    fn search_older(&mut self) -> bool {
        let Some(next) = self.search.remote.next.clone() else {
            return false;
        };
        if self.search.remote.state == IndexState::Running {
            return false;
        }
        let needle = self.search.query.text.trim().to_string();
        if needle.is_empty() || needle != self.search.remote.needle {
            return false;
        }
        self.search.remote.state = IndexState::Running;
        self.backend.search_messages(global_search::Request {
            generation: self.search.remote.generation,
            needle,
            after: Some(next),
            limit: GLOBAL_MESSAGE_ROWS,
            filters: self.search.remote.filters,
        });
        true
    }

    fn compose_global_rows(&mut self) {
        let needle = self.search.query.text.trim().to_string();
        let filtered = !self.search.filters_any();
        let mut rows: Vec<Row> = Vec::new();
        if self.search.scope != Scope::Messages {
            let hits = if filtered {
                search_hits::chats_where(&self.chats, &needle, GLOBAL_CHAT_ROWS, |chat| {
                    self.chat_matches_filters(chat)
                })
            } else {
                search_hits::chats(&self.chats, &needle, GLOBAL_CHAT_ROWS)
            };
            rows.extend(hits.into_iter().map(Row::Chat));
        }
        let mut more = false;
        if self.search.scope != Scope::Chats && !needle.is_empty() {
            let since = self.search.time.since_secs(self.search.time_anchor);
            // Index hits first, then the loaded page over them: the page is the
            // authoritative copy of an edited body.
            let mut messages: Vec<Hit> = self.search.remote.hits.clone();
            if let Some(chat) = self.selected_chat()
                && (!filtered || self.chat_matches_kind_filters(chat))
            {
                merge_hits(
                    &mut messages,
                    search_hits::in_chat(chat, &self.timeline, &needle)
                        .into_iter()
                        .filter(|hit| since.is_none_or(|since| hit.ts >= since))
                        .take(GLOBAL_MESSAGE_ROWS),
                );
            }
            if self.backend.can_search_messages() {
                more = self.search.remote.next.is_some();
            } else {
                // The mock's in-memory index has no columns to filter in SQL, so
                // narrow it by its chat's row and its own timestamp before the
                // matcher runs (the same bounds the index applies in SQL).
                let narrowed: Vec<Indexed>;
                let index: &[Indexed] = if filtered {
                    narrowed = self
                        .search
                        .index
                        .iter()
                        .filter(|row| {
                            self.chat(&row.chat_id)
                                .is_some_and(|chat| self.chat_matches_kind_filters(chat))
                                && since.is_none_or(|since| row.ts >= since)
                        })
                        .cloned()
                        .collect();
                    &narrowed
                } else {
                    &self.search.index
                };
                merge_hits(
                    &mut messages,
                    search_hits::messages(
                        index,
                        &needle,
                        Some(self.selected.as_str()),
                        GLOBAL_MESSAGE_ROWS,
                    ),
                );
            }
            messages.truncate(GLOBAL_MESSAGE_ROWS);
            rows.extend(messages.into_iter().map(Row::Message));
            if more {
                rows.push(Row::Older);
            }
        }
        rows.truncate(GLOBAL_CHAT_ROWS + GLOBAL_MESSAGE_ROWS_WITH_OLDER);
        self.search.rows = rows;
        let n = self.search.rows.len();
        if n == 0 {
            self.search.active = 0;
        } else {
            self.search.active = self.search.active.min(n - 1);
        }
    }

    /// Apply one page from the backend's local index (booplet-2th). A batch for
    /// a superseded generation or a different needle is dropped: typing is
    /// cancelled by superseding, never by arriving late.
    pub fn apply_global_batch(&mut self, batch: global_search::Batch) -> bool {
        if batch.generation != self.search.remote.generation {
            return false;
        }
        if batch.needle.trim() != self.search.query.text.trim() {
            return false;
        }
        if self.search.remote.state == IndexState::Idle {
            return false;
        }
        merge_hits(&mut self.search.remote.hits, batch.hits);
        self.search.remote.scanned = self.search.remote.scanned.saturating_add(batch.scanned);
        self.search.remote.next = batch.next;
        self.search.remote.state = IndexState::Ready;
        self.compose_global_rows();
        true
    }

    /// Open the selected global result: a chat, or a message in some chat. A
    /// message may be older than the open chat's first page, so the jump loads
    /// pages until it is there — the viewport's `scroll_anchor` keeps the reader
    /// where they were for each prepend, and only the final glide moves them.
    fn accept_global(&mut self, tx: &mut Tx) {
        let Some(row) = self.search.rows.get(self.search.active).cloned() else {
            return;
        };
        match row {
            Row::Chat(hit) => {
                self.update(AppMsg::Search(SearchMsg::Close), tx);
                self.update(AppMsg::Select(hit.chat_id), tx);
            }
            Row::Message(hit) => {
                self.update(AppMsg::Search(SearchMsg::Close), tx);
                self.goto_message(&hit.chat_id, &hit.msg_id, tx);
            }
            Row::Older => {
                if self.search_older() {
                    self.compose_global_rows();
                }
            }
        }
    }

    /// Switch to `chat_id`, then jump to `msg_id`. A message may be older than
    /// the open chat's first page; the jump either pages back to it (mock) or
    /// opens a context window around it (live).
    fn goto_message(&mut self, chat_id: &str, msg_id: &str, tx: &mut Tx) {
        if self.selected != chat_id {
            self.update(AppMsg::Select(chat_id.to_string()), tx);
        }
        self.jump_to_message(msg_id, tx);
    }

    /// The find bar's result rows, oldest first, as (key, hit) pairs the view
    /// draws. Capped at what the card can show; the count says the rest.
    pub fn find_rows(&self, limit: usize) -> Vec<&Hit> {
        self.search.hits.iter().take(limit).collect()
    }

    /// The key of a hit row in the find bar.
    pub fn find_row_key(hit: &Hit) -> String {
        FindHitKey::new(&hit.msg_id).into()
    }
}
