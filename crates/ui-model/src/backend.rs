//! The backend boundary, in plain data.
//!
//! A backend is a *source*: it produces chat rows, timeline pages and events.
//! It never owns UI state. The one exception is the mock's send path: the app
//! appends its own local echo, then tells the mock to remember it so reopening
//! the chat keeps it. That keeps the Rune state model single-owner.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use crate::live_diff::TimelineChange;
use crate::model::{Account, Chat, MediaSpec, Msg};

/// The UI's wake handle: a background thread calls it when it has queued work
/// for `AppSpec::poll` to drain. Rune hands one out in `AppSpec::setup`; the
/// backend stores it so a live event wakes a resting window instead of the UI
/// polling on a timer (the idle-CPU fix, P8).
pub type WakeFn = Arc<dyn Fn() + Send + Sync>;

/// One media blob the UI wants fetched, at a display size.
///
/// `key` is the texture-cache key ([`MediaSpec::cache_key`]), computed by the
/// UI's planner (which owns the pixel sizes and the de-duplication), so the
/// result and the request that caused it always agree.
#[derive(Clone, Debug)]
pub struct MediaRequest {
    pub key: String,
    pub spec: MediaSpec,
    /// Display size in device pixels: a thumbnail is requested at this size.
    pub px: u32,
}

/// An incremental inbox change, so a sync does not rebuild 1,000 rows.
#[derive(Clone, Debug)]
pub enum ChatDiff {
    /// Warm start or a full re-read.
    Reset(Vec<Chat>),
    Added(Chat),
    Set(Chat),
    Remove(String),
}

/// Everything a live backend needs to tell the UI. Plain values only: this is
/// the one channel between the Matrix thread and the UI thread.
#[derive(Clone, Debug)]
pub enum BackendEvent {
    ChatsReset(Vec<Chat>),
    ChatDiffs(Vec<ChatDiff>),
    Accounts(Vec<Account>),
    SessionReady {
        account_name: String,
    },
    TimelineReset {
        chat_id: String,
        rows: Vec<Msg>,
    },
    /// Incremental changes to the open room's visible rows (inserts, removes,
    /// in-place updates, delivery ticks). The live adapter sends these instead
    /// of re-sending the page for every sync batch.
    TimelineChanges {
        chat_id: String,
        changes: Vec<TimelineChange>,
    },
    TimelineAppend {
        chat_id: String,
        msg: Msg,
    },
    /// Who is typing in a room, from Matrix's ephemeral `m.typing` list, mapped
    /// to display names. An empty list clears the row. Receiving only: this
    /// client never sends a typing notice.
    Typing {
        chat_id: String,
        names: Vec<String>,
    },
    /// Older history prepended *after* a backend-driven load (the view keeps
    /// its reader anchor via `scroll_anchor`).
    TimelinePrepend {
        chat_id: String,
        rows: Vec<Msg>,
    },
    /// A media blob arrived: `key` is the [`MediaRequest::key`] that asked for
    /// it, and the bytes are still encoded (JPEG/PNG/WebP/HEIC); the UI decodes
    /// them on Rune's image worker. Only ever sent for a request the UI made, so
    /// a row that scrolled away (and was cancelled) cannot arrive late and
    /// overwrite anything.
    Media {
        key: String,
        bytes: Arc<[u8]>,
    },
    /// A media fetch failed. The UI remembers the key and does not retry it
    /// while the room is open (a broken blob must not be a request loop).
    MediaFailed {
        key: String,
    },
    /// A non-fatal notice for the status line (sync warnings, decryption gaps).
    Notice(String),
    /// The stored session could not be opened; the UI should show onboarding.
    NeedsLogin(Option<String>),
    /// A composed message was refused before it reached the timeline (P12): no
    /// local echo exists, so the UI puts the text back in the composer instead
    /// of losing it. Only a live-send build can emit this.
    SendRejected {
        chat_id: String,
        body: String,
    },
}

pub trait Backend {
    /// Human name for the header/badge: `mock`, `live`.
    fn label(&self) -> &str;

    fn is_live(&self) -> bool {
        false
    }

    /// Whether the composer may send at all. The live adapter returns false
    /// unless the `live-send` feature is compiled in; the mock is true.
    fn can_send(&self) -> bool {
        false
    }

