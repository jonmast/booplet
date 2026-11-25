//! The live backend: read-only with `live`, the full client with `live-write`.
//!
//! It opens the stored session, paints the inbox from
//! `booplet_core::roomlist` (warm cache, store reconcile, then classic
//! `/sync` diffs) and opens one room's matrix-sdk-ui timeline at a time for
//! reading. With the off-by-default `live-write` feature every outgoing path is
//! [`crate::live_write`] (messages, replies, attachments, reactions, edits,
//! redactions, receipts, typing, inbox writes, leaving), reached through the
//! [`Backend`] methods; without it `can_send` is false and this file contains no
//! outgoing call at all.
//!
//! The rich mapping (per-message profiles, Beeper delivery reports, edits,
//! redactions, stickers, link previews, media specs, reactions) lives in
//! [`crate::live_map`], shared with fixture tests. This file is the SDK
//! adapter:
//!
//! 1. `eventcache::seed_from_history` seeds an empty room in one round-trip
//!    instead of matrix-sdk's 3 s `prev_batch` wait;
//! 2. a read-only `/messages` tail probe compares the event cache with the
//!    server and rebuilds the cache when a sync dropped this room's newest
//!    events (the "stale tail" repair);
//! 3. matrix-sdk-ui diffs are applied to a [`TimelineWindow`] and sent to the
//!    UI as incremental [`TimelineChange`]s, not as a full page per batch.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use booplet_core::bridges::{BridgeInventory, BridgeStateSource};
use booplet_core::matrix::build_client;
use booplet_core::roomlist::{ClassicRoomList, RoomDiff, RoomListEvent, RoomRow};
use booplet_core::{Config, SessionRecord, session};
use futures_util::StreamExt;
use matrix_sdk::RoomMemberships;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::Direction;
use matrix_sdk::ruma::{EventId, OwnedRoomId, RoomId, UInt};
use matrix_sdk_ui::eyeball_im::VectorDiff;
use matrix_sdk_ui::timeline::{
    DateDividerMode, EventSendState, InReplyToDetails, MembershipChange, MsgLikeKind, Profile,
    RoomMembershipChange, Timeline, TimelineBuilder, TimelineDetails, TimelineEventFocusThreadMode,
    TimelineFocus, TimelineItem, TimelineItemContent, TimelineReadReceiptTracking,
    VirtualTimelineItem, default_event_filter,
};
use serde_json::Value;
use tokio::runtime::Builder;
use tokio::sync::oneshot;

use crate::backend::{
    AuthRequest, Backend, BackendEvent, ChatDiff, MediaRequest, SaveMediaRequest, WakeFn,
};
use crate::live_diff::{SourceDiff, TimelineChange, TimelineWindow};
use crate::live_map::{
    self, EventInput, Kind, MapContext, Membership, ReactionInput, ReplyInput, SendState,
};
use crate::live_media::{self, Fetch};
use crate::model::{
    Account, AccountState, Avatar, Chat, Media, Member, Msg, Network, Tick, inbox_order,
};

mod rows;

mod timeline;

mod decode;

mod diag;

/// How many visible rows an opened chat should have before the initial
/// pagination loop stops. A tall window shows roughly 20–30 bubbles.
const INITIAL_VISIBLE_TARGET: usize = 40;
/// Events requested from `/messages` for the read-only tail check.
const TAIL_PROBE_EVENTS: u32 = 20;

/// The backend's side of the event channel: every send also wakes the UI, so a
/// resting window runs `poll` only when there is something to drain.
#[derive(Clone)]
pub(crate) struct Events {
    tx: Sender<BackendEvent>,
    wake: Arc<Mutex<Option<WakeFn>>>,
}

impl Events {
    /// Returns false when the UI has gone away (the receiver was dropped).
    pub(crate) fn send(&self, event: BackendEvent) -> bool {
        let ok = self.tx.send(event).is_ok();
        self.wake_now();
        ok
    }

    /// Wake the UI's `poll` without sending anything (used when a fetch was
    /// cancelled so the UI can drop its in-flight mark).
    fn wake_now(&self) {
        let waker = self.wake.lock().ok().and_then(|slot| slot.clone());
        if let Some(wake) = waker {
            wake();
        }
    }
}

/// Everything one running session (and the sign-in flow that replaces it)
/// shares: the event queue, the inbox snapshot and the one open timeline.
///
/// `pub(crate)` because [`crate::live_auth`] stops the old session, stores the
/// new login and starts the new session on these same handles.
#[derive(Clone)]
pub(crate) struct SessionShared {
    pub(crate) events: Events,
    pub(crate) config: Config,
    pub(crate) chats: Arc<Mutex<Vec<Chat>>>,
    pub(crate) accounts: Arc<Mutex<Vec<Account>>>,
    pub(crate) account_name: Arc<Mutex<String>>,
    pub(crate) client: Arc<Mutex<Option<matrix_sdk::Client>>>,
    pub(crate) me: Arc<Mutex<String>>,
    /// The one open timeline and its cancellation channel.
    pub(crate) open: Arc<Mutex<Option<OpenTimeline>>>,
    /// Bumped for every `request_chat`. A build that finishes after a newer
    /// request must not publish: otherwise a slow older room would replace (and
    /// cancel) the timeline the user is actually looking at.
    pub(crate) generation: Arc<AtomicU64>,
    /// The task building the requested chat, so a newer request can *abort* it
    /// instead of letting it run to completion against the shared client and
    /// event cache (which made the chat the user actually wanted wait behind).
    pub(crate) build_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    /// Media fetches in flight, by texture-cache key. Aborted when the row that
    /// asked scrolls out of view or the chat is left.
    pub(crate) media: Arc<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>>,
    /// Streamed attachment saves in flight, by `save:<id>` key (booplet-nhu).
    /// Aborted by [`Backend::cancel_save`]; the task's cleanup guard removes the
    /// part file even when it is aborted mid-download.
    pub(crate) saves: Arc<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>>,
    /// The last room's joined members, for the composer's `@` picker. One slot:
    /// the picker only ever names the room the composer is in.
    pub(crate) members: Arc<Mutex<(String, Vec<Member>)>>,
    /// In-flight full-history searches, by the UI's request id. A new walk on the
    /// same id (never happens; ids are monotonic) or a cancel flips the flag, and
    /// the task stops at its next page boundary.
    pub(crate) searches: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>,
    /// In-flight media-history passes for the info panel (booplet-rb8), by the
    /// UI's request id, with the same cancel-by-flag shape as `searches`.
    pub(crate) media_walks: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>,
    /// The running session task (or the last one, while it is finishing). A
    /// sign-in aborts it before it replaces the store the client holds open.
    pub(crate) session_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    /// Global search's persistent index (booplet-2th), published once the
    /// indexer has opened it. `None` until then (and after the session ends).
    pub(crate) index: Arc<Mutex<Option<Arc<booplet_core::search_index::SearchIndex>>>>,
    /// The indexer task, aborted with the rest of the session.
    pub(crate) index_tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// A global search layer is open (booplet-8id). The indexer skips its
    /// `/messages` backfill between pages while it is set, so the reader's query
    /// is not queued behind a backfill request on the same client. Cleared when
    /// the layer closes; nothing else reads it.
    pub(crate) search_active: Arc<AtomicBool>,
    /// `room id -> avatar mxc`, from the room list rows (the row cache keeps it,
    /// the plain `Chat` shape does not).
    pub(crate) avatars: Arc<Mutex<HashMap<String, Avatar>>>,
}

impl SessionShared {
    /// A backend's shared state with no session, for unit tests that only
    /// exercise the plain-data side (validation, events, the step machine).
    #[cfg(test)]
    pub(crate) fn test_fixture(domain: &str) -> (Self, Receiver<BackendEvent>) {
        let (tx, rx) = channel();
        let shared = SessionShared {
            events: Events {
                tx,
                wake: Arc::new(Mutex::new(None)),
            },
            config: Config {
                data_dir: std::env::temp_dir().join("booplet-test"),
                domain: domain.to_owned(),
            },
            chats: Arc::new(Mutex::new(Vec::new())),
            accounts: Arc::new(Mutex::new(Vec::new())),
            account_name: Arc::new(Mutex::new("Beeper".to_string())),
            client: Arc::new(Mutex::new(None)),
            me: Arc::new(Mutex::new(String::new())),
            open: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            build_task: Arc::new(Mutex::new(None)),
            media: Arc::new(Mutex::new(HashMap::new())),
            saves: Arc::new(Mutex::new(HashMap::new())),
            members: Arc::new(Mutex::new((String::new(), Vec::new()))),
            searches: Arc::new(Mutex::new(HashMap::new())),
            media_walks: Arc::new(Mutex::new(HashMap::new())),
            avatars: Arc::new(Mutex::new(HashMap::new())),
            session_task: Arc::new(Mutex::new(None)),
            index: Arc::new(Mutex::new(None)),
            index_tasks: Arc::new(Mutex::new(Vec::new())),
            search_active: Arc::new(AtomicBool::new(false)),
        };
        (shared, rx)
    }

