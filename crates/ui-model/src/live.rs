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
fn diff_rows(diffs: &[RoomDiff]) -> usize {
    diffs
        .iter()
        .map(|diff| match diff {
            RoomDiff::Reset(rows) => rows.len(),
            RoomDiff::Added(_) | RoomDiff::Updated(_) => 1,
            RoomDiff::Removed { .. } => 0,
        })
        .sum()
}

/// Turn core `RoomDiff`s into UI diffs and keep the backend's own snapshot in
/// step, so a late `chats()` call (a test, a second window) sees the same rows.
/// Room avatar mxc URIs are kept here too: the plain `Chat` shape carries a
/// gradient seed, not the live blob, and the media layer asks by mxc.
fn publish(
    events: &Events,
    chats: Arc<Mutex<Vec<Chat>>>,
    avatars: &Arc<Mutex<HashMap<String, Avatar>>>,
    diffs: Vec<RoomDiff>,
) {
    let mut out = Vec::with_capacity(diffs.len());
    let mut snapshot = chats.lock().unwrap_or_else(|e| e.into_inner());
    for diff in diffs {
        match diff {
            RoomDiff::Reset(rows) => {
                let mut rows_out: Vec<Chat> = rows.iter().map(chat_from_row).collect();
                rows_out.sort_by(inbox_order);
                *snapshot = rows_out.clone();
                note_avatars(avatars, &rows);
                out = vec![ChatDiff::Reset(rows_out)];
            }
            RoomDiff::Added(row) => {
                let chat = chat_from_row(&row);
                snapshot.push(chat.clone());
                snapshot.sort_by(inbox_order);
                note_avatar(avatars, &row);
                out.push(ChatDiff::Added(chat));
            }
            RoomDiff::Updated(row) => {
                let chat = chat_from_row(&row);
                if let Some(slot) = snapshot.iter_mut().find(|c| c.id == chat.id) {
                    *slot = chat.clone();
                }
                note_avatar(avatars, &row);
                out.push(ChatDiff::Set(chat));
            }
            RoomDiff::Removed { room_id } => {
                snapshot.retain(|c| c.id != room_id);
                if let Ok(mut map) = avatars.lock() {
                    map.remove(&room_id);
                }
                out.push(ChatDiff::Remove(room_id));
            }
        }
    }
    drop(snapshot);
    if !out.is_empty() {
        events.send(BackendEvent::ChatDiffs(out));
    }
}

fn note_avatars(avatars: &Arc<Mutex<HashMap<String, Avatar>>>, rows: &[RoomRow]) {
    let mut map = avatars.lock().unwrap_or_else(|e| e.into_inner());
    map.clear();
    for row in rows {
        if let Some(avatar) = avatar_from_row(row) {
            map.insert(row.room_id.clone(), avatar);
        }
    }
}

fn note_avatar(avatars: &Arc<Mutex<HashMap<String, Avatar>>>, row: &RoomRow) {
    if let Ok(mut map) = avatars.lock() {
        match avatar_from_row(row) {
            Some(avatar) => {
                map.insert(row.room_id.clone(), avatar);
            }
            None => {
                map.remove(&row.room_id);
            }
        }
    }
}

/// The row's chat avatar: its mxc URI plus the encrypted `avatar_file` when
/// Beeper sent one instead of a plain avatar.
fn avatar_from_row(row: &RoomRow) -> Option<Avatar> {
    let mxc = row.avatar_url.as_deref().filter(|url| !url.is_empty())?;
    Some(match &row.avatar_file {
        Some(json) => Avatar::encrypted(mxc, json.clone()),
        None => Avatar::plain(mxc),
    })
}

fn chat_from_row(row: &RoomRow) -> Chat {
    let network = Network::from_row(row.network.as_deref());
    let mut chat = Chat::empty(row.room_id.clone(), &row.name, network);
    chat.is_dm = row.chat_type == booplet_core::classify::ChatType::Dm;
    chat.members = row.members.max(2);
    chat.member_names = row.member_names.clone();
    chat.avatar_seed = crate::seed::hash64(&row.name);
    chat.ts = row.ts_ms.max(0) / 1000;
    chat.unread = row.unread_messages.max(u32::from(row.marked_unread));
    chat.mention = row.highlights > 0;
    chat.muted = row.muted;
    chat.pinned = row.pinned;
    chat.favourite_order = row.pin_order;
    chat.archived = row.archived;
    chat.preview = row.preview_line();
    chat.caps = row.caps;
    if row.preview_own {
        chat.tick = Tick::Sent;
    }
    chat
}

fn accounts_from_inventory(inv: &BridgeInventory) -> Vec<Account> {
    let mut out = Vec::new();
    for bridge in &inv.bridges {
        let network = Network::from_bridge_id(&bridge.network);
        let logins: Vec<_> = inv
            .accounts
            .iter()
            .filter(|a| a.bridge_id == bridge.bridge_id)
            .collect();
        if logins.is_empty() {
            // Beeper lists every bridge it provisions (the cloud iMessage and
            // SMS bridges included) whether or not the user ever linked an
            // account. Whatever the bridge's own state, with no login it is an
            // offer, not a set-up account: report it as unconfigured so it gets
            // no inbox chip (booplet-vh0) and settings offers to set it up.
            out.push(Account {
                network,
                display_name: bridge.network_display.clone(),
                state: AccountState::Unconfigured,
                bridge_id: bridge.bridge_id.clone(),
                login_id: None,
                username: None,
                message: None,
            });
            continue;
        }
        for login in logins {
            out.push(Account {
                network,
                display_name: login
                    .display_name
                    .clone()
                    .or_else(|| login.username.clone())
                    .unwrap_or_else(|| login.network_display.clone()),
                state: AccountState::from_bridge(&login.state),
                bridge_id: login.bridge_id.clone(),
                login_id: Some(login.login_id.clone()),
                username: login.username.clone(),
                message: login.message.clone(),
            });
        }
    }
    out
}

fn account_label(user_id: &str) -> String {
    let local = user_id
        .split(':')
        .next()
        .unwrap_or(user_id)
        .trim_start_matches('@');
    let base = local.rsplit_once('.').map(|(_, b)| b).unwrap_or(local);
    let mut chars = base.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Beeper".to_string(),
    }
}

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

// ---------------------------------------------------------------------------
// One open room
// ---------------------------------------------------------------------------

/// The shared slots one room build publishes into: its open timeline and the
/// composer's `@` picker member cache.
struct RoomSlots {
    open: Arc<Mutex<Option<OpenTimeline>>>,
    members: Arc<Mutex<(String, Vec<Member>)>>,
}

/// The generation counter plus this build's number: a build publishes only while
/// it is still the newest request.
struct BuildTicket {
    generation: Arc<AtomicU64>,
    build: u64,
}

impl BuildTicket {
    fn current(&self) -> bool {
        self.generation.load(Ordering::SeqCst) == self.build
    }
}

