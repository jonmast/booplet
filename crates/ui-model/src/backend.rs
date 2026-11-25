//! The backend boundary, in plain data.
//!
//! A backend is a *source*: it produces chat rows, timeline pages and events.
//! It never owns UI state. The one exception is the mock's send path: the app
//! appends its own local echo, then tells the mock to remember it so reopening
//! the chat keeps it. That keeps the Rune state model single-owner.

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use crate::live_diff::TimelineChange;
use crate::model::{Account, Avatar, Chat, MediaSpec, Member, Msg};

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

/// One streamed save of an attachment's **original** (booplet-nhu).
///
/// A file attachment can be hundreds of megabytes, so it is never fetched as a
/// blob: the backend writes the bytes to `part` as they arrive and the UI
/// renames the finished file into Downloads (it owns the name and the
/// collision rule). A backend that cannot stream may ignore the request.
#[derive(Clone, Debug)]
pub struct SaveMediaRequest {
    /// The request's key; every event about this save carries it.
    pub key: String,
    pub spec: MediaSpec,
    /// The temporary file the backend writes. It creates (or truncates) it,
    /// streams the decrypted original into it, and removes it on failure or
    /// cancellation. The UI removes it if it is left behind.
    pub part: std::path::PathBuf,
}

/// The upload budget a backend reports when it has no server value to quote.
/// The UI stages against the same number (from `Backend::max_upload_size`).
pub const DEFAULT_MAX_UPLOAD: u64 = 50 * 1024 * 1024;

/// One attachment upload handed to a backend.
///
/// Plain data, like [`MediaRequest`]: the UI owns the staged file (a picked
/// path or a pasted PNG's bytes), the caption and the transaction id, and the
/// live adapter turns it into one queued media event. The caption is an
/// [`Outgoing`] so an `@` mention in it keeps its pill ranges (the transport
/// builds the same `formatted_body`/`m.mentions` pair a text send carries); its
/// `reply_to` is unused — the media event's relation is this request's
/// `reply_to`. The mock never uploads.
#[derive(Clone, Debug)]
pub struct AttachmentRequest {
    pub chat_id: String,
    pub name: String,
    pub mime: String,
    pub path: Option<std::path::PathBuf>,
    pub bytes: Option<Arc<[u8]>>,
    pub caption: Option<Outgoing>,
    pub reply_to: Option<String>,
    /// The UI's transaction id, so the local echo and a retry name one attempt.
    pub txn: String,
}

/// A composed message ready for a backend's outgoing path.
///
/// `body` is the plain-text fallback, with each mention's display name in
/// place. `pills` names the byte ranges that are mentions, so the live write
/// path can build `formatted_body` (`matrix.to` anchors) and
/// `m.mentions.user_ids` from the same ranges the composer drew. A backend
/// without a rich path only reads `body`, which is why the display name is
/// there in the first place.
#[derive(Clone, PartialEq, Debug)]
pub struct Outgoing {
    pub body: String,
    pub pills: Vec<booplet_core::mentions::PillRange>,
    pub reply_to: Option<String>,
}

impl Outgoing {
    /// A message with no mentions.
    pub fn plain(body: impl Into<String>, reply_to: Option<String>) -> Outgoing {
        Outgoing {
            body: body.into(),
            pills: Vec::new(),
            reply_to,
        }
    }

    /// A message with mention ranges on `body`.
    pub fn with_mentions(
        body: impl Into<String>,
        pills: Vec<booplet_core::mentions::PillRange>,
        reply_to: Option<String>,
    ) -> Outgoing {
        let body = body.into();
        let pills = booplet_core::mentions::clamp_pills(&body, &pills);
        Outgoing {
            body,
            pills,
            reply_to,
        }
    }

    /// Whether the event should carry the rich shape at all.
    pub fn has_mentions(&self) -> bool {
        !self.pills.is_empty()
    }