    /// Run one session on the shared handles: the client is published, the room
    /// list syncs, and this task keeps running until the client goes away, the
    /// UI drops the backend, or a sign-in replaces the session.
    pub(crate) fn start_session(
        &self,
        rt: &tokio::runtime::Handle,
        record: SessionRecord,
        client: matrix_sdk::Client,
    ) {
        let shared = self.clone();
        let handle = rt.spawn(async move {
            if let Err(e) = run_client(shared.clone(), record, client).await {
                shared
                    .events
                    .send(BackendEvent::NeedsLogin(Some(format!("{e:#}"))));
            }
        });
        if let Ok(mut slot) = self.session_task.lock()
            && let Some(previous) = slot.replace(handle)
        {
            previous.abort();
        }
    }

    /// Take the background tasks that hold this session's client: the session
    /// task, the room-build task and every media fetch.
    fn take_tasks(&self) -> Vec<tokio::task::JoinHandle<()>> {
        let mut tasks = Vec::new();
        if let Ok(mut slot) = self.session_task.lock()
            && let Some(handle) = slot.take()
        {
            tasks.push(handle);
        }
        if let Ok(mut slot) = self.build_task.lock()
            && let Some(handle) = slot.take()
        {
            tasks.push(handle);
        }
        if let Ok(mut map) = self.media.lock() {
            tasks.extend(map.drain().map(|(_, handle)| handle));
        }
        if let Ok(mut slot) = self.index_tasks.lock() {
            tasks.extend(slot.drain(..));
        }
        tasks
    }

    /// Give up the session's UI-visible state: the open timeline ends and the
    /// client slot is empty until a new session publishes its own client.
    fn clear_session_state(&self) {
        if let Ok(mut slot) = self.open.lock()
            && let Some(old) = slot.take()
        {
            let _ = old.cancel.send(());
        }
        // A history walk belongs to the session that started it.
        if let Ok(mut walks) = self.searches.lock() {
            for (_, flag) in walks.drain() {
                flag.store(true, Ordering::SeqCst);
            }
        }
        // The info panel's media pass is the same kind of session-bound walk.
        if let Ok(mut walks) = self.media_walks.lock() {
            for (_, flag) in walks.drain() {
                flag.store(true, Ordering::SeqCst);
            }
        }
        if let Ok(mut slot) = self.client.lock() {
            *slot = None;
        }
        // The index belongs to the session's store key; a sign-in replaces the
        // store, so the handle (and its SQLite connection) must go first.
        if let Ok(mut slot) = self.index.lock() {
            *slot = None;
        }
    }

    /// Stop whatever session is running without waiting.
    ///
    /// A sign-in must not replace the sqlite store while a Matrix client still
    /// has it open: abort the session and room-build tasks, end the open
    /// timeline, cancel media fetches and clear the client slot first. The
    /// async [`Self::stop_session_and_wait`] is the variant a sign-in uses.
    pub(crate) fn stop_session(&self) {
        for task in self.take_tasks() {
            task.abort();
        }
        self.clear_session_state();
    }

    /// Stop the session and wait until its tasks have actually finished, so a
    /// sign-in can remove the store the old client held open.
    pub(crate) async fn stop_session_and_wait(&self) {
        for task in self.take_tasks() {
            task.abort();
            let _ = task.await;
        }
        self.clear_session_state();
    }
}

/// One live account, one session, one timeline. Dropping this stops the sync
/// loop and the open timeline.
pub struct LiveBackend {
    shared: SessionShared,
    rx: Mutex<Option<Receiver<BackendEvent>>>,
    /// The email → code → recovery step currently in flight.
    auth: crate::live_auth::AuthFlow,
    rt: tokio::runtime::Runtime,
}

pub(crate) struct OpenTimeline {
    room_id: String,
    timeline: Arc<Timeline>,
    cancel: oneshot::Sender<()>,
    /// `Some(target)` when this is a permalink-style context window around one
    /// event (a search jump), not the live tail.
    focus: Option<String>,
    /// The send handles behind this room's local echoes, for in-place retry
    /// (P12). They belong to the timeline: switching rooms drops them.
    #[cfg(feature = "live-write")]
    outgoing: crate::live_write::LiveOutbox,
}

impl LiveBackend {
    /// Start the read-only session in the background. Returns immediately; the
    /// inbox arrives as [`BackendEvent::ChatsReset`].
    ///
    /// A bad Config or a broken stored session is *not* an error here: the
    /// backend still starts, reports [`BackendEvent::NeedsLogin`] and can run
    /// [`Backend::sign_in`], which is the only way out of that state. Only a
    /// runtime that cannot be built is fatal.
    pub fn start() -> Result<Self> {
        // `Config::from_env` fails when there is no data directory at all (no
        // HOME and no `BOOPLET_DATA_DIR`). Keep the backend constructible so
        // the sign-in sheet is reachable; a login then reports the real error
        // when it tries to store the session.
        let (config, startup_error) = match Config::from_env() {
            Ok(config) => (config, None),
            Err(e) => (
                Config {
                    data_dir: std::env::temp_dir().join("booplet"),
                    domain: booplet_core::config::DEFAULT_DOMAIN.to_owned(),
                },
                Some(format!("could not determine a data directory: {e:#}")),
            ),
        };
        let (tx, rx) = channel();
        let wake = Arc::new(Mutex::new(None::<WakeFn>));
        let shared = SessionShared {
            events: Events { tx, wake },
            config,
            chats: Arc::new(Mutex::new(Vec::new())),
            accounts: Arc::new(Mutex::new(Vec::new())),
            account_name: Arc::new(Mutex::new("Beeper".to_string())),
            client: Arc::new(Mutex::new(None)),
            me: Arc::new(Mutex::new(String::new())),
            open: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            build_task: Arc::new(Mutex::new(None)),
            media: Arc::new(Mutex::new(HashMap::new())),
            saves: Arc::new(Mutex::new(HashMap::new())),
            members: Arc::new(Mutex::new((String::new(), Vec::new()))),
            searches: Arc::new(Mutex::new(HashMap::new())),
            media_walks: Arc::new(Mutex::new(HashMap::new())),
            avatars: Arc::new(Mutex::new(HashMap::new())),
            session_task: Arc::new(Mutex::new(None)),
            index: Arc::new(Mutex::new(None)),
            index_tasks: Arc::new(Mutex::new(Vec::new())),
            search_active: Arc::new(AtomicBool::new(false)),
        };
        let rt = Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .thread_name("booplet-live")
            .build()
            .context("building the live runtime")?;

        let auth = crate::live_auth::AuthFlow::new(rt.handle().clone(), shared.clone());
        let session = shared.clone();
        let handle = rt.spawn(async move {
            match startup_error {
                Some(message) => {
                    session.events.send(BackendEvent::NeedsLogin(Some(message)));
                }
                None => run_session(session).await,
            }
        });
        if let Ok(mut slot) = shared.session_task.lock() {
            *slot = Some(handle);
        }

        Ok(LiveBackend {
            shared,
            rx: Mutex::new(Some(rx)),
            auth,
            rt,
        })
    }
}

/// Outgoing text and replies (P12). Compiled only with `live-write`: without it
/// there is no method here and `can_send` stays false.
#[cfg(feature = "live-write")]
impl LiveBackend {
    /// The one open timeline, labelled with its room id.
    fn open_room(&self) -> Option<(String, Arc<Timeline>)> {
        self.shared.open.lock().ok().and_then(|slot| {
            slot.as_ref()
                .map(|open| (open.room_id.clone(), open.timeline.clone()))
        })
    }