async fn run_timeline(
    client: matrix_sdk::Client,
    room_id: String,
    mut ctx: MapContext,
    events: Events,
    slots: RoomSlots,
    ticket: BuildTicket,
    focus: Option<String>,
) -> Result<()> {
    let RoomSlots {
        open: open_slot,
        members: members_slot,
    } = slots;
    let id = RoomId::parse(&room_id).context("parsing the room id")?;
    let Some(room) = client.get_room(&id) else {
        if let Some(target) = focus {
            // Do not leave the UI in "loading around that message" forever.
            events.send(BackendEvent::TimelineContext {
                chat_id: room_id,
                target,
                rows: Vec::new(),
            });
        }
        return Ok(());
    };
    let label = room_label(&room_id);
    let opened_at = std::time::Instant::now();
    let current = || ticket.current();

    // Ephemeral typing (receiving only). The list is user ids; a name comes from
    // the room's joined-member store, and an id the client cannot name is left
    // out rather than drawn as `@user:server`. The guard keeps the handler
    // alive for as long as this room's loop runs.
    let (_typing_guard, mut typing_rx) = room.subscribe_to_typing_notifications();
    let member_names = member_names(&room).await;
    // The composer's `@` picker can open as soon as the chat does; publish the
    // same member store it would ask for (the fetch is local, no request).
    let members = room_member_list(&room, &ctx.me).await;
    if let Ok(mut slot) = members_slot.lock() {
        *slot = (room_id.clone(), members.clone());
    }
    events.send(BackendEvent::Members {
        chat_id: room_id.clone(),
        members,
    });
    // Reaction senders are user ids; the same member store names them for the
    // "who reacted" list. Unknown ids fall back to their localpart in the mapper.
    ctx.names = member_names.clone();

    // What the event cache can hand a live timeline *before* this open. Only a
    // non-empty cache can have a stale tail, and a context window is not the
    // tail: it fetches its own `/context` rows.
    let cached_tail = if focus.is_none() {
        cache_tail(&client, &id).await
    } else {
        None
    };
    if !current() {
        trace(format_args!("{label}: superseded before it opened"));
        return Ok(());
    }
    let timeline = open_timeline(&room, focus.as_deref()).await?;
    // The user moved on while this room was building: a live matrix-sdk-ui
    // timeline keeps working from the event cache, so the room's own build must
    // not take the slot (that would cancel the timeline the user is reading).
    if !current() {
        trace(format_args!(
            "{label}: superseded after building in {:?}; not publishing",
            opened_at.elapsed()
        ));
        return Ok(());
    }
    // Publish the timeline before the first page so a scroll during the initial
    // fill can page history (the UI's "older" request targets it by room).
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    if let Ok(mut slot) = open_slot.lock() {
        *slot = Some(OpenTimeline {
            room_id: room_id.clone(),
            timeline: timeline.clone(),
            cancel: cancel_tx,
            focus: focus.clone(),
            #[cfg(feature = "live-write")]
            outgoing: Default::default(),
        });
    }
    let (mut items, mut stream) = timeline.subscribe().await;
    // Local echoes already in the cache (a reopened room with a pending send)
    // get their retry handles registered with the first page.
    note_echoes(&open_slot, &room_id, items.iter());
    trace(format_args!(
        "{label}: opened with {} source items in {:?}",
        items.len(),
        opened_at.elapsed()
    ));

    let inputs: Vec<_> = items.iter().map(|item| decode_item(item, &ctx)).collect();
    let (mut window, _) = TimelineWindow::from_inputs(ctx.clone(), inputs);
    let mut at_start = false;
    if !current() {
        trace(format_args!("{label}: superseded before the first page"));
        return Ok(());
    }
    // Counts only: what the room holds decides whether probe 8 can use it, and a
    // count is not private content.
    trace_media_summary(&label, &window.rows());
    // Publish what the cache already holds (booplet-wm1). This used to wait for
    // `fill_initial` to collect a screenful, so a room whose cache was empty but
    // whose `/messages` page was slow showed nothing for seconds even though the
    // UI was ready. Everything below fills the pane in the background and sends
    // incremental prepends.
    if let Some(target) = focus.clone() {
        // A context window: the UI shows a "back to latest" banner, and the
        // target is rung by its id.
        if !events.send(BackendEvent::TimelineContext {
            chat_id: room_id.clone(),
            target,
            rows: window.rows(),
        }) {
            return Ok(());
        }
    } else {
        if !events.send(BackendEvent::TimelineReadPosition {
            chat_id: room_id.clone(),
            read_through: window.read_through(),
        }) {
            return Ok(());
        }
        if !events.send(BackendEvent::TimelineReset {
            chat_id: room_id.clone(),
            rows: window.rows(),
        }) {
            return Ok(());
        }
    }
    // No cached timeline and therefore no pagination token: matrix-sdk would
    // wait 3 s for a `prev_batch`. Seed the newest page from history *after* the
    // first paint; the page reaches the open timeline through the same event
    // cache diff stream as any other back-pagination. A chat switch cancels the
    // request instead of leaving it to finish unseen.
    if cached_tail.is_none() && focus.is_none() {
        tokio::select! {
            _ = &mut cancel_rx => return Ok(()),
            _ = seed_history(&client, &room, &label) => {}
        }
    }
    // A live reply carries only its target's event id until somebody asks the
    // timeline for the details; without this request every quote drew "…".
    let mut reply_retries = ReplyRetries::new();
    ask_for_reply_details(&timeline, window.msgs(), &mut reply_retries);

    // A live matrix-sdk-ui timeline can only paginate *backwards*, so anything
    // the event cache missed at the tail is invisible forever. Compare the
    // cache tail with the server (one read-only `/messages` page) and rebuild
    // from the newest page when the store is behind. Old rows stay on screen
    // until the repaired snapshot arrives.
    if let Some(cached) = cached_tail {
        let server_newest = remote_tail(&room).await;
        trace(format_args!(
            "{label}: tail check: cache {} events, newest {}, order {}; server newest {}",
            cached.count,
            clock(cached.newest),
            if cached.inverted {
                "INVERTED"
            } else {
                "ascending"
            },
            server_newest.map_or_else(|| "-".to_owned(), clock)
        ));
        let stale = stale_tail(cached.newest, server_newest);
        if cached.inverted || stale.is_some() {
            match stale {
                Some(server_newest) => trace(format_args!(
                    "{label}: STALE TAIL: server is {} ms ahead; clearing the event cache",
                    server_newest - cached.newest
                )),
                // A cache seeded by the old `dir=b` path has the right newest
                // event in the wrong order, so the timestamp probe alone can
                // never see it. Clear it the same way.
                None => trace(format_args!(
                    "{label}: INVERTED CACHE: the chunk's adjacent pairs mostly descend; clearing the event cache"
                )),
            }
            // `forget_room` leaves a state entry behind in matrix-sdk 0.19 and
            // later `event_cache().room()` calls fail; the documented
            // "clear everything, keep the handles" path is the safe repair.
            match client.event_cache().clear_all_rooms().await {
                Ok(()) => {
                    drain_until_cleared(&mut stream, &mut window, &mut items, &ctx).await;
                    seed_history(&client, &room, &label).await;
                    let late = drain_quiet(&mut stream, &mut window, &mut items, &ctx).await;
                    trace(format_args!(
                        "{label}: repaired: {late} late batches, {} rows",
                        window.visible_len()
                    ));
                    // The repair is only useful if the rebuilt cache is ordered;
                    // say so instead of leaving the next open to discover it.
                    if let Some(after) = cache_tail(&client, &id).await {
                        trace(format_args!(
                            "{label}: repaired cache: {} events, order {}",
                            after.count,
                            if after.inverted {
                                "INVERTED"
                            } else {
                                "ascending"
                            }
                        ));
                    }
                    trace_media_summary(&label, &window.rows());
                    if !events.send(BackendEvent::TimelineReadPosition {
                        chat_id: room_id.clone(),
                        read_through: window.read_through(),
                    }) {
                        return Ok(());
                    }
                    if !events.send(BackendEvent::TimelineReset {
                        chat_id: room_id.clone(),
                        rows: window.rows(),
                    }) {
                        return Ok(());
                    }
                    ask_for_reply_details(&timeline, window.msgs(), &mut reply_retries);
                }
                Err(e) => trace(format_args!(
                    "{label}: could not clear the event cache: {e}"
                )),
            }
        }
    }

    let mut fill_tick = tokio::time::interval(std::time::Duration::from_millis(400));
    fill_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut cancel_rx => break,
            _ = fill_tick.tick() => {
                // Safety net for a timeline that was still empty when built:
                // keep asking for history until the pane can fill a viewport.
                // A context window is not filled: it is visibly a window.
                if focus.is_none() && !at_start && window.visible_len() < INITIAL_VISIBLE_TARGET {
                    match timeline.paginate_backwards(30).await {
                        Ok(hit_start) => {
                            trace(format_args!(
                                "{label}: fill paginated: hit_start={hit_start}, {} rows",
                                window.visible_len()
                            ));
                            at_start = hit_start;
                        }
                        Err(e) => trace(format_args!("{label}: back-pagination failed: {e}")),
                    }
                }
                // A failed (or unresolved) quote-detail request is retried on
                // this tick, which respects the retry's 30 s backoff; without
                // it a transient failure pinned "…" until the room reopened.
                ask_for_reply_details(&timeline, window.msgs(), &mut reply_retries);
            }
            typing = typing_rx.recv() => {
                // A sync's `m.typing` list replaces the previous one. Lagged
                // updates are dropped: the next list is authoritative anyway.
                if let Ok(ids) = typing {
                    let names: Vec<String> = ids
                        .iter()
                        .filter_map(|id| member_names.get(id.as_str()).cloned())
                        .collect();
                    if !events.send(BackendEvent::Typing {
                        chat_id: room_id.clone(),
                        names,
                    }) {
                        return Ok(());
                    }
                }
            }
            batch = stream.next() => {
                match batch {
                    Some(diffs) => {
                        note_echo_diff(&open_slot, &room_id, &diffs);
                        let mut changes = Vec::new();
                        for diff in diffs {
                            apply_source(&mut window, &mut items, diff, &ctx, &mut changes);
                        }
                        if !changes.is_empty() {
                            if !events.send(BackendEvent::TimelineChanges {
                                chat_id: room_id.clone(),
                                changes,
                            }) {
                                return Ok(());
                            }
                            ask_for_reply_details(
                                &timeline,
                                window.msgs(),
                                &mut reply_retries,
                            );
                        }
                    }
                    None => break,
                }
            }
        }
    }
    Ok(())
}