    /// `m.mentions.user_ids`, de-duplicated in body order.
    pub fn user_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for pill in &self.pills {
            if !out.contains(&pill.user_id) {
                out.push(pill.user_id.clone());
            }
        }
        out
    }
}

/// One step of the Beeper sign-in, handed from the sign-in sheet to a live
/// backend: email → emailed code → recovery code (or skip).
///
/// The code and the recovery code are secrets: `Debug` never prints them, and
/// the backend only forwards them to Beeper / the key store.
#[derive(Clone, PartialEq, Eq)]
pub enum AuthRequest {
    /// Ask Beeper to email a 6-digit code to this address.
    Email(String),
    /// The emailed code. Success replaces any stored session.
    Code(String),
    /// Unlock encrypted messages: right after a sign-in, or for the session
    /// that is already open.
    Recovery(String),
    /// Finish a sign-in without the recovery code.
    SkipRecovery,
}

impl std::fmt::Debug for AuthRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AuthRequest::Email(_) => f.write_str("Email(…)"),
            AuthRequest::Code(_) => f.write_str("Code(<redacted>)"),
            AuthRequest::Recovery(_) => f.write_str("Recovery(<redacted>)"),
            AuthRequest::SkipRecovery => f.write_str("SkipRecovery"),
        }
    }
}