    /// Queue a text message or reply on the open room's timeline.
    ///
    /// The timeline makes the local echo; `note_echoes` records the echo's own
    /// `SendHandle` under its transaction id as the diff arrives, so a failed
    /// echo can be retried in place. Returns false when no matching timeline is
    /// open (the UI then keeps the draft).
    fn spawn_send(&self, chat_id: &str, body: &str, reply_to: Option<&str>) -> bool {
        let Some((room_id, timeline)) = self.open_room() else {
            return false;
        };
        if room_id != chat_id {
            return false;
        }
        let body = body.to_owned();
        let chat_id = chat_id.to_owned();
        let reply = reply_to.map(str::to_owned);
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            let request = match reply.as_deref() {
                Some(event_id) => crate::live_write::Request::Reply {
                    body: &body,
                    event_id,
                },
                None => crate::live_write::Request::Text(&body),
            };
            if let Err(e) = request.send(&timeline).await {
                // The body never reaches the trace; the error is the queue's
                // own wording, and the UI says the same fixed sentence. No local
                // echo exists, so hand the text back for the composer.
                trace(format_args!("send: could not queue: {e}"));
                events.send(BackendEvent::SendRejected {
                    chat_id: chat_id.clone(),
                    body,
                });
            }
        });
        true
    }

    /// Queue a composed message (with any mention pills) on the open room's
    /// timeline. The local echo is the timeline's, exactly as for `send_text`;
    /// `live_write::send_outgoing` builds `formatted_body` and `m.mentions`.
    fn spawn_outgoing(&self, chat_id: &str, outgoing: &crate::backend::Outgoing) -> bool {
        let Some((room_id, timeline)) = self.open_room() else {
            return false;
        };
        if room_id != chat_id {
            return false;
        }
        let outgoing = outgoing.clone();
        let chat_id = chat_id.to_owned();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::send_outgoing(&timeline, &outgoing).await {
                trace(format_args!("send: could not queue: {e}"));
                events.send(BackendEvent::SendRejected {
                    chat_id,
                    body: outgoing.body,
                });
            }
        });
        true
    }

    /// Forward a message into another room.
    ///
    /// The target room does not have to be the open timeline: forwarding uses
    /// the room's own send path, so the picker can reach any joined chat. The
    /// content carries the source event's `url`/`file`, so no bytes are fetched
    /// or uploaded; `live_write::forward` re-reads the target's capabilities and
    /// refuses an unsupported media type. A failure is a fixed toast.
    fn spawn_forward(&self, chat_id: &str, content: &crate::forward::ForwardContent) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        let content = content.clone();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::forward(&room, &content).await {
                trace(format_args!("forward: could not send: {e}"));
                events.send(BackendEvent::Notice(
                    "Could not forward this message".into(),
                ));
            }
        });
        true
    }

    /// Retry a failed echo in place (same transaction id). If the queue cannot
    /// be unwedged, fall back to dropping the failed echo and sending the same
    /// message again, so a press is never a dead end.
    ///
    /// `outgoing` comes from the row the user pressed (body, mention pills and
    /// reply target). It is only used by the fallback, never by the in-place
    /// retry, and the fallback goes through `send_outgoing`, so a mention keeps
    /// its `formatted_body`/`m.mentions` pair instead of degrading to the plain
    /// body.
    fn spawn_retry(
        &self,
        chat_id: &str,
        txn_id: &str,
        outgoing: &crate::backend::Outgoing,
    ) -> bool {
        let Some((timeline, handle)) = self.shared.open.lock().ok().and_then(|mut slot| {
            let open = slot.as_mut()?;
            if open.room_id != chat_id {
                return None;
            }
            let timeline = open.timeline.clone();
            let handle = open.outgoing.take(txn_id)?;
            Some((timeline, handle))
        }) else {
            return false;
        };
        let outgoing = outgoing.clone();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::retry(&timeline, &handle).await {
                trace(format_args!("send: retry could not unwedge: {e}"));
                let _ = handle.abort().await;
                if let Err(e) = crate::live_write::send_outgoing(&timeline, &outgoing).await {
                    trace(format_args!("send: retry resend failed: {e}"));
                    events.send(BackendEvent::Notice("Could not retry the message".into()));
                }
            }
        });
        true
    }

    /// Queue one attachment on the open room's timeline (P12/B).
    ///
    /// The bytes are read and the server's upload budget is checked inside
    /// `live_write::send_attachment`; nothing leaves the process for a file the
    /// server would refuse. The send queue appends the local echo, so the echo
    /// (`Sending → Sent → Failed`) and its retry handle are the SDK's, exactly
    /// as for text.
    fn spawn_attachment(&self, request: crate::backend::AttachmentRequest) -> bool {
        let Some((room_id, timeline)) = self.open_room() else {
            return false;
        };
        if room_id != request.chat_id {
            return false;
        }
        let chat_id = request.chat_id.clone();
        let txn = request.txn.clone();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            let upload = crate::live_write::Upload {
                name: &request.name,
                mime: &request.mime,
                path: request.path.as_deref(),
                bytes: request.bytes.as_deref(),
                caption: request.caption.as_ref(),
                in_reply_to: request.reply_to.as_deref(),
                txn: &request.txn,
            };
            if let Err(e) = crate::live_write::send_attachment(&timeline, &upload).await {
                // Fixed sentence to the UI; the detail goes to the trace, never
                // into the timeline.
                trace(format_args!("send: attachment refused: {e}"));
                events.send(BackendEvent::AttachmentRejected { chat_id, txn });
            }
        });
        true
    }

    /// Retry a failed upload's local echo in place. The queue holds the bytes and
    /// the caption, so unwedging needs no file and keeps the transaction id.
    fn spawn_retry_attachment(&self, chat_id: &str, txn_id: &str) -> bool {
        let Some((timeline, handle)) = self.shared.open.lock().ok().and_then(|mut slot| {
            let open = slot.as_mut()?;
            if open.room_id != chat_id {
                return None;
            }
            let timeline = open.timeline.clone();
            let handle = open.outgoing.take(txn_id)?;
            Some((timeline, handle))
        }) else {
            return false;
        };
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::retry(&timeline, &handle).await {
                trace(format_args!("send: attachment retry failed: {e}"));
                let _ = handle.abort().await;
                events.send(BackendEvent::Notice(
                    "Could not retry the attachment".into(),
                ));
            }
        });
        true
    }

    /// Add or remove the user's own reaction on the open timeline.
    ///
    /// The lookup and the write both happen inside `live_write::react`, which
    /// uses the timeline's aggregation toggle: it sends an `m.reaction`
    /// annotation when this account has not reacted with `emoji`, and otherwise
    /// redacts exactly its own reaction event. `msg_id` is the row id the UI
    /// shows (event id, or a local echo's transaction id).
    /// Returns false when the room named by `chat_id` is not the open timeline;
    /// an asynchronous failure arrives as [`BackendEvent::ReactionRejected`].
    fn spawn_reaction(&self, chat_id: &str, msg_id: &str, emoji: &str) -> bool {
        let Some((room_id, timeline)) = self.open_room() else {
            return false;
        };
        if room_id != chat_id {
            return false;
        }
        let chat_id = chat_id.to_owned();
        let msg_id = msg_id.to_owned();
        let emoji = emoji.to_owned();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::react(&timeline, &msg_id, &emoji).await {
                // Fixed sentence to the UI; the detail stays in the trace.
                trace(format_args!("react: could not toggle: {e}"));
                events.send(BackendEvent::ReactionRejected {
                    chat_id,
                    msg_id,
                    emoji,
                });
            }
        });
        true
    }

    /// The stored client's room for `chat_id`, when the session is open.
    fn find_room(&self, chat_id: &str) -> Option<matrix_sdk::Room> {
        let client = self.shared.client.lock().ok().and_then(|c| c.clone())?;
        let room_id = RoomId::parse(chat_id).ok()?;
        client.get_room(&room_id)
    }

    /// Run one room-level write on the live runtime. A failure is a fixed toast;
    /// the server-side sync is the source of truth either way.
    fn spawn_room_write<F>(&self, chat_id: &str, failure: &'static str, write: F) -> bool
    where
        F: std::future::Future<Output = Result<(), crate::live_write::SendError>> + Send + 'static,
    {
        if self.find_room(chat_id).is_none() {
            return false;
        }
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = write.await {
                trace(format_args!("write: {failure}: {e}"));
                events.send(BackendEvent::Notice(failure.into()));
            }
        });
        true
    }

    fn spawn_mark_read(&self, chat_id: &str, event_id: &str, private: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        let event_id = event_id.to_owned();
        self.spawn_room_write(chat_id, "Could not mark the chat read", async move {
            crate::live_write::mark_read(&room, &event_id, private).await
        })
    }

    fn spawn_typing(&self, chat_id: &str, typing: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        // A typing notice is best-effort: a failure is dropped, not toasted.
        self.rt.spawn(async move {
            let _ = crate::live_write::set_typing(&room, typing).await;
        });
        true
    }

    fn spawn_archive(&self, chat_id: &str, archived: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not archive this chat", async move {
            crate::live_write::set_archived(&room, archived).await
        })
    }

    fn spawn_pin(&self, chat_id: &str, pinned: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not update the pin", async move {
            crate::live_write::set_pinned(&room, pinned).await
        })
    }

    fn spawn_favourite_order(&self, chat_id: &str, order: f64) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not save the favourites order", async move {
            crate::live_write::set_favourite_order(&room, order).await
        })
    }

    fn spawn_low_priority(&self, chat_id: &str, low_priority: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not update low priority", async move {
            crate::live_write::set_low_priority(&room, low_priority).await
        })
    }

    fn spawn_mute(&self, chat_id: &str, muted: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not update the mute", async move {
            crate::live_write::set_muted(&room, muted).await
        })
    }

    fn spawn_marked_unread(&self, chat_id: &str, unread: bool) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not mark the chat unread", async move {
            crate::live_write::set_marked_unread(&room, unread).await
        })
    }

    fn spawn_leave(&self, chat_id: &str) -> bool {
        let Some(room) = self.find_room(chat_id) else {
            return false;
        };
        self.spawn_room_write(chat_id, "Could not leave this chat", async move {
            crate::live_write::leave_room(&room).await
        })
    }

    /// Edit one of this account's own messages on the open timeline.
    fn spawn_edit(&self, chat_id: &str, msg_id: &str, outgoing: &crate::backend::Outgoing) -> bool {
        let Some((room_id, timeline)) = self.open_room() else {
            return false;
        };
        if room_id != chat_id {
            return false;
        }
        let msg_id = msg_id.to_owned();
        let outgoing = outgoing.clone();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::edit_message(&timeline, &msg_id, &outgoing).await {
                trace(format_args!("edit: {e}"));
                events.send(BackendEvent::Notice("Could not edit the message".into()));
            }
        });
        true
    }

    /// Redact one of this account's own messages on the open timeline.
    fn spawn_redact(&self, chat_id: &str, msg_id: &str) -> bool {
        let Some((room_id, timeline)) = self.open_room() else {
            return false;
        };
        if room_id != chat_id {
            return false;
        }
        let msg_id = msg_id.to_owned();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            if let Err(e) = crate::live_write::redact_message(&timeline, &msg_id).await {
                trace(format_args!("redact: {e}"));
                events.send(BackendEvent::Notice("Could not delete the message".into()));
            }
        });
        true
    }
}