/// Remember the `SendHandle` behind each local echo in `items`, keyed by the
/// transaction id the UI's row uses. The handle is the SDK's own (exposed by the
/// echo), so a retry re-queues exactly the event the user sees.
#[cfg(feature = "live-write")]
fn note_echoes<'a>(
    open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    room_id: &str,
    items: impl Iterator<Item = &'a Arc<TimelineItem>>,
) {
    let mut found = Vec::new();
    for item in items {
        let Some(event) = item.as_event() else {
            continue;
        };
        if !event.is_local_echo() {
            continue;
        }
        let Some(txn) = event.transaction_id() else {
            continue;
        };
        let Some(handle) = event.local_echo_send_handle() else {
            continue;
        };
        found.push((txn.to_string(), handle));
    }
    if found.is_empty() {
        return;
    }
    if let Ok(mut slot) = open_slot.lock()
        && let Some(open) = slot.as_mut()
        && open.room_id == room_id
    {
        for (txn, handle) in found {
            open.outgoing.insert(&txn, handle);
        }
    }
}

#[cfg(not(feature = "live-write"))]
fn note_echoes<'a>(
    _open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    _room_id: &str,
    _items: impl Iterator<Item = &'a Arc<TimelineItem>>,
) {
}

/// The same for a stream batch, before it is applied.
#[cfg(feature = "live-write")]
fn note_echo_diff(
    open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    room_id: &str,
    diffs: &[VectorDiff<Arc<TimelineItem>>],
) {
    for diff in diffs {
        match diff {
            VectorDiff::Append { values } | VectorDiff::Reset { values } => {
                note_echoes(open_slot, room_id, values.iter());
            }
            VectorDiff::PushFront { value }
            | VectorDiff::PushBack { value }
            | VectorDiff::Insert { value, .. }
            | VectorDiff::Set { value, .. } => {
                note_echoes(open_slot, room_id, std::iter::once(value));
            }
            _ => {}
        }
    }
}

