//! The in-chat history walk's UI state (booplet-8zm).
//!
//! The cancellable walk itself is `booplet_ui_model::search_history`; this is
//! what the find bar shows while it runs: progress, the cancel handle and the
//! state the next batch replaces.

use super::*;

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