/// [`BackendEvent::NeedsLogin`]; a broken record or store is one too (with the
/// reason), because signing in is the way to replace it — the backend must not
/// become unusable just because the local session is.
async fn run_session(shared: SessionShared) {
    let record = match session::load(&shared.config).await {
        Ok(Some(record)) => record,
        Ok(None) => {
            shared.events.send(BackendEvent::NeedsLogin(None));
            return;
        }
        Err(e) => {
            shared.events.send(BackendEvent::NeedsLogin(Some(format!(
                "could not read the stored session: {e:#}"
            ))));
            return;
        }
    };
    let client = match build_client(&shared.config, &record).await {
        Ok(client) => client,
        Err(e) => {
            shared.events.send(BackendEvent::NeedsLogin(Some(format!(
                "could not open the stored session: {e:#}"
            ))));
            return;
        }
    };
    if let Err(e) = run_client(shared.clone(), record, client).await {
        shared
            .events
            .send(BackendEvent::NeedsLogin(Some(format!("{e:#}"))));
    }
}

/// Publish one opened client and sync its inbox until the client goes away.
/// Called for the stored session at startup and again after a sign-in.
async fn run_client(
    shared: SessionShared,
    record: SessionRecord,
    client: matrix_sdk::Client,
) -> Result<()> {
    let started = std::time::Instant::now();
    let _ = client.event_cache().subscribe();
    trace(format_args!(
        "inbox: session opened in {:?}",
        started.elapsed()
    ));
    if let Some(user) = client.user_id()
        && let Ok(mut m) = shared.me.lock()
    {
        *m = user.to_string();
    }
    if let Ok(mut slot) = shared.client.lock() {
        *slot = Some(client.clone());
    }
    // Resume the sends a previous run persisted (booplet-kns). The SDK store
    // keeps queued/failed requests and the bytes of a pending upload; without
    // this call they only resume when their chat's queue is first opened. The
    // gated transport owns the call, because resuming a send is an account
    // write; the read-only builds cannot compile it.
    #[cfg(feature = "live-write")]
    {
        let resumed = std::time::Instant::now();
        crate::live_write::resume_pending_sends(&client).await;
        trace(format_args!(
            "outbox: resumed persisted sends in {:?}",
            resumed.elapsed()
        ));
    }
    let name = account_label(&record.user_id);
    if let Ok(mut n) = shared.account_name.lock() {
        *n = name.clone();
    }

    let inventory = booplet_core::report::load_cached_bridge_state(&client)
        .await
        .map(|parsed| BridgeInventory::from_content(&parsed, BridgeStateSource::AccountData))
        .unwrap_or_default();
    let account_list = accounts_from_inventory(&inventory);
    if let Ok(mut a) = shared.accounts.lock() {
        *a = account_list.clone();
    }
    let direct: HashSet<OwnedRoomId> = booplet_core::report::load_direct_rooms(&client).await;
    let known = inventory.bridge_ids();

    shared
        .events
        .send(BackendEvent::SessionReady { account_name: name });
    shared.events.send(BackendEvent::Accounts(account_list));

    let index_client = client.clone();
    let mut list = ClassicRoomList::new(client, &shared.config, known, direct);
    // Warm start: the row cache paints without a store or network read.
    let cached = list.load_cached();
    if !cached.is_empty() {
        trace(format_args!(
            "inbox: {} warm rows in {:?}",
            diff_rows(&cached),
            started.elapsed()
        ));
        publish(
            &shared.events,
            shared.chats.clone(),
            &shared.avatars,
            cached,
        );
    }
    let reconciled = list.reconcile_store().await;
    if !reconciled.is_empty() {
        trace(format_args!(
            "inbox: {} store rows in {:?}",
            diff_rows(&reconciled),
            started.elapsed()
        ));
        publish(
            &shared.events,
            shared.chats.clone(),
            &shared.avatars,
            reconciled,
        );
    }
    // Global search's index (booplet-2th) starts after the inbox has something
    // on screen: opening and scanning the local database must never delay the
    // first rows. It runs read-only against this session and is aborted with it.
    let handles = crate::live_index::spawn(
        shared.clone(),
        index_client,
        record.store_passphrase.clone(),
        format!("{}|{}", record.homeserver, record.user_id),
    );
    if let Ok(mut slot) = shared.index_tasks.lock() {
        *slot = handles;
    }

    let events = shared.events.clone();
    let chats = shared.chats.clone();
    let avatars = shared.avatars.clone();
    list.run(move |event| match event {
        RoomListEvent::Diffs(diffs) => {
            publish(&events, chats.clone(), &avatars, diffs);
        }
        RoomListEvent::Arrived(arrivals) => {
            events.send(BackendEvent::Arrived(arrivals));
        }
        RoomListEvent::Accounts(inventory) => {
            events.send(BackendEvent::Accounts(accounts_from_inventory(&inventory)));
        }
        RoomListEvent::Warning(text) => {
            events.send(BackendEvent::Notice(text));
        }
    })
    .await;
    Ok(())
}

/// How many inbox rows a batch carries (a `Reset` carries a page, the others one
/// row), for the diagnostics line only.
impl LiveBackend {
    /// The signed-in Matrix user id and the session's access token: what a
    /// bridge's provisioning API needs (`?user_id=` and the bearer). `None`
    /// before the session exists.
    fn session_identity(&self) -> Option<(String, String)> {
        let client = self.shared.client.lock().ok().and_then(|c| c.clone())?;
        let user_id = client.user_id()?.to_string();
        let token = client.access_token()?;
        Some((user_id, token.to_owned()))
    }

    /// Open `chat_id`, either its live tail or (with `focus`) a context window
    /// around one event. A context window is the SDK's `/context` view: it can
    /// page backwards from the event but never receives new sync rows.
    fn build_room(&self, chat_id: &str, focus: Option<String>) {
        spawn_build(
            &self.shared,
            &self.rt.handle().clone(),
            chat_id.to_string(),
            focus,
            false,
        );
    }
}