#[cfg(not(feature = "live-write"))]
fn note_echo_diff(
    _open_slot: &Arc<Mutex<Option<OpenTimeline>>>,
    _room_id: &str,
    _diffs: &[VectorDiff<Arc<TimelineItem>>],
) {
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

/// Tell the UI a walk ended before it could start (no session, no room). The
/// find bar then says how far it got instead of waiting on a batch that will
/// never come.
fn end_search(events: &Events, request: &crate::search_history::Request) {
    events.send(BackendEvent::HistoryBatch(crate::search_history::Batch {
        search_id: request.id,
        chat_id: request.chat_id.clone(),
        hits: Vec::new(),
        scanned: 0,
        at_start: false,
        done: true,
    }));
}

/// Answer a media request the backend cannot run (no client or room yet) with
/// an empty, finished batch, so the panel's "Load more" row cannot sit in a
/// loading state forever.
fn end_media_walk(events: &Events, request: &crate::media_history::Request) {
    events.send(BackendEvent::MediaBatch(crate::media_history::Batch {
        id: request.id,
        chat_id: request.chat_id.clone(),
        tiles: Vec::new(),
        next: None,
        scanned: 0,
        at_start: true,
        done: true,
    }));
}

/// The room's joined members by user id, for display names the event itself
/// does not carry (reaction senders, a `/messages` row's sender, an index row's
/// sender).
pub(crate) async fn member_names(room: &matrix_sdk::Room) -> HashMap<String, String> {
    room.members_no_sync(RoomMemberships::JOIN)
        .await
        .map(|members| {
            members
                .into_iter()
                .map(|member| {
                    let name = member
                        .display_name()
                        .map(str::to_owned)
                        .unwrap_or_else(|| member.user_id().localpart().to_owned());
                    (member.user_id().to_string(), name)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The room's joined members, for the composer's `@` picker and the info panel's
/// roster.
///
/// Read-only: the local member store first, then the SDK's `/members` fetch when
/// the store is still empty (a freshly joined room). Every joined member is
/// returned, this account included and marked [`Member::is_me`]: the panel shows
/// the full roster, while the `@` picker filters self out (you cannot mention
/// yourself).
pub(crate) async fn room_member_list(room: &matrix_sdk::Room, me: &str) -> Vec<Member> {
    let mut members = room
        .members_no_sync(RoomMemberships::JOIN)
        .await
        .unwrap_or_default();
    if members.is_empty() {
        members = room
            .members(RoomMemberships::JOIN)
            .await
            .unwrap_or_default();
    }
    member_rows(members, me)
}

/// The room's **complete** joined members, for the info panel's roster
/// (booplet-rb8).
///
/// Unlike [`room_member_list`] this always asks the SDK for `/members` (a read)
/// instead of trusting the lazily filled local store: classic sync loads only
/// the senders it has seen, and a room with 40 people can hold five names. It
/// paginates internally, so a large room costs several requests once, when the
/// panel is opened and the store is short.
pub(crate) async fn room_member_list_full(room: &matrix_sdk::Room, me: &str) -> Vec<Member> {
    let known = room
        .members_no_sync(RoomMemberships::JOIN)
        .await
        .unwrap_or_default();
    let members = room.members(RoomMemberships::JOIN).await.unwrap_or(known);
    member_rows(members, me)
}

/// Map SDK members to the plain [`Member`] the UI keeps, self first.
fn member_rows(members: Vec<matrix_sdk::room::RoomMember>, me: &str) -> Vec<Member> {
    let mut out: Vec<Member> = members
        .into_iter()
        .map(|member| {
            let name = member
                .display_name()
                .map(str::to_owned)
                .unwrap_or_else(|| member.user_id().localpart().to_owned());
            let is_me = member.user_id().as_str() == me;
            Member {
                user_id: member.user_id().to_string(),
                name,
                avatar: member
                    .avatar_url()
                    .map(|mxc| Avatar::plain(mxc.to_string())),
                is_me,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.is_me
            .cmp(&a.is_me)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.user_id.cmp(&b.user_id))
    });
    out
}

/// Map one `/messages` event to a row for the history walks (the find bar's
/// text search and the info panel's shared media).
///
/// `/messages` already decrypts when it can, so an encrypted room is read
/// exactly like a plain one. Only original room messages are candidates: a
/// membership change, a reaction or a redaction has nothing to find, and an
/// undecryptable event is skipped rather than sent to the UI as an empty row.
fn message_event_row(
    event: &matrix_sdk::deserialized_responses::TimelineEvent,
    ctx: &MapContext,
) -> Option<Msg> {
    use matrix_sdk::ruma::events::{
        AnySyncMessageLikeEvent, AnySyncTimelineEvent, SyncMessageLikeEvent,
    };
    let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
        SyncMessageLikeEvent::Original(message),
    )) = event.kind.raw().deserialize().ok()?
    else {
        return None;
    };
    let content = serde_json::to_value(&message.content).ok()?;
    let sender_id = message.sender.to_string();
    let input = EventInput {
        event_id: message.event_id.to_string(),
        sender_name: ctx.names.get(&sender_id).cloned(),
        sender_id: sender_id.clone(),
        avatar: None,
        own: sender_id == ctx.me,
        timestamp_ms: u64::from(message.origin_server_ts.0) as i64,
        kind: Kind::Message {
            content,
            edited: false,
        },
        send_state: SendState::None,
        read_by_others: false,
        reactions: Vec::new(),
        reply: None,
    };
    live_map::map_event(&input, ctx, &HashMap::new()).row
}

/// Fill an empty room cache from the end of its history in one read-only
/// `/messages` round-trip.
async fn seed_history(client: &matrix_sdk::Client, room: &matrix_sdk::Room, label: &str) {
    match booplet_core::eventcache::seed_from_history(client, room).await {
        Ok(true) => trace(format_args!("{label}: seeded the newest history page")),
        Ok(false) => {}
        Err(e) => trace(format_args!("{label}: could not seed history: {e}")),
    }
}

/// What the event cache can hand a live timeline before this open.
struct CacheTail {
    /// Newest cached `origin_server_ts` in ms.
    newest: i64,
    /// How many events the cache holds (a count is not private content).
    count: usize,
    /// The cache's first event is newer than its last one: its linked chunk is
    /// stored newest-first. The seed path used to feed a `dir=b` page through
    /// unreversed (fixed in `core::eventcache`), and caches written by that
    /// build stay inverted on disk until they are rebuilt. A live timeline can
    /// only paginate backwards, so the repair has to start here.
    inverted: bool,
}

/// The cache's newest timestamp, count and whether its order is inverted, or
/// `None` when empty.
async fn cache_tail(client: &matrix_sdk::Client, room_id: &RoomId) -> Option<CacheTail> {
    let (cache, _handle) = client.event_cache().room(room_id).await.ok()?;
    let events = cache.events().await.ok()?;
    let times: Vec<i64> = events
        .iter()
        .filter_map(|event| event.timestamp_raw())
        .map(|ts| u64::from(ts.0) as i64)
        .collect();
    let newest = times.iter().copied().max()?;
    Some(CacheTail {
        newest,
        count: events.len(),
        inverted: cache_is_inverted(&times),
    })
}

/// A linked chunk stored newest-first.
///
/// The old reversed seed put *nearly every* adjacent pair in descending order.
/// A single late or backfilled event at the tail (a bridge replay) makes one
/// descending pair in an otherwise ascending cache, and one pair in the middle
/// is the same shape; neither is the seed defect. Requiring a strict majority
/// of adjacent pairs to descend keeps the repair for a genuinely reversed
/// cache while a normal sync tail no longer clears every room.
fn cache_is_inverted(times: &[i64]) -> bool {
    let mut pairs = 0usize;
    let mut descending = 0usize;
    for pair in times.windows(2) {
        if pair[0] == pair[1] {
            continue;
        }
        pairs += 1;
        if pair[0] > pair[1] {
            descending += 1;
        }
    }
    descending > 0 && descending * 2 > pairs
}

/// The server's newest timestamp when the cache genuinely lost a batch.
///
/// The probe and the cache can hold the *same* newest event with a sub-second
/// difference: a live sync may land while the `/messages` page is in flight, and
/// the two paths round differently. Only a real gap means the store dropped a
/// batch (the incident this repairs was ~9,900 s). Repairing clears every room's
/// event cache and costs a reseed plus a full refill, so jitter must never
/// trigger it.
fn stale_tail(cached_newest: i64, server_newest: Option<i64>) -> Option<i64> {
    const TAIL_SLACK_MS: i64 = 2_000;
    server_newest.filter(|server| *server > cached_newest + TAIL_SLACK_MS)
}

/// Newest event timestamp according to the server. One read-only `/messages`
/// page; no token is consumed and nothing is written.
async fn remote_tail(room: &matrix_sdk::Room) -> Option<i64> {
    let mut options = MessagesOptions::new(Direction::Backward);
    options.limit = UInt::from(TAIL_PROBE_EVENTS);
    match room.messages(options).await {
        Ok(messages) => messages
            .chunk
            .iter()
            .filter_map(|event| event.timestamp_raw())
            .map(|ts| u64::from(ts.0) as i64)
            .max(),
        Err(e) => {
            trace(format_args!("tail probe failed: {e}"));
            None
        }
    }
}

async fn drain_until_cleared<S>(
    stream: &mut S,
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    ctx: &MapContext,
) where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<TimelineItem>>>> + Unpin,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(750);
    while window.source_len() > 0 {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(diffs)) => {
                for diff in diffs {
                    apply_source(window, items, diff, ctx, &mut Vec::new());
                }
            }
            _ => break,
        }
    }
}

async fn drain_quiet<S>(
    stream: &mut S,
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    ctx: &MapContext,
) -> usize
where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<TimelineItem>>>> + Unpin,
{
    let started = tokio::time::Instant::now();
    let mut batches = 0usize;
    while started.elapsed() < std::time::Duration::from_secs(3) {
        match tokio::time::timeout(std::time::Duration::from_millis(300), stream.next()).await {
            Ok(Some(diffs)) => {
                batches += 1;
                for diff in diffs {
                    apply_source(window, items, diff, ctx, &mut Vec::new());
                }
            }
            _ => break,
        }
    }
    batches
}

/// Apply one source diff to the mirror and the window, appending the visible
/// changes to `out`.
fn apply_source(
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    diff: VectorDiff<Arc<TimelineItem>>,
    ctx: &MapContext,
    out: &mut Vec<TimelineChange>,
) {
    // Keep the raw vector mirror in step; it is only used for visibility and
    // pagination bookkeeping, so an out-of-range diff is ignored rather than
    // panicking on a source we do not own.
    match &diff {
        VectorDiff::Append { values } => items.extend(values.iter().cloned()),
        VectorDiff::Clear => items.clear(),
        VectorDiff::PushFront { value } => items.insert(0, value.clone()),
        VectorDiff::PushBack { value } => items.push_back(value.clone()),
        VectorDiff::PopFront => {
            let _ = items.pop_front();
        }
        VectorDiff::PopBack => {
            let _ = items.pop_back();
        }
        VectorDiff::Insert { index, value } => {
            if *index <= items.len() {
                items.insert(*index, value.clone());
            }
        }
        VectorDiff::Set { index, value } => {
            if *index < items.len() {
                items.set(*index, value.clone());
            }
        }
        VectorDiff::Remove { index } => {
            if *index < items.len() {
                items.remove(*index);
            }
        }
        VectorDiff::Truncate { length } => items.truncate((*length).min(items.len())),
        VectorDiff::Reset { values } => *items = values.clone(),
    }
    let source = decode_diff(diff, ctx);
    out.extend(window.apply(source));
}

/// Convert matrix-sdk-ui's diff into the plain source diff the shared window
/// understands.
fn decode_diff(diff: VectorDiff<Arc<TimelineItem>>, ctx: &MapContext) -> SourceDiff<EventInput> {
    let decode = |item: &Arc<TimelineItem>| decode_item(item, ctx);
    match diff {
        VectorDiff::Append { values } => SourceDiff::Append {
            values: values.iter().map(decode).collect(),
        },
        VectorDiff::Clear => SourceDiff::Clear,
        VectorDiff::PushFront { value } => SourceDiff::PushFront {
            value: decode(&value),
        },
        VectorDiff::PushBack { value } => SourceDiff::PushBack {
            value: decode(&value),
        },
        VectorDiff::PopFront => SourceDiff::PopFront,
        VectorDiff::PopBack => SourceDiff::PopBack,
        VectorDiff::Insert { index, value } => SourceDiff::Insert {
            index,
            value: decode(&value),
        },
        VectorDiff::Set { index, value } => SourceDiff::Set {
            index,
            value: decode(&value),
        },
        VectorDiff::Remove { index } => SourceDiff::Remove { index },
        VectorDiff::Truncate { length } => SourceDiff::Truncate { length },
        VectorDiff::Reset { values } => SourceDiff::Reset {
            values: values.iter().map(decode).collect(),
        },
    }
}

// ---------------------------------------------------------------------------
// SDK item → plain event
// ---------------------------------------------------------------------------

fn decode_item(item: &TimelineItem, ctx: &MapContext) -> EventInput {
    if let Some(virtual_item) = item.as_virtual() {
        let kind = match virtual_item {
            VirtualTimelineItem::ReadMarker => Kind::ReadMarker,
            VirtualTimelineItem::TimelineStart => Kind::Start,
            _ => Kind::Hidden,
        };
        return blank(item_key(item), kind);
    }
    let Some(event) = item.as_event() else {
        return blank(item_key(item), Kind::Hidden);
    };
    let event_id = event
        .event_id()
        .map(ToString::to_string)
        .or_else(|| event.transaction_id().map(ToString::to_string))
        .unwrap_or_else(|| item.unique_id().0.clone());
    let timestamp_ms = i64::try_from(u64::from(event.timestamp().0)).unwrap_or(0);
    let sender_id = event.sender().to_string();
    let (sender_name, avatar) = match event.sender_profile() {
        TimelineDetails::Ready(profile) => (
            profile
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty()),
            profile
                .avatar_url
                .as_ref()
                .map(|url| Avatar::plain(url.to_string())),
        ),
        _ => (None, None),
    };
    let own = event.is_own() || sender_id == ctx.me;
    let read_by_others = event
        .read_receipts()
        .keys()
        .any(|user| user.as_str() != ctx.me.as_str());
    let content = event.content();

    let mut reactions = Vec::new();
    let mut reply = None;
    let mut kind = Kind::Hidden;
    match &content {
        TimelineItemContent::MsgLike(msglike) => {
            reactions = reaction_inputs(&msglike.reactions);
            reply = msglike
                .in_reply_to
                .as_ref()
                .map(|reply| reply_input(reply, ctx));
            let raw = effective_raw(event);
            let raw_content = live_map::effective_content(&raw);
            if raw.get("type").and_then(Value::as_str) == Some("com.beeper.message_send_status") {
                kind = match live_map::send_status(&raw_content) {
                    Some((target, tick)) => Kind::SendStatus { target, tick },
                    None => Kind::Hidden,
                };
            } else {
                kind = match &msglike.kind {
                    MsgLikeKind::Message(message) => Kind::Message {
                        content: raw_content,
                        edited: message.is_edited(),
                    },
                    MsgLikeKind::Sticker(_) => Kind::Sticker {
                        content: raw_content,
                    },
                    MsgLikeKind::Redacted => Kind::Redacted,
                    MsgLikeKind::UnableToDecrypt(_) => Kind::UnableToDecrypt,
                    _ => Kind::Hidden,
                };
            }
        }
        TimelineItemContent::MembershipChange(change) => {
            kind = Kind::Membership(membership_text(change));
        }
        _ => {}
    }

    EventInput {
        event_id,
        sender_id,
        sender_name,
        avatar,
        own,
        timestamp_ms,
        kind,
        send_state: send_state(event.send_state()),
        read_by_others,
        reactions,
        reply,
    }
}

