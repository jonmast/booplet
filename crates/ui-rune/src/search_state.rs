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
//! ## The chord belongs to P7
//!
//! `shortcuts::ROWS` owns Ctrl+F (it maps to the quick switcher today). These
//! messages are the entry points it needs: `AppMsg::Search(SearchMsg::FindInChat)`
//! for Ctrl+F and `AppMsg::Search(SearchMsg::Open)` for a global search. The find
//! bar closes on Escape from its own field (the field always keeps focus, as the
//! composer's picker does), so the bar works today without touching the table.

use rune::{TextEdit, Tx};

use crate::app::{AppMsg, AppState, MAX_PAGES};
use crate::keys::{ComposerKey, FindHitKey, FindInputKey, MessageRowKey, SearchInputKey};
use crate::search_hits::{self, ChatHit, Hit, Indexed};

/// How many chats the global index covers (mock only).
pub const GLOBAL_CHATS: usize = 40;
/// How many chats and messages one global result list shows.
pub const GLOBAL_CHAT_ROWS: usize = 4;
pub const GLOBAL_MESSAGE_ROWS: usize = 10;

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
    /// Next / previous hit in the chat (Enter / Shift+Enter, or the arrows).
    Next,
    Prev,
    /// Jump to one hit by message id (a click on a result row).
    Jump(String),
    /// Move the global selection by ±1.
    Move(i32),
    /// Open the selected global result.
    Accept,
    /// Open result `index` (a click on a row).
    Pick(usize),
}

/// One row of the global result list.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Chat(ChatHit),
    Message(Hit),
}

impl Row {
    /// The element key. Prefixed by kind so a chat and a message can never
    /// collide (both are ids, and a message id may start with a chat id).
    pub fn key(&self) -> String {
        match self {
            Row::Chat(hit) => format!("chat-{}", hit.chat_id),
            Row::Message(hit) => format!("msg-{}", hit.msg_id),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Row::Chat(hit) => &hit.name,
            Row::Message(hit) => &hit.chat_name,
        }
    }
}

/// The search surfaces' whole state.
pub struct Search {
    /// The global layer is up.
    pub open: bool,
    /// The in-chat find bar is up.
    pub find: bool,
    pub scope: Scope,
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
    /// What `hits` was computed from: (chat id, timeline length, first id). A
    /// change re-derives the list on the next frame instead of at every one of
    /// the timeline's mutation sites.
    pub stamp: (String, usize, String),
}

impl Search {
    pub fn new() -> Search {
        let mut query = TextEdit::new("");
        query.focused = true;
        Search {
            open: false,
            find: false,
            scope: Scope::All,
            query,
            hits: Vec::new(),
            current: None,
            rows: Vec::new(),
            active: 0,
            index: Vec::new(),
            stamp: (String::new(), 0, String::new()),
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
            return "No results".to_string();
        }
        match self.position() {
            Some(i) => format!("{} of {}", i + 1, n),
            None => format!("{n} results"),
        }
    }