/// Tear down whatever room is open and build `chat_id`.
///
/// `force` skips the "same room is already open" shortcut, which is what a
/// history reload needs: the old timeline holds the cache that was just cleared.
fn spawn_build(
    shared: &SessionShared,
    rt: &tokio::runtime::Handle,
    chat_id: String,
    focus: Option<String>,
    force: bool,
) {
    let Some(client) = shared.client.lock().ok().and_then(|c| c.clone()) else {
        if let Some(target) = focus {
            shared.events.send(BackendEvent::TimelineContext {
                chat_id,
                target,
                rows: Vec::new(),
            });
        }
        return;
    };
    let events = shared.events.clone();
    let open_slot = shared.open.clone();
    let generation = shared.generation.clone();
    let build_task = shared.build_task.clone();
    let media = shared.media.clone();
    let members = shared.members.clone();
    let me = shared.me.lock().map(|m| m.clone()).unwrap_or_default();
    let room_id = chat_id.clone();
    let network = shared
        .chats
        .lock()
        .ok()
        .and_then(|cs| cs.iter().find(|c| c.id == chat_id).map(|c| c.network))
        .unwrap_or(Network::Other);

    // The room is already open at the right focus (and its loop is running):
    // keep it rather than tearing it down and building it again. Dropping
    // the open slot's cancel sender here would have ended its stream. A
    // context window is replaced when the live tail is asked for, and vice
    // versa, even for the same room.
    if !force {
        let open_now = shared
            .open
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|o| (o.room_id.clone(), o.focus.clone())));
        if open_now.as_ref().is_some_and(|(room, open_focus)| {
            keeps_open_timeline(room, open_focus.as_deref(), &room_id, focus.as_deref())
        }) {
            return;
        }
    }
    // Cancel the previous room's subscription before opening the next, and
    // abort a build that is still running: it would compete with this one
    // for the shared client and event cache, and the room the user just
    // picked would wait behind it.
    close_open(shared);
    cancel_media(&media);
    // A build already in flight for an older room must not publish when it
    // finishes; it takes the room label and never touches the slot again.
    let build = generation.fetch_add(1, Ordering::SeqCst) + 1;

    let failed_focus = focus.clone();
    let failed_chat = room_id.clone();
    let handle = rt.spawn(async move {
        let ctx = MapContext::new(me.clone(), network);
        if let Err(e) = run_timeline(
            client,
            room_id,
            ctx,
            events.clone(),
            RoomSlots {
                open: open_slot,
                members,
            },
            BuildTicket { generation, build },
            focus,
        )
        .await
        {
            match failed_focus {
                // The jump can complete visibly instead of waiting forever.
                Some(target) => {
                    events.send(BackendEvent::TimelineContext {
                        chat_id: failed_chat,
                        target,
                        rows: Vec::new(),
                    });
                }
                None => {
                    events.send(BackendEvent::Notice(format!("timeline failed: {e:#}")));
                }
            }
        }
    });
    if let Ok(mut task) = build_task.lock() {
        *task = Some(handle);
    }
}

/// End the open room's loop and abort a build still in flight.
fn close_open(shared: &SessionShared) {
    if let Ok(mut slot) = shared.open.lock()
        && let Some(old) = slot.take()
    {
        let _ = old.cancel.send(());
    }
    if let Ok(mut task) = shared.build_task.lock()
        && let Some(previous) = task.take()
    {
        previous.abort();
    }
}