/// How long a row's quote-details request waits before it is retried; the
/// second retry doubles it.
const REPLY_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(30);

/// Attempts per row per open: the first request plus two retries.
const REPLY_MAX_ATTEMPTS: u32 = 3;

struct ReplyAttempt {
    attempts: u32,
    due: std::time::Instant,
}

/// The bounded retry budget for lazy quote details, one entry per reply row.
///
/// matrix-sdk resolves a reply's sender and body with one read-only request.
/// A transient failure (offline burst, 500, rate limit) must not pin "…" for
/// the session, but the retry must neither hammer the server nor busy-loop the
/// UI: a row is asked once, again after 30 s, again after 60 s, and then never
/// (until the room is reopened).
struct ReplyRetries {
    rows: HashMap<String, ReplyAttempt>,
}

impl ReplyRetries {
    fn new() -> ReplyRetries {
        ReplyRetries {
            rows: HashMap::new(),
        }
    }

    /// The ids to ask for now, deduped and sorted. Entries whose quote resolved
    /// (or whose row left the page) are dropped, so a settled row is not asked
    /// again and the table cannot grow.
    fn due<'a>(
        &mut self,
        now: std::time::Instant,
        rows: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut unresolved: Vec<&str> = rows.into_iter().collect();
        unresolved.sort_unstable();
        unresolved.dedup();
        self.rows
            .retain(|id, _| unresolved.binary_search(&id.as_str()).is_ok());
        let mut out = Vec::new();
        for id in unresolved {
            match self.rows.get_mut(id) {
                None => {
                    self.rows.insert(
                        id.to_owned(),
                        ReplyAttempt {
                            attempts: 1,
                            due: now + reply_retry_delay(1),
                        },
                    );
                    out.push(id.to_owned());
                }
                Some(attempt) if attempt.attempts < REPLY_MAX_ATTEMPTS && now >= attempt.due => {
                    attempt.attempts += 1;
                    attempt.due = now + reply_retry_delay(attempt.attempts);
                    out.push(id.to_owned());
                }
                Some(_) => {}
            }
        }
        out
    }
}

fn reply_retry_delay(attempts: u32) -> std::time::Duration {
    REPLY_RETRY_BASE * 2u32.saturating_pow(attempts.saturating_sub(1))
}

/// Ask the timeline to fill in quote details for replies that only carry a
/// target id.
///
/// matrix-sdk-ui fills `in_reply_to` lazily: the item names the replied-to
/// event id and a client request (`Timeline::fetch_details_for_event`, one
/// read-only GET) is what turns it into a sender and an excerpt. Without that
/// request every quote drew the "…" placeholder forever. The request is
/// spawned so it never blocks the diff loop, and retried on the fill tick with
/// [`ReplyRetries`]' bounded backoff when it fails (or succeeds without the SDK
/// producing a `Ready` detail).
fn ask_for_reply_details<'a>(
    timeline: &Arc<Timeline>,
    rows: impl IntoIterator<Item = &'a Msg>,
    retries: &mut ReplyRetries,
) {
    let candidates = reply_ids_needing_details(rows);
    for id in retries.due(
        std::time::Instant::now(),
        candidates.iter().map(String::as_str),
    ) {
        let Ok(event_id) = EventId::parse(&id) else {
            continue;
        };
        let timeline = timeline.clone();
        tokio::spawn(async move {
            if let Err(e) = timeline.fetch_details_for_event(&event_id).await {
                trace(format_args!(
                    "reply details for {} failed (retried on the next window): {e}",
                    id_label(event_id.as_str())
                ));
            }
        });
    }
}

/// The row ids whose quote is still an id. The id is the *reply* event's own
/// id: `fetch_details_for_event` looks that row up and then reads its
/// `in_reply_to`. A local echo's transaction id is not an event id, so it is
/// skipped.
fn reply_ids_needing_details<'a>(rows: impl IntoIterator<Item = &'a Msg>) -> Vec<String> {
    let mut out = Vec::new();
    for row in rows {
        let Some(reply) = &row.reply else { continue };
        // `live_map::reply_ref` leaves the sender empty and the excerpt "…"
        // until the SDK has the replied-to event's details.
        if !reply.sender.is_empty() && reply.excerpt != "…" {
            continue;
        }
        if !row.id.starts_with('$') {
            continue;
        }
        out.push(row.id.clone());
    }
    out
}

fn blank(id: String, kind: Kind) -> EventInput {
    EventInput {
        event_id: id,
        sender_id: String::new(),
        sender_name: None,
        avatar: None,
        own: false,
        timestamp_ms: 0,
        kind,
        send_state: SendState::None,
        read_by_others: false,
        reactions: Vec::new(),
        reply: None,
    }
}

fn item_key(item: &TimelineItem) -> String {
    item.unique_id().0.clone()
}