    /// The hit the arrows are on.
    pub fn current_hit(&self) -> Option<&Hit> {
        let current = self.current.as_deref()?;
        self.hits.iter().find(|h| h.msg_id == current)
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
                // The two share the conversation's top corner: opening one closes
                // the other, whichever control asked.
                self.info_open = false;
                self.close_composer_layers();
                // A fresh bar starts at the first hit of what is already typed.
                self.search.current = None;
                self.run_find();
                self.focus_search(tx);
            }
            SearchMsg::Open => {
                self.search.open = true;
                self.search.find = false;
                self.close_composer_layers();
                self.build_index();
                self.search.active = 0;
                self.run_global();
                self.focus_search(tx);
            }
            SearchMsg::Close => {
                self.search.find = false;
                self.search.open = false;
                self.search.current = None;
                self.search.rows.clear();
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
            SearchMsg::Next => self.step_find(1, tx),
            SearchMsg::Prev => self.step_find(-1, tx),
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
        }
    }

    /// Re-derive the find bar's hits when the timeline changed underneath it.
    /// Called once per frame from `poll`; the check is two cheap comparisons, so
    /// the bar follows a prepend without every timeline mutation having to know
    /// search exists.
    pub fn search_tick(&mut self) -> bool {
        if !self.search.find {
            return false;
        }
        if self.search.stamp == self.timeline_stamp() {
            return false;
        }
        self.run_find();
        true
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

    /// Recompute the in-chat hits. Keeps the current hit when it is still a hit,
    /// so a prepend updates the count without moving the reader.
    fn run_find(&mut self) {
        let needle = self.search.query.text.clone();
        let hits = match self.selected_chat() {
            Some(chat) if !needle.trim().is_empty() => {
                search_hits::in_chat(chat, &self.timeline, &needle)
            }
            _ => Vec::new(),
        };
        self.search.stamp = self.timeline_stamp();
        self.search.hits = hits;
        let keep = self
            .search
            .current
            .as_deref()
            .is_some_and(|id| self.search.hits.iter().any(|h| h.msg_id == id));
        if !keep {
            self.search.current = self.search.hits.first().map(|h| h.msg_id.clone());
        }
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
    fn jump_to_message(&mut self, msg_id: &str, tx: &mut Tx) {
        if self.timeline.iter().all(|m| m.id != msg_id) {
            // The list and the timeline disagree (a reset between the frame and
            // the press): say so rather than scrolling somewhere else.
            self.toast("That message left the timeline".into());
            return;
        }
        tx.scroll_center(MessageRowKey::new(msg_id).as_str());
        self.flash_message(msg_id);
    }

    /// Build the mock message index the global layer scans. Never built on a
    /// live backend: the mock's bodies would be a fabrication there, and a live
    /// build's message results come from the open chat's real timeline.
    fn build_index(&mut self) {
        #[cfg(feature = "live")]
        {
            // No mock bodies exist in a live build; message results come from
            // the open chat's loaded timeline only.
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

    fn run_global(&mut self) {
        let needle = self.search.query.text.clone();
        let mut rows: Vec<Row> = Vec::new();
        if self.search.scope != Scope::Messages {
            for hit in search_hits::chats(&self.chats, &needle, GLOBAL_CHAT_ROWS) {
                rows.push(Row::Chat(hit));
            }
        }
        if self.search.scope != Scope::Chats && !needle.trim().is_empty() {
            // The open chat's loaded timeline first: it is the authoritative copy
            // (it carries local echoes and edits), and it is what a jump can
            // actually reach without a page load.
            if let Some(chat) = self.selected_chat() {
                let here: Vec<Hit> = search_hits::in_chat(chat, &self.timeline, &needle)
                    .into_iter()
                    .take(GLOBAL_MESSAGE_ROWS)
                    .collect();
                rows.append(&mut here.into_iter().map(Row::Message).collect());
            }
            let elsewhere = search_hits::messages(
                &self.search.index,
                &needle,
                Some(self.selected.as_str()),
                GLOBAL_MESSAGE_ROWS,
            );
            rows.append(&mut elsewhere.into_iter().map(Row::Message).collect());
        }
        let rooms = GLOBAL_CHAT_ROWS + 2 * GLOBAL_MESSAGE_ROWS;
        rows.truncate(rooms);
        self.search.rows = rows;
        let n = self.search.rows.len();
        if n == 0 {
            self.search.active = 0;
        } else {
            self.search.active = self.search.active.min(n - 1);
        }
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
        }
    }

    /// Switch to `chat_id`, load history until `msg_id` is in the timeline, then
    /// glide to it. Mock only for the loading part: the live adapter answers a
    /// page asynchronously, so there the jump stops at what is already loaded.
    fn goto_message(&mut self, chat_id: &str, msg_id: &str, tx: &mut Tx) {
        if self.selected != chat_id {
            self.update(AppMsg::Select(chat_id.to_string()), tx);
        }
        let mut guard = 0;
        while self.timeline.iter().all(|m| m.id != msg_id)
            && !self.backend.is_live()
            && self.pages < MAX_PAGES
            && guard < MAX_PAGES
        {
            guard += 1;
            self.update(AppMsg::LoadOlder, tx);
        }
        if self.timeline.iter().any(|m| m.id == msg_id) {
            tx.scroll_center(MessageRowKey::new(msg_id).as_str());
            self.flash_message(msg_id);
        } else {
            self.toast("That message is not in the loaded history".into());
        }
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