impl Backend for LiveBackend {
    fn label(&self) -> &str {
        "live"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn can_send(&self) -> bool {
        // This adapter has an outgoing path only when the (off by default)
        // `live-write` feature is compiled in. `ui-rune`'s `AppState::can_compose`
        // checks the same feature independently, so both halves must agree.
        #[cfg(feature = "live-write")]
        {
            true
        }
        #[cfg(not(feature = "live-write"))]
        {
            false
        }
    }

    fn echoes_via_timeline(&self) -> bool {
        cfg!(feature = "live-write")
    }

    fn send_with_reply(&self, chat_id: &str, body: &str, reply_to: Option<&str>) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_send(chat_id, body, reply_to)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, body, reply_to);
            false
        }
    }

    fn send_outgoing(&self, chat_id: &str, outgoing: &crate::backend::Outgoing) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_outgoing(chat_id, outgoing)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, outgoing);
            false
        }
    }

    fn forward(&self, chat_id: &str, content: &crate::forward::ForwardContent) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_forward(chat_id, content)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, content);
            false
        }
    }

    fn members(&self, chat_id: &str) -> Vec<Member> {
        self.shared
            .members
            .lock()
            .ok()
            .and_then(|slot| (slot.0.as_str() == chat_id).then(|| slot.1.clone()))
            .unwrap_or_default()
    }

    /// Ask the room's joined-member store for the composer's picker. One slot:
    /// the answer is only useful for the open chat, and a later room replaces
    /// it. `members_no_sync` reads the local store; an empty store falls back to
    /// the SDK's read-only `/members` fetch.
    fn request_members(&self, chat_id: &str) {
        let Ok(room_id) = OwnedRoomId::try_from(chat_id) else {
            return;
        };
        let Some(client) = self
            .shared
            .client
            .lock()
            .ok()
            .and_then(|client| client.clone())
        else {
            return;
        };
        let Some(room) = client.get_room(&room_id) else {
            return;
        };
        let me = self
            .shared
            .me
            .lock()
            .map(|me| me.clone())
            .unwrap_or_default();
        let chat_id = chat_id.to_owned();
        let shared = self.shared.clone();
        self.rt.spawn(async move {
            let members = room_member_list(&room, &me).await;
            if let Ok(mut slot) = shared.members.lock() {
                *slot = (chat_id.clone(), members.clone());
            }
            shared
                .events
                .send(BackendEvent::Members { chat_id, members });
        });
    }

    /// The info panel's complete roster: fetch the room's `/members` even when
    /// the local store has a few names, and publish it like any member list.
    fn request_full_members(&self, chat_id: &str) {
        let Ok(room_id) = OwnedRoomId::try_from(chat_id) else {
            return;
        };
        let Some(client) = self
            .shared
            .client
            .lock()
            .ok()
            .and_then(|client| client.clone())
        else {
            return;
        };
        let Some(room) = client.get_room(&room_id) else {
            return;
        };
        let me = self
            .shared
            .me
            .lock()
            .map(|me| me.clone())
            .unwrap_or_default();
        let chat_id = chat_id.to_owned();
        let shared = self.shared.clone();
        self.rt.spawn(async move {
            let members = room_member_list_full(&room, &me).await;
            if members.is_empty() {
                return;
            }
            if let Ok(mut slot) = shared.members.lock() {
                *slot = (chat_id.clone(), members.clone());
            }
            shared
                .events
                .send(BackendEvent::Members { chat_id, members });
        });
    }

    fn retry_send(&self, chat_id: &str, txn_id: &str, outgoing: &crate::backend::Outgoing) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_retry(chat_id, txn_id, outgoing)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, txn_id, outgoing);
            false
        }
    }

    fn send_attachment(&self, request: crate::backend::AttachmentRequest) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_attachment(request)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = request;
            false
        }
    }

    fn retry_attachment(&self, chat_id: &str, txn_id: &str) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_retry_attachment(chat_id, txn_id)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, txn_id);
            false
        }
    }

    fn react(&self, chat_id: &str, msg_id: &str, emoji: &str) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_reaction(chat_id, msg_id, emoji)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, msg_id, emoji);
            false
        }
    }

    fn mark_read(&self, chat_id: &str, event_id: &str, private: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_mark_read(chat_id, event_id, private)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, event_id, private);
            false
        }
    }

    fn set_typing(&self, chat_id: &str, typing: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_typing(chat_id, typing)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, typing);
            false
        }
    }

    fn edit(&self, chat_id: &str, msg_id: &str, outgoing: &crate::backend::Outgoing) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_edit(chat_id, msg_id, outgoing)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, msg_id, outgoing);
            false
        }
    }

    fn redact(&self, chat_id: &str, msg_id: &str) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_redact(chat_id, msg_id)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, msg_id);
            false
        }
    }

    fn set_archived(&self, chat_id: &str, archived: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_archive(chat_id, archived)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, archived);
            false
        }
    }

    fn set_pinned(&self, chat_id: &str, pinned: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_pin(chat_id, pinned)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, pinned);
            false
        }
    }

    fn set_favourite_order(&self, chat_id: &str, order: f64) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_favourite_order(chat_id, order)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, order);
            false
        }
    }

    fn set_low_priority(&self, chat_id: &str, low_priority: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_low_priority(chat_id, low_priority)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, low_priority);
            false
        }
    }

    fn set_muted(&self, chat_id: &str, muted: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_mute(chat_id, muted)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, muted);
            false
        }
    }

    fn set_marked_unread(&self, chat_id: &str, unread: bool) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_marked_unread(chat_id, unread)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = (chat_id, unread);
            false
        }
    }

    fn leave_room(&self, chat_id: &str) -> bool {
        #[cfg(feature = "live-write")]
        {
            self.spawn_leave(chat_id)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = chat_id;
            false
        }
    }

    fn start_chat(
        &self,
        contact: &crate::new_chat::Contact,
    ) -> Option<crate::new_chat::StartOutcome> {
        use crate::new_chat::StartOutcome;
        // The common case writes nothing: the bridge already knows the DM.
        if let Some(chat_id) = contact.existing_dm() {
            return Some(StartOutcome::Opened {
                chat_id: chat_id.to_owned(),
                created: false,
            });
        }
        #[cfg(feature = "live-write")]
        {
            self.spawn_start_chat(contact)
        }
        #[cfg(not(feature = "live-write"))]
        {
            let _ = contact;
            None
        }
    }

    fn can_start_chat(&self) -> bool {
        cfg!(feature = "live-write")
    }

    // -- new chat (booplet-k6o) --------------------------------------------

    fn contacts(&self, account_id: &str) -> crate::new_chat::ContactSource {
        use crate::new_chat::ContactSource;
        let Some(account) = self
            .accounts()
            .iter()
            .find(|a| a.account_id() == account_id)
            .cloned()
        else {
            return ContactSource::Unavailable("That account is not loaded yet".to_owned());
        };
        let Some((user_id, token)) = self.session_identity() else {
            return ContactSource::Unavailable("Sign in to look up contacts".to_owned());
        };
        let target = match crate::live_contacts::target(&account, &user_id) {
            Ok(target) => target,
            Err(reason) => return ContactSource::Unavailable(reason),
        };
        let client = match booplet_core::contacts::ContactsClient::new(target, token) {
            Ok(client) => client,
            Err(error) => return ContactSource::Unavailable(error.reason()),
        };
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            let book = crate::live_contacts::load_book(&client, &account).await;
            events.send(BackendEvent::NewChat(Box::new(
                crate::new_chat::NewChatEvent::Contacts(book),
            )));
        });
        ContactSource::Loading
    }

    fn resolve_contact(&self, account_id: &str, query: &str) -> crate::new_chat::Lookup {
        use crate::new_chat::Lookup;
        let query = query.trim().to_owned();
        if query.is_empty() {
            return Lookup::NotFound("Type a phone number or username first".to_owned());
        }
        let Some(account) = self
            .accounts()
            .iter()
            .find(|a| a.account_id() == account_id)
            .cloned()
        else {
            return Lookup::Unavailable("That account is not loaded yet".to_owned());
        };
        let Some((user_id, token)) = self.session_identity() else {
            return Lookup::Unavailable("Sign in to look up contacts".to_owned());
        };
        let target = match crate::live_contacts::target(&account, &user_id) {
            Ok(target) => target,
            Err(reason) => return Lookup::Unavailable(reason),
        };
        let client = match booplet_core::contacts::ContactsClient::new(target, token) {
            Ok(client) => client,
            Err(error) => return Lookup::Unavailable(error.reason()),
        };
        let events = self.shared.events.clone();
        let account_id = account.account_id();
        self.rt.spawn(async move {
            let (contact, error) = match client.resolve(&query).await {
                Ok(Some(contact)) => (
                    Some(crate::live_contacts::contact_from(&account, contact)),
                    None,
                ),
                Ok(None) => (None, Some("No one on this network matches that".to_owned())),
                Err(error) => (None, Some(error.reason())),
            };
            events.send(BackendEvent::NewChat(Box::new(
                crate::new_chat::NewChatEvent::Resolved {
                    account_id,
                    query,
                    contact,
                    error,
                },
            )));
        });
        Lookup::Pending
    }

    fn account_name(&self) -> String {
        self.shared
            .account_name
            .lock()
            .map(|n| n.clone())
            .unwrap_or_else(|_| "Beeper".to_string())
    }

    fn chats(&self) -> Vec<Chat> {
        self.shared
            .chats
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    fn accounts(&self) -> Vec<Account> {
        self.shared
            .accounts
            .lock()
            .map(|a| a.clone())
            .unwrap_or_default()
    }

    fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
        // The live timeline arrives asynchronously; the UI applies the event.
        Vec::new()
    }

    fn request_chat(&self, chat_id: &str) {
        self.build_room(chat_id, None);
    }

    fn request_context(&self, chat_id: &str, msg_id: &str) {
        self.build_room(chat_id, Some(msg_id.to_string()));
    }

    fn can_search_history(&self) -> bool {
        true
    }

    /// Walk the room's decrypted history backwards with `/messages` (the same
    /// read-only request `eventcache` seeds and repairs with), sending one
    /// [`BackendEvent::HistoryBatch`] per page. Stops at the hit cap, the room's
    /// start, or [`Backend::cancel_search`].
    fn search_history(&self, request: crate::search_history::Request) {
        let Some(client) = self.shared.client.lock().ok().and_then(|c| c.clone()) else {
            end_search(&self.shared.events, &request);
            return;
        };
        let Ok(id) = RoomId::parse(&request.chat_id) else {
            end_search(&self.shared.events, &request);
            return;
        };
        let Some(room) = client.get_room(&id) else {
            end_search(&self.shared.events, &request);
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut walks) = self.shared.searches.lock()
            && let Some(old) = walks.insert(request.id, cancel.clone())
        {
            old.store(true, Ordering::SeqCst);
        }
        let events = self.shared.events.clone();
        let walks = self.shared.searches.clone();
        let me = self.shared.me.lock().map(|m| m.clone()).unwrap_or_default();
        let network = self
            .shared
            .chats
            .lock()
            .ok()
            .and_then(|cs| {
                cs.iter()
                    .find(|c| c.id == request.chat_id)
                    .map(|c| c.network)
            })
            .unwrap_or(Network::Other);
        let search_id = request.id;
        self.rt.spawn(async move {
            let mut walk = crate::search_history::Walk::new(request);
            let names = member_names(&room).await;
            let mut ctx = MapContext::new(me, network);
            ctx.names = names;
            let mut from: Option<String> = None;
            loop {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let mut options = MessagesOptions::backward();
                options.limit = UInt::from(crate::search_history::PAGE as u32);
                options.from = from.clone();
                let page = match room.messages(options).await {
                    Ok(page) => page,
                    Err(e) => {
                        // A failed page ends the walk but keeps what was found.
                        events.send(BackendEvent::Notice(format!("history search stopped: {e}")));
                        walk.reached_start();
                        let delta = Vec::new();
                        events.send(BackendEvent::HistoryBatch(walk.batch(delta)));
                        break;
                    }
                };
                let rows: Vec<Msg> = page
                    .chunk
                    .iter()
                    .filter_map(|event| message_event_row(event, &ctx))
                    .collect();
                let delta = walk.feed(&rows);
                let at_start = page.end.is_none();
                if at_start {
                    walk.reached_start();
                }
                let done = walk.done;
                if !events.send(BackendEvent::HistoryBatch(walk.batch(delta))) || done {
                    break;
                }
                match page.end {
                    Some(next) => from = Some(next),
                    None => break,
                }
            }
            if let Ok(mut walks) = walks.lock() {
                walks.remove(&search_id);
            }
        });
    }

    fn cancel_search(&self, id: u64) {
        if let Ok(mut walks) = self.shared.searches.lock()
            && let Some(flag) = walks.remove(&id)
        {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Collect one bounded page of the room's grid media for the info panel
    /// (booplet-rb8): walk `/messages` backwards — the same read-only request
    /// the find bar uses, which decrypts an encrypted room — until the request's
    /// tile limit, the room's start, or [`crate::media_history::MAX_PAGES`].
    /// The batch carries the continuation, so "Load more" resumes rather than
    /// restarting.
    fn media_history(&self, request: crate::media_history::Request) {
        let Some(client) = self.shared.client.lock().ok().and_then(|c| c.clone()) else {
            end_media_walk(&self.shared.events, &request);
            return;
        };
        let Ok(id) = RoomId::parse(&request.chat_id) else {
            end_media_walk(&self.shared.events, &request);
            return;
        };
        let Some(room) = client.get_room(&id) else {
            end_media_walk(&self.shared.events, &request);
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut walks) = self.shared.media_walks.lock()
            && let Some(old) = walks.insert(request.id, cancel.clone())
        {
            old.store(true, Ordering::SeqCst);
        }
        let events = self.shared.events.clone();
        let walks = self.shared.media_walks.clone();
        let me = self.shared.me.lock().map(|m| m.clone()).unwrap_or_default();
        let network = self
            .shared
            .chats
            .lock()
            .ok()
            .and_then(|cs| {
                cs.iter()
                    .find(|c| c.id == request.chat_id)
                    .map(|c| c.network)
            })
            .unwrap_or(Network::Other);
        let walk_id = request.id;
        self.rt.spawn(async move {
            let mut walk = crate::media_history::Walk::new(request);
            let mut ctx = MapContext::new(me, network);
            ctx.names = member_names(&room).await;
            let mut from = walk.request.from.clone();
            let mut pages = 0usize;
            loop {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let mut options = MessagesOptions::backward();
                options.limit = UInt::from(crate::media_history::PAGE as u32);
                options.from = from.clone();
                let page = match room.messages(options).await {
                    Ok(page) => page,
                    Err(_) => {
                        // A failed page ends the pass but keeps what was found;
                        // "Load more" can retry from the same cursor.
                        walk.reached_start();
                        events.send(BackendEvent::MediaBatch(walk.batch(None)));
                        break;
                    }
                };
                let rows: Vec<Msg> = page
                    .chunk
                    .iter()
                    .filter_map(|event| message_event_row(event, &ctx))
                    .collect();
                walk.feed(&rows);
                pages += 1;
                let next = page.end.clone();
                let at_start = next.is_none();
                if at_start {
                    walk.reached_start();
                }
                if walk.done || pages >= crate::media_history::MAX_PAGES {
                    events.send(BackendEvent::MediaBatch(walk.batch(next)));
                    break;
                }
                match next {
                    Some(next) => from = Some(next),
                    None => break,
                }
            }
            if let Ok(mut walks) = walks.lock() {
                walks.remove(&walk_id);
            }
        });
    }

    fn cancel_media_history(&self, id: u64) {
        if let Ok(mut walks) = self.shared.media_walks.lock()
            && let Some(flag) = walks.remove(&id)
        {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Global message search (booplet-2th) is answered from the persistent local
    /// index, which the indexer opens shortly after the session starts.
    fn can_search_messages(&self) -> bool {
        true
    }

    /// The global search layer opened or closed (booplet-8id): the indexer's
    /// backfill checks this flag between pages.
    fn set_search_active(&self, active: bool) {
        self.shared.search_active.store(active, Ordering::Relaxed);
    }

    /// Query the index off the UI thread and answer as
    /// [`BackendEvent::MessageSearch`]. A query that arrives before the index has
    /// opened waits for it briefly instead of answering "nothing".
    fn search_messages(&self, request: crate::global_search::Request) {
        let events = self.shared.events.clone();
        let index_slot = self.shared.index.clone();
        self.rt.spawn(async move {
            let mut waited = 0;
            let index = loop {
                if let Some(index) = index_slot.lock().ok().and_then(|slot| slot.clone()) {
                    break Some(index);
                }
                if waited >= 30 {
                    break None;
                }
                waited += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            };
            let Some(index) = index else {
                events.send(BackendEvent::MessageSearch(crate::global_search::Batch {
                    generation: request.generation,
                    needle: request.needle,
                    ..Default::default()
                }));
                return;
            };
            let needle = request.needle.clone();
            let after = request.after.as_ref().map(|c| (c.ts, c.event_id.clone()));
            let limit = request.limit;
            let filters = request.filters;
            let page = tokio::task::spawn_blocking(move || {
                crate::live_index::query(&index, &needle, after, limit, &filters)
            })
            .await
            .unwrap_or_default();
            let booplet_core::search_index::Page {
                hits,
                scanned,
                more,
                next,
            } = page;
            let hits = hits
                .into_iter()
                .map(crate::search_hits::Hit::from_index)
                .collect();
            let next = next.map(|c| crate::global_search::Cursor {
                ts: c.ts,
                event_id: c.event_id,
            });
            events.send(BackendEvent::MessageSearch(crate::global_search::Batch {
                generation: request.generation,
                needle: request.needle,
                hits,
                scanned,
                more,
                next,
            }));
        });
    }

    fn request_older(&self, chat_id: &str, limit: usize) {
        let Some(timeline) = self.shared.open.lock().ok().and_then(|o| {
            o.as_ref()
                .filter(|o| o.room_id == chat_id)
                .map(|o| o.timeline.clone())
        }) else {
            return;
        };
        let limit = limit.clamp(1, u16::MAX as usize) as u16;
        self.rt.spawn(async move {
            let _ = timeline.paginate_backwards(limit).await;
        });
    }

    /// Rebuild this chat's local event cache from one read-only `/messages` page
    /// (booplet-wm1). Local-only: the cache is a derived copy of server history.
    ///
    /// matrix-sdk 0.19.1 has no usable *per-room* clear. `EventCache::forget_room`
    /// clears the room in the store and reloads its state, but then removes the
    /// room from `by_room` while its state entry remains; the next
    /// `EventCache::room()` calls `StateLock::try_insert_once_with` and fails with
    /// `CacheStateAlreadyExists` (`event_cache/mod.rs` `forget_room` and
    /// `states/mod.rs`). `clear_all_rooms` is the documented path that keeps every
    /// cache handle alive. It clears the whole event cache, so only the requested
    /// room is reseeded here; other rooms refill from `/sync` or their next open.
    fn reload_history(&self, chat_id: &str) {
        let Some(client) = self.shared.client.lock().ok().and_then(|c| c.clone()) else {
            return;
        };
        let Ok(id) = RoomId::parse(chat_id) else {
            return;
        };
        let Some(room) = client.get_room(&id) else {
            return;
        };
        let shared = self.shared.clone();
        let rt = self.rt.handle().clone();
        let chat = chat_id.to_string();
        self.rt.spawn(async move {
            // The old timeline holds the cache being cleared: end it first so it
            // does not replay a clear into a room the reader is leaving.
            close_open(&shared);
            if let Err(e) = client.event_cache().clear_all_rooms().await {
                shared.events.send(BackendEvent::Notice(format!(
                    "could not reload this chat's history: {e:#}"
                )));
                return;
            }
            if let Err(e) = booplet_core::eventcache::seed_from_history(&client, &room).await {
                shared.events.send(BackendEvent::Notice(format!(
                    "could not reload this chat's history: {e:#}"
                )));
            }
            spawn_build(&shared, &rt, chat, None, true);
        });
    }

    /// Page a focused context window toward the live tail (booplet-38b). The
    /// live tail has no forward page, so a room open at its tail is a no-op; the
    /// rows of a context window arrive through the same diff stream as any other
    /// page, and the answer says whether the room's newest event is now loaded.
    fn request_newer(&self, chat_id: &str, limit: usize) {
        let Some(timeline) = self.shared.open.lock().ok().and_then(|o| {
            o.as_ref()
                .filter(|o| o.room_id == chat_id && o.focus.is_some())
                .map(|o| o.timeline.clone())
        }) else {
            return;
        };
        let limit = limit.clamp(1, u16::MAX as usize) as u16;
        let events = self.shared.events.clone();
        let chat_id = chat_id.to_string();
        self.rt.spawn(async move {
            match timeline.paginate_forwards(limit).await {
                Ok(at_end) => {
                    events.send(BackendEvent::TimelineEnd { chat_id, at_end });
                }
                // A failed page is not the end of the room: leave the affordance
                // up so the reader can ask again.
                Err(_) => {
                    events.send(BackendEvent::TimelineEnd {
                        chat_id,
                        at_end: false,
                    });
                }
            }
        });
    }

    fn take_events(&self) -> Option<Receiver<BackendEvent>> {
        self.rx.lock().ok().and_then(|mut rx| rx.take())
    }

    fn set_waker(&self, waker: WakeFn) {
        if let Ok(mut slot) = self.shared.events.wake.lock() {
            *slot = Some(waker);
        }
    }

    fn sign_in(&self, request: AuthRequest) -> bool {
        // The step runs on the live runtime; its outcome arrives as
        // `BackendEvent::Auth`. One step at a time is enough for the sheet.
        self.auth.handle(request);
        true
    }

    fn avatar(&self, chat_id: &str) -> Option<Avatar> {
        self.shared
            .avatars
            .lock()
            .ok()
            .and_then(|map| map.get(chat_id).cloned())
    }

    fn request_avatar(&self, chat_id: &str, px: u32) {
        let Some(avatar) = self.avatar(chat_id) else {
            return;
        };
        let spec = avatar.spec();
        self.request_media(MediaRequest {
            key: spec.cache_key(px),
            spec,
            px,
        });
    }

    fn request_media(&self, request: MediaRequest) {
        let Some(client) = self.shared.client.lock().ok().and_then(|c| c.clone()) else {
            return;
        };
        // One fetch per key: a second request for a key already in flight is a
        // no-op, and the UI's planner de-duplicates before it gets here.
        if self
            .shared
            .media
            .lock()
            .map(|map| map.contains_key(&request.key))
            .unwrap_or(false)
        {
            return;
        }
        let events = self.shared.events.clone();
        let key = request.key.clone();
        let spec = request.spec;
        let px = request.px;
        let started = std::time::Instant::now();
        let in_flight = self.shared.media.clone();
        let fetched = key.clone();
        let kind = spec.kind;
        let avatar = spec.avatar;
        // A voice note is played, not painted: ask for the original file. A
        // file card is saved on demand, so it asks for the original too. Every
        // other kind is a picture the bubble draws, so a thumbnail is enough. A
        // lightbox strip thumb (`view:thumb:`) is thumbnail-only: a refused
        // thumbnail must not turn a row of 112 px cells into full downloads.
        let mode = if matches!(kind, Media::Voice | Media::File) {
            Fetch::File
        } else if key.starts_with("view:thumb:") {
            Fetch::ThumbnailOnly
        } else {
            Fetch::Thumbnail
        };
        let handle = self.rt.spawn(async move {
            let result = live_media::fetch(&client, &spec, px, mode).await;
            // The fetch is no longer in flight: drop our own entry before the UI
            // hears about it. Without this a key that was delivered, evicted from
            // the texture LRU and asked for again was silently ignored for the
            // rest of the session.
            if let Ok(mut map) = in_flight.lock() {
                map.remove(&fetched);
            }
            match result {
                Ok(bytes) => {
                    trace(format_args!(
                        "media: {} {} bytes ({}), {kind:?}{}, {} px, {:?}",
                        key_label(&key),
                        bytes.len(),
                        live_media::sniff_image(&bytes),
                        if avatar { " avatar" } else { "" },
                        px,
                        started.elapsed()
                    ));
                    events.send(BackendEvent::Media {
                        key,
                        bytes: Arc::from(bytes.into_boxed_slice()),
                    });
                }
                Err(e) => {
                    trace(format_args!(
                        "media: {} failed after {:?}: {e:#}",
                        key_label(&key),
                        started.elapsed()
                    ));
                    events.send(BackendEvent::MediaFailed { key });
                }
            }
        });
        if let Ok(mut map) = self.shared.media.lock() {
            map.insert(request.key, handle);
        }
    }

    fn cancel_media(&self, key: &str) {
        if let Ok(mut map) = self.shared.media.lock() {
            if let Some(handle) = map.remove(key) {
                handle.abort();
                self.shared.events.wake_now();
                trace(format_args!(
                    "media: cancel {} ({} still in flight)",
                    key_label(key),
                    map.len()
                ));
            }
        }
    }

    fn request_save_media(&self, request: SaveMediaRequest) {
        let Some(client) = self.shared.client.lock().ok().and_then(|c| c.clone()) else {
            return;
        };
        // One task per key, like a media fetch: a second request for the same
        // attachment while it is downloading would only duplicate the bytes.
        if self
            .shared
            .saves
            .lock()
            .map(|map| map.contains_key(&request.key))
            .unwrap_or(false)
        {
            return;
        }
        let events = self.shared.events.clone();
        let key = request.key.clone();
        let spec = request.spec;
        let part = request.part;
        let started = std::time::Instant::now();
        let in_flight = self.shared.saves.clone();
        let fetched = key.clone();
        let handle = self.rt.spawn(async move {
            let progress_key = key.clone();
            let progress_events = events.clone();
            let result =
                live_media::stream_original(&client, &spec, &part, move |received, total| {
                    progress_events.send(BackendEvent::SaveProgress {
                        key: progress_key.clone(),
                        received,
                        total,
                    });
                })
                .await;
            // The save is no longer in flight: drop our own entry before the UI
            // hears about it, so a second press starts a new one.
            if let Ok(mut map) = in_flight.lock() {
                map.remove(&fetched);
            }
            match result {
                Ok(bytes) => {
                    trace(format_args!(
                        "media: save {} {} bytes, {:?}",
                        key_label(&key),
                        bytes,
                        started.elapsed()
                    ));
                    events.send(BackendEvent::SaveFinished { key });
                }
                Err(e) => {
                    trace(format_args!(
                        "media: save {} failed after {:?}: {e:#}",
                        key_label(&key),
                        started.elapsed()
                    ));
                    // `stream_original` removed its part files already.
                    events.send(BackendEvent::SaveFailed {
                        key,
                        why: format!("{e:#}"),
                    });
                }
            }
        });
        if let Ok(mut map) = self.shared.saves.lock() {
            map.insert(request.key, handle);
        }
    }

    fn cancel_save(&self, key: &str) {
        let Ok(mut map) = self.shared.saves.lock() else {
            return;
        };
        if let Some(handle) = map.remove(key) {
            // The task's cleanup guard removes the part file when the future
            // is dropped mid-download (booplet-nhu).
            handle.abort();
            self.shared.events.wake_now();
            trace(format_args!(
                "media: cancel save {} ({} still in flight)",
                key_label(key),
                map.len()
            ));
        }
    }
}

/// The room already open (and its loop running) at the same focus is the one
/// just asked for: keep it. A context window and the live tail are different
/// views of one room, so asking for the other replaces it.
fn keeps_open_timeline(
    open_room: &str,
    open_focus: Option<&str>,
    room: &str,
    focus: Option<&str>,
) -> bool {
    open_room == room && open_focus == focus
}

/// Abort every media fetch (the chat is being left, or the app is closing).
fn cancel_media(media: &Arc<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>>) {
    if let Ok(mut map) = media.lock() {
        let count = map.len();
        for (_, handle) in map.drain() {
            handle.abort();
        }
        if count > 0 {
            trace(format_args!("media: cancel all {count} in flight"));
        }
    }
}

/// A cache key in the trace without the mxc (a media id is account data; the
/// trace carries hashes, sizes and times only).
fn key_label(key: &str) -> String {
    format!("{:08x}", (crate::seed::hash64(key) >> 32) as u32)
}

/// An event id in the trace, hashed: ids are account data and never printed.
fn id_label(id: &str) -> String {
    format!("{:08x}", (crate::seed::hash64(id) >> 32) as u32)
}

impl Drop for LiveBackend {
    fn drop(&mut self) {
        // Abort the session and room builds, end the open timeline and cancel
        // media fetches. The runtime is dropped right after this.
        self.shared.stop_session();
    }
}

/// Build the room's live timeline. Receipt tracking is observation-only: this
/// module never calls a receipt-sending method.
async fn open_timeline(room: &matrix_sdk::Room, focus: Option<&str>) -> Result<Arc<Timeline>> {
    let focus = match focus {
        // A permalink view: the SDK fetches `/context` for the event and hands
        // back a window around it. Twenty events each way fills a viewport and
        // a little more, without pretending to be the room's tail.
        Some(target) => TimelineFocus::Event {
            target: EventId::parse(target).context("parsing the focused event id")?,
            num_context_events: 20,
            thread_mode: TimelineEventFocusThreadMode::Automatic {
                hide_threaded_events: false,
            },
        },
        None => TimelineFocus::Live {
            hide_threaded_events: false,
        },
    };
    let timeline = TimelineBuilder::new(room)
        .with_focus(focus)
        .track_read_marker_and_receipts(TimelineReadReceiptTracking::AllEvents)
        .with_date_divider_mode(DateDividerMode::Daily)
        .event_filter(|event, rules| {
            if let matrix_sdk::ruma::events::AnySyncTimelineEvent::MessageLike(msg) = event
                && msg.event_type().to_string() == "com.beeper.message_send_status"
            {
                return true;
            }
            default_event_filter(event, rules)
        })
        .build()
        .await
        .context("building the room timeline")?;
    Ok(Arc::new(timeline))
}

// The one open room, the timeline stream, item decoding and diagnostics live
// in the `timeline`, `decode`, `rows` and `diag` submodules (booplet-wz9); the
// glob imports keep every helper in this module's scope, and the submodules can
// see this module's private items through `super::*`.
use decode::*;
use diag::*;
use rows::*;
use timeline::*;
// Used by the global indexer, which builds the same name map.
pub(crate) use timeline::member_names;

/// Starting a DM (booplet-k6o). The read half is in the trait impl; this block
/// is the one place that asks a bridge to **create** a portal, and it exists
/// only in a `live-write` build.
#[cfg(feature = "live-write")]
impl LiveBackend {
    /// Ask the bridge to create (or find) the DM, then report the room id.
    ///
    /// The bridge's answer is what the user's next sync picks up as a new room;
    /// the UI selects it immediately from the reply so the composer is ready
    /// before the room's timeline arrives.
    fn spawn_start_chat(
        &self,
        contact: &crate::new_chat::Contact,
    ) -> Option<crate::new_chat::StartOutcome> {
        if contact.id.trim().is_empty() {
            return None;
        }
        let account = self
            .accounts()
            .into_iter()
            .find(|a| a.account_id() == contact.account_id)?;
        let (user_id, token) = self.session_identity()?;
        let target = crate::live_contacts::target(&account, &user_id).ok()?;
        let contact = contact.clone();
        let events = self.shared.events.clone();
        self.rt.spawn(async move {
            let reply = crate::live_write::create_dm(&target, &token, &contact.id).await;
            match reply {
                Ok(room_id) => events.send(BackendEvent::NewChat(Box::new(
                    crate::new_chat::NewChatEvent::Started {
                        chat_id: room_id,
                        contact,
                        created: true,
                    },
                ))),
                Err(error) => events.send(BackendEvent::NewChat(Box::new(
                    crate::new_chat::NewChatEvent::Failed {
                        account_id: contact.account_id.clone(),
                        message: error.to_string(),
                    },
                ))),
            }
        });
        Some(crate::new_chat::StartOutcome::Pending)
    }
}

#[cfg(test)]
mod tests;