/// Per-room media counts for `BOOPLET_TIMELINE_TRACE`: enough to pick a probe
/// room (a sticker, an image, a link preview) without quoting a body or a name.
fn trace_media_summary(label: &str, rows: &[Msg]) {
    if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_none() {
        return;
    }
    let (mut images, mut stickers, mut videos, mut files, mut previews, mut preview_images) =
        (0, 0, 0, 0, 0, 0);
    let mut sticker_thumbs = 0;
    let mut avatars = 0;
    for row in rows {
        if row.sender_avatar.is_some() {
            avatars += 1;
        }
        if let Some(spec) = &row.media_spec {
            match spec.kind {
                Media::Sticker => {
                    stickers += 1;
                    if spec.thumbnail.is_some() {
                        sticker_thumbs += 1;
                    }
                }
                Media::Image => images += 1,
                Media::Video => videos += 1,
                Media::Voice | Media::File | Media::None => files += 1,
            }
        }
        if let Some(preview) = &row.link_preview {
            previews += 1;
            if preview.image.is_some() {
                preview_images += 1;
            }
        }
    }
    trace(format_args!(
        "{label}: media rows: {images} images, {stickers} stickers ({sticker_thumbs} with a \
         stored thumbnail), {videos} videos, {files} voice/files, {previews} link previews \
         ({preview_images} with an image), {avatars} avatars"
    ));
}

fn effective_raw(event: &matrix_sdk_ui::timeline::EventTimelineItem) -> Value {
    event
        .latest_json()
        .or_else(|| event.original_json())
        .and_then(|raw| serde_json::to_value(raw).ok())
        .unwrap_or(Value::Null)
}

fn send_state(state: Option<&EventSendState>) -> SendState {
    match state {
        Some(EventSendState::NotSentYet { .. }) => SendState::NotSentYet,
        Some(EventSendState::SendingFailed { .. }) => SendState::Failed,
        Some(EventSendState::Sent { .. }) | None => SendState::Sent,
    }
}

fn reaction_inputs(
    reactions: &matrix_sdk_ui::timeline::ReactionsByKeyBySender,
) -> Vec<ReactionInput> {
    reactions
        .iter()
        .map(|(emoji, senders)| ReactionInput {
            emoji: emoji.clone(),
            senders: senders.keys().map(ToString::to_string).collect(),
        })
        .collect()
}

fn reply_input(reply: &InReplyToDetails, ctx: &MapContext) -> ReplyInput {
    match &reply.event {
        TimelineDetails::Ready(embedded) => ReplyInput {
            sender: Some(reply_sender_name(
                &embedded.sender_profile,
                &embedded.sender,
                ctx,
            )),
            excerpt: Some(excerpt_of(&embedded.content)),
            event_id: Some(reply.event_id.to_string()),
        },
        _ => ReplyInput {
            sender: None,
            excerpt: None,
            event_id: Some(reply.event_id.to_string()),
        },
    }
}

/// A quote's sender: the loaded profile's display name, the room's member
/// store, or the id's localpart — never the raw `@user:server` id.
fn reply_sender_name(
    profile: &TimelineDetails<Profile>,
    sender: &matrix_sdk::ruma::OwnedUserId,
    ctx: &MapContext,
) -> String {
    if let TimelineDetails::Ready(profile) = profile
        && let Some(name) = profile.display_name.as_deref()
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    if let Some(name) = ctx.names.get(sender.as_str()) {
        return name.clone();
    }
    sender.localpart().to_owned()
}

fn excerpt_of(content: &TimelineItemContent) -> String {
    let Some(msglike) = content.as_msglike() else {
        return "…".to_owned();
    };
    match &msglike.kind {
        MsgLikeKind::Message(message) => message.body().replace('\n', " "),
        MsgLikeKind::Redacted => "Message deleted".to_owned(),
        MsgLikeKind::UnableToDecrypt(_) => "Waiting for message keys".to_owned(),
        _ => "…".to_owned(),
    }
}

fn membership_text(change: &RoomMembershipChange) -> String {
    let who = change
        .display_name()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| change.user_id().localpart().to_owned());
    let membership = match change.change() {
        Some(MembershipChange::Joined) | Some(MembershipChange::InvitationAccepted) => {
            Membership::Joined
        }
        Some(MembershipChange::Left) => Membership::Left,
        Some(MembershipChange::Invited) => Membership::Invited,
        Some(MembershipChange::Kicked) | Some(MembershipChange::KickedAndBanned) => {
            Membership::Kicked
        }
        Some(MembershipChange::Banned) => Membership::Banned,
        Some(MembershipChange::Knocked) => Membership::Knocked,
        Some(MembershipChange::InvitationRejected)
        | Some(MembershipChange::InvitationRevoked)
        | Some(MembershipChange::KnockRetracted)
        | Some(MembershipChange::KnockDenied) => Membership::Withdrawn,
        _ => Membership::Other,
    };
    live_map::membership_text(&who, membership)
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

/// `BOOPLET_TIMELINE_TRACE=1` prints per-room timeline diagnostics (counts,
/// timestamps, hashed room ids only — never bodies or names).
fn trace(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_some() {
        eprintln!("[timeline] {args}");
    }
}

fn room_label(room_id: &str) -> String {
    format!("{:08x}", (crate::seed::hash64(room_id) >> 32) as u32)
}

