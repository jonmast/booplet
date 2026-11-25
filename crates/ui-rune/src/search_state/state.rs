//! The search request/row shapes and the index-status/remote state (booplet-8zm).

use booplet_ui_model::global_search;

use super::*;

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