    fn account_name(&self) -> String {
        "Beeper".to_string()
    }

    /// A snapshot of the inbox at startup.
    fn chats(&self) -> Vec<Chat>;

    fn accounts(&self) -> Vec<Account> {
        Vec::new()
    }

    /// The newest page of a chat's timeline.
    fn open_chat(&self, chat_id: &str) -> Vec<Msg>;

    /// One page of history strictly older than `before_ts`.
    fn older(&self, _chat_id: &str, _before_ts: i64, _limit: usize) -> Vec<Msg> {
        Vec::new()
    }

    /// Ask a live backend to open a room (the timeline arrives as
    /// [`BackendEvent::TimelineReset`]). The mock is synchronous and returns
    /// its page via [`Backend::open_chat`].
    fn request_chat(&self, _chat_id: &str) {}

    /// Ask for a page of older history; the live adapter answers with
    /// [`BackendEvent::TimelinePrepend`].
    fn request_older(&self, _chat_id: &str, _limit: usize) {}

    /// Hand a composed message to the backend. The UI owns the local echo; the
    /// mock only records that the send was accepted, and a live backend returns
    /// false unless the off-by-default `live-send` feature compiled an outgoing
    /// path (P12). The whole call site is gated by `AppState::can_compose`,
    /// which is false for live builds without `live-send`.
    fn send(&self, _chat_id: &str, _body: &str) -> bool {
        false
    }

    /// Whether an outgoing message's local echo arrives from the backend's own
    /// timeline instead of being created by the UI. matrix-sdk-ui appends the
    /// echo (and moves it `Sending → Sent → Failed`) on a live-send build; the
    /// mock is synchronous, so the UI makes its own echo.
    fn echoes_via_timeline(&self) -> bool {
        false
    }

    /// Send text, optionally as a reply, on the backend's outgoing path.
    ///
    /// The default keeps the mock's local-echo acceptance (`send`); only a
    /// `live-send` live backend implements a Matrix send, and the UI reaches
    /// this method through `ui-rune::send_live` (the one gated call site).
    fn send_with_reply(&self, chat_id: &str, body: &str, _reply_to: Option<&str>) -> bool {
        self.send(chat_id, body)
    }

    /// Retry the failed local echo identified by `txn_id` in place (same
    /// transaction id, so the homeserver de-duplicates it). `body`/`reply_to`
    /// are the row's own content, used only by a live-send fallback that has to
    /// re-queue instead of unwedging. Live-send only; the mock retries by
    /// restarting its own tick walk.
    fn retry_send(
        &self,
        _chat_id: &str,
        _txn_id: &str,
        _body: &str,
        _reply_to: Option<&str>,
    ) -> bool {
        false
    }

    /// Local-only reaction toggle (mock). Live returns false: the account is
    /// read-only by policy.
    fn react(&self, _chat_id: &str, _msg_id: &str, _emoji: &str) -> bool {
        false
    }

    /// Local-only edit/redaction (mock). Live returns false.
    fn edit(&self, _chat_id: &str, _msg_id: &str, _body: &str) -> bool {
        false
    }

    fn redact(&self, _chat_id: &str, _msg_id: &str) -> bool {
        false
    }

    /// Take the event channel once (live only).
    fn take_events(&self) -> Option<Receiver<BackendEvent>> {
        None
    }

    /// Install the UI's wake handle (see [`WakeFn`]). A backend that queues
    /// events calls it after each one, so `poll` runs on arrival rather than on
    /// a timer. The default is for backends without a background thread.
    fn set_waker(&self, _waker: WakeFn) {}

    /// Lazily fetch an avatar; the UI calls this when a row is first mounted.
    fn request_avatar(&self, _chat_id: &str, _px: u32) {}

    /// Ask for one media blob. The result arrives as
    /// [`BackendEvent::Media`] (or [`BackendEvent::MediaFailed`]) carrying the
    /// request's key. The default does nothing: the mock paints its own
    /// procedural photos.
    fn request_media(&self, _request: MediaRequest) {}

    /// Drop a request the UI no longer wants (its row scrolled out of view, or
    /// the chat was left). Cancelling a key that already finished is a no-op.
    fn cancel_media(&self, _key: &str) {}
}