fn clock(ms: i64) -> String {
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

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
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn room_row(avatar_url: Option<&str>, avatar_file: Option<Value>) -> RoomRow {
        // The cache row's defaults fill every other field.
        let mut value = serde_json::json!({
            "room_id": "!r:beeper.local",
            "name": "Room",
            "chat_type": "dm",
        });
        if let Some(url) = avatar_url {
            value["avatar_url"] = Value::String(url.to_owned());
        }
        if let Some(file) = avatar_file {
            value["avatar_file"] = file;
        }
        serde_json::from_value(value).expect("room row fixture")
    }

    #[test]
    fn a_plain_chat_avatar_carries_no_key() {
        let row = room_row(Some("mxc://beeper.com/room"), None);
        let avatar = avatar_from_row(&row).expect("avatar");
        assert_eq!(avatar.mxc, "mxc://beeper.com/room");
        assert!(avatar.encrypted.is_none());
        assert_eq!(
            avatar.spec().cache_key(40),
            Avatar::plain("mxc://beeper.com/room").spec().cache_key(40),
            "the sidebar's key is the same one its fetch answers with"
        );
    }

    #[test]
    fn an_encrypted_chat_avatar_carries_its_file() {
        let file = serde_json::json!({
            "url": "mxc://beeper.com/room-enc",
            "key": { "kty": "oct", "alg": "A256CTR", "k": "b64key", "ext": true },
            "iv": "b64iv",
            "hashes": { "sha256": "b64hash" },
            "v": "v2"
        });
        let row = room_row(Some("mxc://beeper.com/room-enc"), Some(file));
        let avatar = avatar_from_row(&row).expect("avatar");
        assert_eq!(avatar.mxc, "mxc://beeper.com/room-enc");
        let carried = avatar.encrypted.as_ref().expect("file carried");
        assert_eq!(carried.json["v"], "v2");
        assert!(avatar.spec().is_encrypted());

        // A row with no avatar at all still yields nothing.
        assert!(avatar_from_row(&room_row(None, None)).is_none());
    }

    #[test]
    fn a_running_bridge_with_no_login_is_not_a_set_up_account() {
        // booplet-vh0: Beeper lists the cloud iMessage bridge as RUNNING for an
        // account that never linked iMessage. It must not count as set up.
        let bridge = |id: &str, state: &str| booplet_core::bridges::BridgeSummary {
            bridge_id: id.into(),
            network: id.into(),
            network_display: id.into(),
            state: state.into(),
            login_count: 0,
        };
        let inv = BridgeInventory {
            matrix: None,
            bridges: vec![
                bridge("imessagego", "RUNNING"),
                bridge("signal", "BRIDGE_UNREACHABLE"),
                bridge("whatsapp", "RUNNING"),
            ],
            accounts: vec![booplet_core::bridges::BridgeAccount {
                bridge_id: "whatsapp".into(),
                network: "whatsapp".into(),
                network_display: "WhatsApp".into(),
                login_id: "l1".into(),
                state: "CONNECTED".into(),
                display_name: None,
                username: None,
                avatar_url: None,
                user_action: None,
                message: None,
            }],
            source: Default::default(),
        };
        let accounts = accounts_from_inventory(&inv);
        let state = |net| accounts.iter().find(|a| a.network == net).unwrap().state;
        assert_eq!(state(Network::IMessage), AccountState::Unconfigured);
        assert!(!state(Network::IMessage).is_set_up());
        assert_eq!(state(Network::Signal), AccountState::Unconfigured);
        assert_eq!(state(Network::WhatsApp), AccountState::Connected);
        assert_eq!(
            crate::model::visible_networks(&[], &accounts, None),
            vec![Network::WhatsApp]
        );
    }

    #[test]
    fn a_same_event_tail_difference_is_not_stale() {
        // Live jitter: the cache and `/messages` returned the same event with a
        // 400 ms timestamp difference. A repair would clear every room's cache.
        assert_eq!(stale_tail(1_794_776_409_000, Some(1_794_776_409_400)), None);
        assert_eq!(stale_tail(1_794_776_409_000, Some(1_794_776_411_000)), None);
    }

    #[test]
    fn a_dropped_batch_is_stale() {
        // The stored incident: the cache was 9,907 s behind the server.
        assert_eq!(
            stale_tail(1_794_776_409_000, Some(1_794_786_316_000)),
            Some(1_794_786_316_000)
        );
        assert_eq!(stale_tail(1_000, None), None);
    }

    /// The idle-CPU contract: every queued event wakes the UI's poll, and a
    /// backend with no events wakes nothing (no timer, no polling loop).
    #[test]
    fn every_queued_event_wakes_the_ui() {
        let (tx, rx) = channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        let events = Events {
            tx,
            wake: Arc::new(Mutex::new(Some(Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }) as WakeFn))),
        };
        assert_eq!(wakes.load(Ordering::SeqCst), 0);
        assert!(events.send(BackendEvent::Notice("a".into())));
        assert!(events.send(BackendEvent::MediaFailed { key: "k".into() }));
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            2,
            "one wake per queued event, nothing on a timer"
        );
        assert_eq!(rx.try_iter().count(), 2, "both events are queued for poll");

        // The UI went away: a send reports it instead of waking nobody forever.
        drop(rx);
        assert!(!events.send(BackendEvent::Notice("b".into())));
    }

    #[test]
    fn a_reopened_same_room_is_not_torn_down() {
        // `request_chat` used to take the open slot, see the same room and return,
        // dropping the cancel sender: the live timeline then ended silently. The
        // decision is a peek now, so the slot (and its sender) stays.
        assert!(keeps_open_timeline("!room:x", None, "!room:x", None));
        assert!(!keeps_open_timeline("!room:x", None, "!room:y", None));
        assert!(!keeps_open_timeline(
            "!room:x",
            None,
            "!room:x",
            Some("$ev")
        ));
        assert!(!keeps_open_timeline(
            "!room:x",
            Some("$ev"),
            "!room:x",
            None
        ));
        assert!(keeps_open_timeline(
            "!room:x",
            Some("$ev"),
            "!room:x",
            Some("$ev")
        ));
    }

    /// A cache seeded by the old `dir=b` path has the right newest event in the
    /// wrong order; the timestamp probe alone can never see it. The test looks
    /// at the whole envelope, not just first-vs-last: one late event at the tail
    /// must not look like a reversed cache.
    #[test]
    fn an_inverted_cache_envelope_is_stale() {
        assert!(cache_is_inverted(&[
            1_700_000_030_000,
            1_700_000_020_000,
            1_700_000_010_000
        ]));
        assert!(
            cache_is_inverted(&[
                1_700_000_040_000,
                1_700_000_030_000,
                1_700_000_010_000,
                1_700_000_020_000,
            ]),
            "a mostly descending envelope is still inverted even with one outlier"
        );
        assert!(!cache_is_inverted(&[
            1_700_000_010_000,
            1_700_000_030_000,
            1_700_000_060_000
        ]));
        assert!(!cache_is_inverted(&[1_700_000_030_000]));
        assert!(
            !cache_is_inverted(&[1_700_000_030_000, 1_700_000_030_000]),
            "equal timestamps in one page are not evidence of inversion"
        );
    }

    /// QA3 P2-3: a bridge-late event lands at the cache tail with an older
    /// timestamp. An otherwise ascending cache must not be reported inverted —
    /// that repair clears every room and reseeds from the newest page, which
    /// cannot bring the late row back.
    #[test]
    fn one_old_tail_event_does_not_look_inverted() {
        // The user's shape: 17:36, 17:37 … then a replayed 17:36:30 tail event.
        let mut cache: Vec<i64> = (0..30).map(|k| 1_700_000_100_000 + k * 1_000).collect();
        cache.push(1_700_000_030_000); // older than every row above
        assert!(!cache_is_inverted(&cache));
        assert!(
            !cache_is_inverted(&[1_700_000_030_000, 1_700_000_010_000, 1_700_000_020_000]),
            "one out-of-order pair in an ascending cache is not inversion"
        );
    }

    /// A genuinely reversed chunk with a single outlier still repairs: the
    /// majority of adjacent pairs must descend, so the old seed's defect is
    /// still detected even if a sync appended one event at the tail.
    #[test]
    fn a_reversed_cache_with_a_tail_outlier_still_repairs() {
        let reversed: Vec<i64> = (0..30)
            .rev()
            .map(|k| 1_700_000_000_000 + k * 1_000)
            .collect();
        assert!(cache_is_inverted(&reversed));
        let mut with_tail = reversed;
        with_tail.push(1_700_000_050_000); // newest event at the tail
        assert!(cache_is_inverted(&with_tail));
    }

    fn reply_input_event(id: &str, target: &str, resolved: Option<(&str, &str)>) -> EventInput {
        EventInput {
            event_id: id.into(),
            sender_id: "@mel:beeper.com".into(),
            sender_name: Some("Mel".into()),
            avatar: None,
            own: false,
            timestamp_ms: 1_700_000_000_000,
            kind: Kind::Message {
                content: serde_json::json!({"msgtype": "m.text", "body": "answer"}),
                edited: false,
            },
            send_state: SendState::Sent,
            read_by_others: false,
            reactions: Vec::new(),
            reply: Some(ReplyInput {
                sender: resolved.map(|(who, _)| who.to_owned()),
                excerpt: resolved.map(|(_, body)| body.to_owned()),
                event_id: Some(target.into()),
            }),
        }
    }

    #[test]
    fn only_unresolved_replies_are_asked_for_once() {
        let ctx = MapContext::new("@me:beeper.com", Network::WhatsApp);
        let (window, _) = TimelineWindow::from_inputs(
            ctx,
            vec![
                reply_input_event("$reply", "$target", None),
                // Already resolved: the quote has a sender and a body.
                reply_input_event("$done", "$target", Some(("Mel", "the quoted line"))),
                // A pending local echo is keyed by its transaction id, which is
                // not an event id the timeline can look up.
                reply_input_event("~!txn", "$target", None),
            ],
        );
        let candidates = reply_ids_needing_details(window.msgs());
        assert_eq!(candidates, ["$reply"]);
        let mut retries = ReplyRetries::new();
        let now = Instant::now();
        assert_eq!(
            retries.due(now, candidates.iter().map(String::as_str)),
            ["$reply"]
        );
        assert!(
            retries
                .due(now, candidates.iter().map(String::as_str))
                .is_empty(),
            "one request per row while the first is in flight"
        );
    }

    /// QA3 P3-5: a transient `/event` failure used to leave the row in
    /// `attempted` forever, so the quote showed "…" for the session. The retry
    /// is bounded: a row is asked again after a 30 s backoff, then 60 s, and
    /// never after three attempts.
    #[test]
    fn a_failed_reply_detail_is_retried_with_backoff_and_a_cap() {
        let t0 = Instant::now();
        let mut retries = ReplyRetries::new();
        assert_eq!(retries.due(t0, ["$reply"]), ["$reply"], "first ask");
        assert!(
            retries.due(t0, ["$reply"]).is_empty(),
            "the request is in flight, not re-asked on every row render"
        );
        assert!(
            retries
                .due(t0 + Duration::from_secs(29), ["$reply"])
                .is_empty()
        );
        assert_eq!(
            retries.due(t0 + Duration::from_secs(30), ["$reply"]),
            ["$reply"],
            "the first retry waits 30 s"
        );
        assert!(
            retries
                .due(t0 + Duration::from_secs(31), ["$reply"])
                .is_empty(),
            "the next window is wider"
        );
        assert_eq!(
            retries.due(t0 + Duration::from_secs(90), ["$reply"]),
            ["$reply"],
            "the second retry waits 60 s"
        );
        assert!(
            retries
                .due(t0 + Duration::from_secs(3_600), ["$reply"])
                .is_empty(),
            "three attempts is the cap"
        );
    }

    /// A quote that resolved (or a row that left the window) is forgotten, so
    /// the retry table cannot grow or re-ask a settled row.
    #[test]
    fn a_resolved_reply_is_forgotten() {
        let t0 = Instant::now();
        let mut retries = ReplyRetries::new();
        assert_eq!(retries.due(t0, ["$reply"]), ["$reply"]);
        // The next render has no unresolved row: the quote resolved.
        assert!(
            retries
                .due(t0 + Duration::from_secs(31), std::iter::empty())
                .is_empty()
        );
        assert!(retries.rows.is_empty(), "the attempt is dropped");
        // If the same row were ever unresolved again, it starts a new budget.
        assert_eq!(
            retries.due(t0 + Duration::from_secs(31), ["$reply"]),
            ["$reply"]
        );
    }

    #[test]
    fn due_rows_are_deduped_and_ordered() {
        let t0 = Instant::now();
        let mut retries = ReplyRetries::new();
        assert_eq!(retries.due(t0, ["$b", "$a", "$b"]), ["$a", "$b"]);
    }

    /// The live defect: a reply whose quoted event is older than the loaded
    /// page carried only the target's event id, so the UI drew "…" forever.
    /// The adapter now asks `fetch_details_for_event` (one read-only GET) and
    /// the timeline's follow-up diff fills the sender and the body in.
    #[tokio::test]
    async fn a_reply_quote_resolves_its_sender_and_body() {
        use matrix_sdk::config::SyncSettings;
        use matrix_sdk::ruma::{event_id, room_id as rid, user_id};
        use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
        use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        server.mock_room_state_encryption().plain().mount().await;

        let room_id = rid!("!reply-quote:example.org");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@mel:example.org"));
        // The room is known, but its event cache is empty (the first open).
        server
            .mock_sync()
            .ok(|response| {
                response.add_joined_room(JoinedRoomBuilder::new(room_id));
            })
            .mount()
            .await;
        client
            .sync_once(SyncSettings::default())
            .await
            .expect("sync");
        client.event_cache().subscribe().expect("subscribe");
        let room = client.get_room(room_id).expect("room");

        // The newest page holds the reply only: the quoted message is older
        // than the page, exactly the live case where model B's quote was "…".
        server
            .mock_room_messages()
            .ok(RoomMessagesResponseTemplate::default().events(vec![
                factory
                    .text_msg("answer")
                    .event_id(event_id!("$reply"))
                    .reply_to(event_id!("$target"))
                    .server_ts(1_700_000_020_000),
            ]))
            .mount()
            .await;
        // The quoted event is fetched by id when the reply asks for details.
        server
            .mock_room_event()
            .match_event_id()
            .ok(factory
                .text_msg("the quoted line")
                .event_id(event_id!("$target"))
                .server_ts(1_700_000_010_000)
                .into_event())
            .mount()
            .await;

        assert!(
            booplet_core::eventcache::seed_from_history(&client, &room)
                .await
                .expect("seed"),
            "the empty cache is seeded"
        );

        let timeline = open_timeline(&room, None).await.expect("timeline");
        let (mut items, mut stream) = timeline.subscribe().await;
        let mut ctx = MapContext::new("@me:example.org", Network::WhatsApp);
        ctx.names.insert("@mel:example.org".into(), "Mel".into());
        let inputs: Vec<_> = items.iter().map(|item| decode_item(item, &ctx)).collect();
        let (mut window, rows) = TimelineWindow::from_inputs(ctx.clone(), inputs);
        let reply = rows.iter().find(|row| row.id == "$reply").expect("row");
        assert_eq!(
            reply.reply.as_ref().map(|reply| reply.excerpt.as_str()),
            Some("…"),
            "a lazy reply starts with the placeholder"
        );

        assert_eq!(
            reply_ids_needing_details(window.msgs()),
            ["$reply"],
            "only the unresolved live reply is a candidate"
        );
        let mut retries = ReplyRetries::new();
        ask_for_reply_details(&timeline, window.msgs(), &mut retries);

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            let Ok(Some(diffs)) = tokio::time::timeout_at(deadline, stream.next()).await else {
                break;
            };
            for diff in diffs {
                apply_source(&mut window, &mut items, diff, &ctx, &mut Vec::new());
            }
            let resolved = window
                .msgs()
                .find(|row| row.id == "$reply")
                .and_then(|row| row.reply.as_ref())
                .map(|reply| (reply.sender.clone(), reply.excerpt.clone()));
            if resolved
                .as_ref()
                .is_some_and(|(who, body)| who == "Mel" && body == "the quoted line")
            {
                return;
            }
        }
        panic!("the reply quote never resolved its sender and body");
    }

    /// booplet-wm1: an empty event cache plus a slow `/messages` page must not
    /// hold the first paint. The adapter publishes the (empty) page it has at
    /// once, then seeds and back-paginates in the background.
    #[tokio::test]
    async fn a_slow_history_page_does_not_delay_the_first_paint() {
        use matrix_sdk::config::SyncSettings;
        use matrix_sdk::ruma::{event_id, room_id as rid, user_id};
        use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
        use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        server.mock_room_state_encryption().plain().mount().await;

        let room_id = rid!("!slow-history:example.org");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@mel:example.org"));
        server
            .mock_sync()
            .ok(|response| {
                response.add_joined_room(JoinedRoomBuilder::new(room_id));
            })
            .mount()
            .await;
        client
            .sync_once(SyncSettings::default())
            .await
            .expect("sync");
        client.event_cache().subscribe().expect("subscribe");

        // One history page, deliberately slower than a comfortable first paint.
        server
            .mock_room_messages()
            .ok(RoomMessagesResponseTemplate::default()
                .events(vec![
                    factory
                        .text_msg("cached later")
                        .event_id(event_id!("$slow"))
                        .server_ts(1_700_000_020_000),
                ])
                .end_token("older-than-slow")
                .with_delay(std::time::Duration::from_millis(1_200)))
            .mount()
            .await;

        let (tx, rx) = channel();
        let events = Events {
            tx,
            wake: Arc::new(Mutex::new(None)),
        };
        let (open, members) = (
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new((String::new(), Vec::new()))),
        );
        let generation = Arc::new(AtomicU64::new(1));
        let ticket = BuildTicket {
            generation: generation.clone(),
            build: 1,
        };
        let started = Instant::now();
        let task = tokio::spawn(run_timeline(
            client.clone(),
            room_id.to_string(),
            MapContext::new("@me:example.org", Network::WhatsApp),
            events,
            RoomSlots { open, members },
            ticket,
            None,
        ));

        // The first reset must land while `/messages` is still in flight. Poll
        // the std channel (the backend's UI seam) rather than awaiting it.
        let first = 'reset: loop {
            while let Ok(event) = rx.try_recv() {
                if let BackendEvent::TimelineReset { rows, .. } = event {
                    break 'reset rows;
                }
            }
            assert!(
                started.elapsed() < std::time::Duration::from_millis(600),
                "no first page within 600 ms; the slow history fetch blocked it"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        assert!(
            first.is_empty(),
            "the placeholder page carries what the cache had (nothing)"
        );

        // ... and the delayed page still arrives, as a background prepend.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(6);
        let mut arrived = false;
        while !arrived && tokio::time::Instant::now() < deadline {
            while let Ok(event) = rx.try_recv() {
                match event {
                    BackendEvent::TimelineChanges { changes, .. } => {
                        arrived = changes.iter().any(|change| match change {
                            TimelineChange::Insert { rows, .. } | TimelineChange::Replace(rows) => {
                                rows.iter().any(|row| row.id == "$slow")
                            }
                            _ => false,
                        });
                    }
                    BackendEvent::TimelineReset { rows, .. } => {
                        arrived = rows.iter().any(|row| row.id == "$slow");
                    }
                    _ => {}
                }
            }
            if !arrived {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
        task.abort();
        assert!(arrived, "the slow history page never reached the UI");
    }
}