/// What a live backend reports back about an [`AuthRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthEvent {
    /// Beeper sent the code; the sheet moves to the code step.
    CodeSent,
    /// Beeper refused the code; `retries` is Beeper's own count, when it sent one.
    CodeRejected { retries: Option<String> },
    /// The account is signed in and stored; encrypted messages need the
    /// recovery code (or a skip) before the session starts.
    NeedsRecovery { recovery_enabled: bool },
    /// Signed in (or unlocked). The inbox arrives as the usual events.
    SignedIn { message: Option<String> },
    /// The current step failed; the sheet stays where it is and shows this.
    Failed(String),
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
    /// The server's fully-read position for the page about to arrive: the event
    /// id of the newest visible row at or before matrix-sdk's read marker.
    ///
    /// Sent immediately *before* [`BackendEvent::TimelineReset`]. The UI decides
    /// at load which rows were unread (`read_through` plus its local read
    /// floor); rows arriving later in the visit are never new. A missing event
    /// means the page has no server read position at all.
    TimelineReadPosition {
        chat_id: String,
        read_through: Option<String>,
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
    /// The room's joined members, for the composer's `@` picker. Answers a
    /// [`Backend::request_members`]; a backend that can list them synchronously
    /// ([`Backend::members`]) need not send this.
    Members {
        chat_id: String,
        members: Vec<Member>,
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
    /// A permalink-style view around one event: the rows fetched with the SDK's
    /// `/context` so a search hit older than the loaded pages can be read. The
    /// UI draws it with a "back to latest" banner; [`Backend::request_chat`]
    /// returns to the live window.
    TimelineContext {
        chat_id: String,
        /// The message the window is centred on (and what the UI rings).
        target: String,
        rows: Vec<Msg>,
    },
    /// The answer to [`Backend::request_newer`] for a focused context window:
    /// `at_end` is whether the room's newest event is now in the window. The UI
    /// hides the "Newer messages" affordance and says so when the reader is
    /// already at the tail of the window.
    TimelineEnd {
        chat_id: String,
        at_end: bool,
    },
    /// One step of a full-history search started with [`Backend::search_history`].
    /// A live walk pages decrypted history on its own task and streams these;
    /// the mock's synchronous pages are pumped by the UI into the same shape, so
    /// the find bar merges results one way.
    HistoryBatch(crate::search_history::Batch),
    /// One bounded page of a chat's grid media for the Chat Info panel
    /// (booplet-rb8). The live adapter answers a
    /// [`Backend::media_history`] request; the mock is pumped by the UI through
    /// [`Backend::older`] and never sends one.
    MediaBatch(crate::media_history::Batch),
    /// One page of global message search (booplet-2th). The live adapter answers
    /// from its local, encrypted-at-rest index; the generation and needle let the
    /// UI drop a batch for a query the reader has already typed past.
    MessageSearch(crate::global_search::Batch),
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
    /// The answer to [`Backend::request_save_media`]: how much of the original has
    /// been written to the part file. Sent at most a few times a second; the UI
    /// shows it as "Saving name… 42%".
    SaveProgress {
        key: String,
        received: u64,
        /// The size the event advertised (or the response's length), when known.
        total: Option<u64>,
    },
    /// The whole original is in the request's part file, decrypted. The UI
    /// renames it into Downloads and toasts the result.
    SaveFinished {
        key: String,
    },
    /// The streamed save failed; the backend has removed the part file. `why` is
    /// the toast's detail.
    SaveFailed {
        key: String,
        why: String,
    },
    /// Genuinely new messages for one live sync batch (booplet-184), emitted
    /// after the [`BackendEvent::ChatDiffs`] of the same batch so the row each
    /// one names is already in the UI. The UI turns each into a notification
    /// decision; only a live backend sends this, and never for catch-up.
    Arrived(Vec<booplet_core::roomlist::Arrival>),
    /// A non-fatal notice for the status line (sync warnings, decryption gaps).
    Notice(String),
    /// The stored session could not be opened; the UI should show onboarding.
    NeedsLogin(Option<String>),
    /// Progress of a sign-in started with [`Backend::sign_in`].
    Auth(AuthEvent),
    /// A composed message was refused before it reached the timeline (P12): no
    /// local echo exists, so the UI puts the text back in the composer instead
    /// of losing it. Only a live-write build can emit this.
    SendRejected {
        chat_id: String,
        body: String,
    },
    /// An attachment was refused before its local echo existed (P12/B): the UI
    /// restores the staged row named by `txn` rather than losing the file.
    /// Only a live-write build can emit this.
    AttachmentRejected {
        chat_id: String,
        txn: String,
    },
    /// A reaction toggle could not reach the queue. The UI rolls its optimistic
    /// pill back and says so; the row's own aggregation stays whatever the
    /// server last sent. Only a live-write build can emit this.
    ReactionRejected {
        chat_id: String,
        msg_id: String,
        emoji: String,
    },
    /// One step of the new-chat dialog (booplet-k6o): a contact book arrived, a
    /// typed identifier resolved, or a DM was created. Only a live backend can
    /// emit this; the mock answers synchronously through the trait.
    NewChat(Box<crate::new_chat::NewChatEvent>),
}

pub trait Backend {
    /// Human name for the header/badge: `mock`, `live`.
    fn label(&self) -> &str;

    fn is_live(&self) -> bool {
        false
    }

    /// Whether the composer may send at all. The live adapter returns false
    /// unless the `live-write` feature is compiled in; the mock is true.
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

    /// Rebuild a chat's local event cache and reopen its timeline (booplet-wm1).
    ///
    /// This is a *local* repair for a wedged cache: the live adapter clears the
    /// store's event cache and reseeds this room from one read-only `/messages`
    /// page. Nothing is sent to the account and no message is touched. The new
    /// page arrives as [`BackendEvent::TimelineReset`]; the mock reopens its
    /// fixture page synchronously and ignores this call.
    fn reload_history(&self, _chat_id: &str) {}

    /// Ask a focused context window for a page of *newer* history, so a search
    /// jump into old messages can be read forward toward the live tail without
    /// leaving the window (booplet-38b). The rows arrive as
    /// [`BackendEvent::TimelineChanges`]; the live adapter answers
    /// [`BackendEvent::TimelineEnd`] with whether the room's newest event is now
    /// in the window. A live tail (not a context window) has nothing forward to
    /// fetch, so the default is a no-op.
    fn request_newer(&self, _chat_id: &str, _limit: usize) {}

    /// Whether this backend can search a chat's whole history, not only the
    /// pages the timeline has loaded. A backend that says no keeps the find bar
    /// on the loaded page (the old behaviour); one that says yes also answers
    /// [`Backend::search_history`].
    fn can_search_history(&self) -> bool {
        false
    }

    /// Start walking a chat's history backwards for `request.needle`, sending
    /// [`BackendEvent::HistoryBatch`] as pages arrive. The live adapter runs the
    /// walk on its own task (the SDK's `/messages` decrypts an encrypted room);
    /// a synchronous backend may do nothing here because
    /// [`Backend::can_search_history`] tells the UI to pump pages itself.
    fn search_history(&self, _request: crate::search_history::Request) {}

    /// Stop a walk started with [`Backend::search_history`]. The UI discards
    /// late batches by id; this releases the network work.
    fn cancel_search(&self, _id: u64) {}

    /// Collect one bounded page of a chat's grid media for the info panel,
    /// answered as [`BackendEvent::MediaBatch`].
    ///
    /// The live adapter walks `/messages` backwards on its own task (the same
    /// read-only, decrypting request the find bar uses) until it has
    /// `request.limit` tiles or reaches the room's start; the batch carries the
    /// continuation the panel's "Load more" row resumes from. A synchronous
    /// backend may do nothing here: [`Backend::is_live`] tells the UI to pump
    /// [`Backend::older`] pages itself, exactly as it does for the find bar.
    fn media_history(&self, _request: crate::media_history::Request) {}

    /// Stop a media pass started with [`Backend::media_history`]. The UI
    /// discards late batches by id; this releases the network work.
    fn cancel_media_history(&self, _id: u64) {}

    /// Whether this backend can search messages in chats that are not open, from
    /// its own local index (booplet-2th). A backend that says no keeps global
    /// search to chats and the open chat's loaded timeline.
    fn can_search_messages(&self) -> bool {
        false
    }

    /// Start one page of global message search, answered as
    /// [`BackendEvent::MessageSearch`]. The live adapter queries its persistent
    /// index off the UI thread; a backend without an index does nothing.
    fn search_messages(&self, _request: crate::global_search::Request) {}

    /// Tell the backend whether the global search layer is up (booplet-8id). The
    /// live indexer pauses its `/messages` backfill between pages while it is:
    /// the search query and the backfill share one SDK client, and a backfill
    /// page must not make the reader wait. A backend with nothing to pause
    /// ignores it.
    fn set_search_active(&self, _active: bool) {}

    /// The oldest timestamp a chat's history holds, when the backend knows it
    /// (the mock has a finite fixture history). `None` means "page until the
    /// backend says the room has no older page".
    fn history_start(&self, _chat_id: &str) -> Option<i64> {
        None
    }

    /// Open a focused, read-only window around one event (the SDK's
    /// `/context`), so a search hit that is not in the loaded pages can be read
    /// and jumped to without paging everything between. The rows arrive as
    /// [`BackendEvent::TimelineContext`]; a later [`Backend::request_chat`]
    /// restores the live window.
    fn request_context(&self, _chat_id: &str, _msg_id: &str) {}

    /// Hand a composed message to the backend. The UI owns the local echo; the
    /// mock only records that the send was accepted, and a live backend returns
    /// false unless the off-by-default `live-write` feature compiled an outgoing
    /// path (P12). The whole call site is gated by `AppState::can_compose`,
    /// which is false for live builds without `live-write`.
    fn send(&self, _chat_id: &str, _body: &str) -> bool {
        false
    }

    /// Whether an outgoing message's local echo arrives from the backend's own
    /// timeline instead of being created by the UI. matrix-sdk-ui appends the
    /// echo (and moves it `Sending → Sent → Failed`) on a live-write build; the
    /// mock is synchronous, so the UI makes its own echo.
    fn echoes_via_timeline(&self) -> bool {
        false
    }

    /// Send text, optionally as a reply, on the backend's outgoing path.
    ///
    /// The default keeps the mock's local-echo acceptance (`send`); only a
    /// `live-write` live backend implements a Matrix send, and the UI reaches
    /// this method through `ui-rune::write_live` (the one gated call site).
    fn send_with_reply(&self, chat_id: &str, body: &str, _reply_to: Option<&str>) -> bool {
        self.send(chat_id, body)
    }

    /// The room's joined members when the backend can answer without a round
    /// trip (`Chat::member_names` fixtures on the mock, the open room's cached
    /// member list on a live backend). Empty means "ask with
    /// [`Backend::request_members`]".
    fn members(&self, _chat_id: &str) -> Vec<Member> {
        Vec::new()
    }

    /// Ask a backend that cannot answer synchronously for `chat_id`'s members.
    /// The answer arrives as [`BackendEvent::Members`]; the UI keeps the last
    /// list it was given and drops one for a chat it has left.
    fn request_members(&self, _chat_id: &str) {}

    /// Ask for the room's **complete** joined-member list, for the Chat Info
    /// panel's roster (booplet-rb8).
    ///
    /// [`Backend::request_members`] answers from the local member store, which
    /// lazy loading may have only partly filled; this one is allowed to fetch
    /// the room's `/members` (a read) so the panel can list the whole chat. The
    /// answer is the same [`BackendEvent::Members`], and the UI only calls it
    /// when the store is shorter than the row's own joined count.
    fn request_full_members(&self, _chat_id: &str) {}

    /// Send a composed message, including its mention pills.
    ///
    /// Every backend that can send text can send this: the default forwards
    /// `body` to [`Backend::send`], and only the live-write transport builds the
    /// rich event (`formatted_body` plus `m.mentions`) locally.
    fn send_outgoing(&self, chat_id: &str, outgoing: &Outgoing) -> bool {
        self.send(chat_id, &outgoing.body)
    }

    /// Retry the failed local echo identified by `txn_id` in place (same
    /// transaction id, so the homeserver de-duplicates it). `outgoing` is the
    /// row's own content (body, mention pills, reply target), used only by a
    /// live-write fallback that has to re-queue instead of unwedging, so a
    /// mention keeps its rich shape. Live-send only; the mock retries by
    /// restarting its own tick walk.
    fn retry_send(&self, _chat_id: &str, _txn_id: &str, _outgoing: &Outgoing) -> bool {
        false
    }

    /// The largest upload this account's server accepts, in bytes.
    ///
    /// The live adapter reports the homeserver's `m.upload.size` (mocked in
    /// tests); a backend that does not say uses the documented 50 MiB default,
    /// which is also what the UI stages against before reading the bytes.
    fn max_upload_size(&self) -> u64 {
        DEFAULT_MAX_UPLOAD
    }

    /// Queue one attachment with its caption. Only a `live-write` live backend
    /// implements this; every other build refuses before reading the file.
    /// `AttachmentRejected` is emitted when the queue refuses before an echo.
    fn send_attachment(&self, _request: AttachmentRequest) -> bool {
        false
    }

    /// Retry a failed upload's own local echo in place (same transaction id).
    /// The attachment's bytes are already in the send queue, so no file is read
    /// again and the caption/relation stay exactly as they were.
    fn retry_attachment(&self, _chat_id: &str, _txn_id: &str) -> bool {
        false
    }

    /// Forward a message's sanitized content into another chat.
    ///
    /// The content is the source event's own `url`/`file`/`info` (see
    /// [`crate::forward::ForwardContent`]), so a live implementation copies the
    /// existing blob instead of downloading and re-uploading it. The mock keeps a
    /// local copy; only a `live-write` live backend posts a Matrix event, and it
    /// re-reads the target room's capabilities before queueing. The UI's own
    /// `can_write` gate plus the picker's per-target reason cover the rest.
    fn forward(&self, _chat_id: &str, _content: &crate::forward::ForwardContent) -> bool {
        false
    }

    /// Toggle this account's own reaction `emoji` on `msg_id` (mock: local, and
    /// the UI has already applied the change; live-write: the `ui-model`
    /// live-write module sends the annotation or redacts the own reaction).
    /// Every other backend refuses, so the UI keeps reactions read-only.
    fn react(&self, _chat_id: &str, _msg_id: &str, _emoji: &str) -> bool {
        false
    }

    /// Mark `chat_id` read through `event_id`: the read receipt, the
    /// `m.fully_read` marker and cleared `m.marked_unread`. `private` sends
    /// `m.read.private` (this account's own devices only) instead of `m.read`.
    /// Live-write only; a backend without a write path refuses so the UI never
    /// claims it happened.
    fn mark_read(&self, _chat_id: &str, _event_id: &str, _private: bool) -> bool {
        false
    }

    /// Send (`true`) or stop (`false`) a typing notice for `chat_id`.
    /// Live-write only; best effort, so a refusal is silent.
    fn set_typing(&self, _chat_id: &str, _typing: bool) -> bool {
        false
    }

    /// Edit one of this account's own messages. The mock edits its local row;
    /// a live-write backend sends one `m.replace` and lets the timeline echo
    /// update the row. `outgoing` carries the new body and its mention pills, so
    /// an edit's `m.new_content` keeps the same rich shape a send has.
    fn edit(&self, _chat_id: &str, _msg_id: &str, _outgoing: &Outgoing) -> bool {
        false
    }

    /// Redact one of this account's own messages. The mock forgets it locally;
    /// a live-write backend sends one redaction.
    fn redact(&self, _chat_id: &str, _msg_id: &str) -> bool {
        false
    }

    /// Archive (`true`) or unarchive (`false`) a chat: Beeper's
    /// `com.beeper.inbox.done` room account data. Live-write only; the mock
    /// keeps the same state locally.
    fn set_archived(&self, _chat_id: &str, _archived: bool) -> bool {
        false
    }

    /// Pin or unpin a chat (`m.favourite`). Live-write only.
    fn set_pinned(&self, _chat_id: &str, _pinned: bool) -> bool {
        false
    }

    /// Set a pinned chat's `m.favourite` tag `order` (0..1) for the favourites
    /// strip's drag order. Live-write only; the mock keeps the order locally.
    fn set_favourite_order(&self, _chat_id: &str, _order: f64) -> bool {
        false
    }

    /// Move a chat into or out of the low-priority archive (`m.lowpriority`).
    /// Live-write only.
    fn set_low_priority(&self, _chat_id: &str, _low_priority: bool) -> bool {
        false
    }

    /// Mute or unmute a chat (`com.beeper.mute`). Live-write only.
    fn set_muted(&self, _chat_id: &str, _muted: bool) -> bool {
        false
    }

    /// Set or clear Beeper's `m.marked_unread` flag. Live-write only.
    fn set_marked_unread(&self, _chat_id: &str, _unread: bool) -> bool {
        false
    }

    /// Leave a room. Live-write only; the next sync removes the row.
    fn leave_room(&self, _chat_id: &str) -> bool {
        false
    }

    // -- new chat (booplet-k6o) --------------------------------------------
    //
    // Three questions, because starting a DM is a bridge operation and the
    // bridge may not be reachable from this build at all: what contacts does
    // this account have, what does typed text resolve to, and (write builds)
    // open the DM. The wire protocol and per-network capabilities are in
    // docs/research/k6o-new-chat.md.

    /// One account's contacts. `Ready` for the mock's fixtures, `Loading` when
    /// a live backend has started a fetch (the answer arrives as
    /// [`BackendEvent::NewChat`]), `Unavailable` when there is no bridge
    /// contact API for that account.
    fn contacts(&self, _account_id: &str) -> crate::new_chat::ContactSource {
        crate::new_chat::ContactSource::Unavailable(crate::new_chat::NO_BRIDGE_REASON.to_owned())
    }

    /// Turn a typed phone number/username into a contact on `account_id`.
    fn resolve_contact(&self, _account_id: &str, _query: &str) -> crate::new_chat::Lookup {
        crate::new_chat::Lookup::Unavailable(crate::new_chat::NO_BRIDGE_REASON.to_owned())
    }

    /// Open the DM for a contact: an existing room, or — in a build that may
    /// write — a new one through the bridge. `None` refuses without a reason
    /// to show (the UI's own gate already explained why).
    fn start_chat(
        &self,
        _contact: &crate::new_chat::Contact,
    ) -> Option<crate::new_chat::StartOutcome> {
        None
    }

    /// Whether this build may create a DM at all (the mock and `live-write`;
    /// never the read-only live build).
    fn can_start_chat(&self) -> bool {
        false
    }

    /// Run one sign-in step; the outcome arrives as [`BackendEvent::Auth`].
    /// Returns false when this backend has no real sign-in (the mock).
    fn sign_in(&self, _request: AuthRequest) -> bool {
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

    /// The room avatar the backend knows for `chat_id`, if any: a plain
    /// `mxc://` URI or an encrypted `avatar_file`.
    ///
    /// The plain [`Chat`] shape carries a seed for the procedural gradient, not
    /// the room's media URI. The live adapter's room list keeps the URI (and the
    /// encrypted file's key), so the inbox avatar planner can compute the same
    /// texture key ([`MediaSpec::cache_key`]) its fetch will answer with. A
    /// backend whose rows are mock or paint procedural avatars returns `None`.
    fn avatar(&self, _chat_id: &str) -> Option<Avatar> {
        None
    }

    /// Ask for one media blob. The result arrives as
    /// [`BackendEvent::Media`] (or [`BackendEvent::MediaFailed`]) carrying the
    /// request's key. The default does nothing: the mock paints its own
    /// procedural photos.
    fn request_media(&self, _request: MediaRequest) {}

    /// Stream an attachment's original into a temporary file (booplet-nhu).
    ///
    /// Unlike [`Backend::request_media`] this never holds the blob in memory: a
    /// live backend downloads it in chunks (decrypting an encrypted attachment
    /// through a streaming decryptor), reports [`BackendEvent::SaveProgress`]
    /// and ends with [`BackendEvent::SaveFinished`] or
    /// [`BackendEvent::SaveFailed`]. The UI owns the final name: it renames the
    /// part file into Downloads on finish. A backend that has no originals to
    /// stream (the mock) leaves the default, which does nothing.
    fn request_save_media(&self, _request: SaveMediaRequest) {}

    /// Stop a save started with [`Backend::request_save_media`]. The part file
    /// is removed; a late event for the key is dropped by the UI.
    fn cancel_save(&self, _key: &str) {}

    /// Drop a request the UI no longer wants (its row scrolled out of view, or
    /// the chat was left). Cancelling a key that already finished is a no-op.
    fn cancel_media(&self, _key: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sign-in sheet's own state can end up in a panic message or a trace:
    /// `Debug` must never print the emailed code or the recovery code.
    #[test]
    fn auth_request_debug_redacts_secrets() {
        let code = AuthRequest::Code("123456".into());
        let recovery = AuthRequest::Recovery("recovery-code-abcdef".into());
        let debug = format!("{code:?} {recovery:?}");
        assert!(!debug.contains("123456"), "email code leaked: {debug}");
        assert!(
            !debug.contains("recovery-code-abcdef"),
            "recovery code leaked: {debug}"
        );
        assert!(debug.contains("<redacted>"), "{debug}");
        assert_eq!(
            format!("{:?}", AuthRequest::Email("me@example.com".into())),
            "Email(…)"
        );
        assert_eq!(format!("{:?}", AuthRequest::SkipRecovery), "SkipRecovery");
    }
}
