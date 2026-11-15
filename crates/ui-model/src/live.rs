//! The read-only live backend.
//!
//! It opens the stored session, paints the inbox from
//! `beeper_lite_core::roomlist` (warm cache, store reconcile, then classic
//! `/sync` diffs) and opens one room's matrix-sdk-ui timeline at a time for
//! reading. It never sends: there is no outgoing call in this file, and
//! `can_send` is false.
//!
//! The rich mapping (per-message profiles, Beeper delivery reports, edits,
//! redactions, stickers, link previews, media specs, reactions) lives in
//! [`crate::live_map`], shared with fixture tests and the GTK app. This file is
//! the SDK adapter:
//!
//! 1. `eventcache::seed_from_history` seeds an empty room in one round-trip
//!    instead of matrix-sdk's 3 s `prev_batch` wait;
//! 2. a read-only `/messages` tail probe compares the event cache with the
//!    server and rebuilds the cache when a sync dropped this room's newest
//!    events (the "stale tail" repair);
//! 3. matrix-sdk-ui diffs are applied to a [`TimelineWindow`] and sent to the
//!    UI as incremental [`TimelineChange`]s, not as a full page per batch.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use beeper_lite_core::bridges::{BridgeInventory, BridgeStateSource};
use beeper_lite_core::matrix::build_client;
use beeper_lite_core::roomlist::{ClassicRoomList, RoomDiff, RoomListEvent, RoomRow};
use beeper_lite_core::{Config, session};
use futures_util::StreamExt;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::Direction;
use matrix_sdk::ruma::{OwnedRoomId, RoomId, UInt};
use matrix_sdk_ui::eyeball_im::VectorDiff;
use matrix_sdk_ui::timeline::{
    DateDividerMode, EventSendState, InReplyToDetails, MembershipChange, MsgLikeKind, Profile,
    RoomMembershipChange, Timeline, TimelineBuilder, TimelineDetails, TimelineFocus, TimelineItem,
    TimelineItemContent, TimelineReadReceiptTracking, VirtualTimelineItem, default_event_filter,
};
use serde_json::Value;
use tokio::runtime::Builder;
use tokio::sync::oneshot;

use crate::backend::{Backend, BackendEvent, ChatDiff};
use crate::live_diff::{SourceDiff, TimelineChange, TimelineWindow};
use crate::live_map::{
    self, EventInput, Kind, MapContext, Membership, ReactionInput, ReplyInput, SendState,
};
use crate::model::{Account, AccountState, Chat, Msg, Network, Tick, inbox_order};

/// How many visible rows an opened chat should have before the initial
/// pagination loop stops. A tall window shows roughly 20–30 bubbles.
const INITIAL_VISIBLE_TARGET: usize = 40;
/// Events requested from `/messages` for the read-only tail check.
const TAIL_PROBE_EVENTS: u32 = 20;

/// One live account, one session, one timeline. Dropping this stops the sync
/// loop and the open timeline.
pub struct LiveBackend {
    tx: Sender<BackendEvent>,
    rx: Mutex<Option<Receiver<BackendEvent>>>,
    chats: Arc<Mutex<Vec<Chat>>>,
    accounts: Arc<Mutex<Vec<Account>>>,
    account_name: Arc<Mutex<String>>,
    client: Arc<Mutex<Option<matrix_sdk::Client>>>,
    me: Arc<Mutex<String>>,
    /// The one open timeline and its cancellation channel.
    open: Arc<Mutex<Option<OpenTimeline>>>,
    /// Bumped for every `request_chat`. A build that finishes after a newer
    /// request must not publish: otherwise a slow older room would replace (and
    /// cancel) the timeline the user is actually looking at.
    generation: Arc<AtomicU64>,
    rt: tokio::runtime::Runtime,
}

struct OpenTimeline {
    room_id: String,
    timeline: Arc<Timeline>,
    cancel: oneshot::Sender<()>,
}

impl LiveBackend {
    /// Start the read-only session in the background. Returns immediately; the
    /// inbox arrives as [`BackendEvent::ChatsReset`].
    pub fn start() -> Result<Self> {
        let config = Config::from_env()?;
        let (tx, rx) = channel();
        let chats = Arc::new(Mutex::new(Vec::new()));
        let accounts = Arc::new(Mutex::new(Vec::new()));
        let account_name = Arc::new(Mutex::new("Beeper".to_string()));
        let client = Arc::new(Mutex::new(None));
        let me = Arc::new(Mutex::new(String::new()));
        let open = Arc::new(Mutex::new(None));
        let generation = Arc::new(AtomicU64::new(0));
        let rt = Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .thread_name("beeper-live")
            .build()
            .context("building the live runtime")?;

        let backend = LiveBackend {
            tx: tx.clone(),
            rx: Mutex::new(Some(rx)),
            chats: chats.clone(),
            accounts: accounts.clone(),
            account_name: account_name.clone(),
            client: client.clone(),
            me: me.clone(),
            open,
            generation,
            rt,
        };

        backend.rt.spawn(async move {
            if let Err(e) = run_session(
                config,
                tx.clone(),
                chats,
                accounts,
                account_name,
                client,
                me,
            )
            .await
            {
                let _ = tx.send(BackendEvent::NeedsLogin(Some(format!("{e:#}"))));
            }
        });
        Ok(backend)
    }
}

async fn run_session(
    config: Config,
    tx: Sender<BackendEvent>,
    chats: Arc<Mutex<Vec<Chat>>>,
    accounts: Arc<Mutex<Vec<Account>>>,
    account_name: Arc<Mutex<String>>,
    client_slot: Arc<Mutex<Option<matrix_sdk::Client>>>,
    me: Arc<Mutex<String>>,
) -> Result<()> {
    let started = std::time::Instant::now();
    let Some(record) = session::load(&config)
        .await
        .context("reading the stored session")?
    else {
        let _ = tx.send(BackendEvent::NeedsLogin(None));
        return Ok(());
    };
    let client = build_client(&config, &record)
        .await
        .context("opening the Matrix client")?;
    let _ = client.event_cache().subscribe();
    trace(format_args!(
        "inbox: session opened in {:?}",
        started.elapsed()
    ));
    if let Some(user) = client.user_id() {
        if let Ok(mut m) = me.lock() {
            *m = user.to_string();
        }
    }
    if let Ok(mut slot) = client_slot.lock() {
        *slot = Some(client.clone());
    }
    let name = account_label(&record.user_id);
    if let Ok(mut n) = account_name.lock() {
        *n = name.clone();
    }

    let inventory = beeper_lite_core::report::load_cached_bridge_state(&client)
        .await
        .map(|parsed| BridgeInventory::from_content(&parsed, BridgeStateSource::AccountData))
        .unwrap_or_default();
    let account_list = accounts_from_inventory(&inventory);
    if let Ok(mut a) = accounts.lock() {
        *a = account_list.clone();
    }
    let direct: HashSet<OwnedRoomId> = beeper_lite_core::report::load_direct_rooms(&client).await;
    let known = inventory.bridge_ids();

    let _ = tx.send(BackendEvent::SessionReady { account_name: name });
    let _ = tx.send(BackendEvent::Accounts(account_list));

    let mut list = ClassicRoomList::new(client, &config, known, direct);
    // Warm start: the row cache paints without a store or network read.
    let cached = list.load_cached();
    if !cached.is_empty() {
        trace(format_args!(
            "inbox: {} warm rows in {:?}",
            diff_rows(&cached),
            started.elapsed()
        ));
        publish(tx.clone(), chats.clone(), cached);
    }
    let reconciled = list.reconcile_store().await;
    if !reconciled.is_empty() {
        trace(format_args!(
            "inbox: {} store rows in {:?}",
            diff_rows(&reconciled),
            started.elapsed()
        ));
        publish(tx.clone(), chats.clone(), reconciled);
    }
    list.run(move |event| match event {
        RoomListEvent::Diffs(diffs) => {
            publish(tx.clone(), chats.clone(), diffs);
        }
        RoomListEvent::Accounts(inventory) => {
            let _ = tx.send(BackendEvent::Accounts(accounts_from_inventory(&inventory)));
        }
        RoomListEvent::Warning(text) => {
            let _ = tx.send(BackendEvent::Notice(text));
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
fn publish(tx: Sender<BackendEvent>, chats: Arc<Mutex<Vec<Chat>>>, diffs: Vec<RoomDiff>) {
    let mut out = Vec::with_capacity(diffs.len());
    let mut snapshot = chats.lock().unwrap_or_else(|e| e.into_inner());
    for diff in diffs {
        match diff {
            RoomDiff::Reset(rows) => {
                let mut rows: Vec<Chat> = rows.iter().map(chat_from_row).collect();
                rows.sort_by(inbox_order);
                *snapshot = rows.clone();
                out = vec![ChatDiff::Reset(rows)];
            }
            RoomDiff::Added(row) => {
                let chat = chat_from_row(&row);
                snapshot.push(chat.clone());
                snapshot.sort_by(inbox_order);
                out.push(ChatDiff::Added(chat));
            }
            RoomDiff::Updated(row) => {
                let chat = chat_from_row(&row);
                if let Some(slot) = snapshot.iter_mut().find(|c| c.id == chat.id) {
                    *slot = chat.clone();
                }
                out.push(ChatDiff::Set(chat));
            }
            RoomDiff::Removed { room_id } => {
                snapshot.retain(|c| c.id != room_id);
                out.push(ChatDiff::Remove(room_id));
            }
        }
    }
    drop(snapshot);
    if !out.is_empty() {
        let _ = tx.send(BackendEvent::ChatDiffs(out));
    }
}

fn chat_from_row(row: &RoomRow) -> Chat {
    let network = Network::from_row(row.network.as_deref());
    let mut chat = Chat::empty(row.room_id.clone(), &row.name, network);
    chat.is_dm = row.chat_type == beeper_lite_core::classify::ChatType::Dm;
    chat.members = row.members.max(2);
    chat.member_names = row.member_names.clone();
    chat.avatar_seed = crate::mock::hash64(&row.name);
    chat.ts = row.ts_ms.max(0) / 1000;
    chat.unread = row.unread_messages.max(u32::from(row.marked_unread));
    chat.mention = row.highlights > 0;
    chat.muted = row.muted;
    chat.pinned = row.pinned;
    chat.archived = row.archived;
    chat.preview = row.preview_line();
    chat.can_send_text = row.can_send_text;
    chat.can_reply = row.can_reply;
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
            out.push(Account {
                network,
                display_name: bridge.network_display.clone(),
                state: AccountState::from_bridge(&bridge.state),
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

impl Backend for LiveBackend {
    fn label(&self) -> &str {
        "live"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn can_send(&self) -> bool {
        // The live account is read-only in this port stage. `ui-rune` re-checks
        // its own `live-send` feature in `AppState::can_compose`; this adapter
        // has no outgoing path at all (see scripts/check-readonly.sh).
        false
    }

    fn account_name(&self) -> String {
        self.account_name
            .lock()
            .map(|n| n.clone())
            .unwrap_or_else(|_| "Beeper".to_string())
    }

    fn chats(&self) -> Vec<Chat> {
        self.chats.lock().map(|c| c.clone()).unwrap_or_default()
    }

    fn accounts(&self) -> Vec<Account> {
        self.accounts.lock().map(|a| a.clone()).unwrap_or_default()
    }

    fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
        // The live timeline arrives asynchronously; the UI applies the event.
        Vec::new()
    }

    fn request_chat(&self, chat_id: &str) {
        let Some(client) = self.client.lock().ok().and_then(|c| c.clone()) else {
            return;
        };
        let tx = self.tx.clone();
        let open_slot = self.open.clone();
        let generation = self.generation.clone();
        let me = self.me.lock().map(|m| m.clone()).unwrap_or_default();
        let room_id = chat_id.to_string();
        let network = self
            .chats
            .lock()
            .ok()
            .and_then(|cs| cs.iter().find(|c| c.id == chat_id).map(|c| c.network))
            .unwrap_or(Network::Other);

        // Cancel the previous room's subscription before opening the next.
        if let Ok(mut slot) = open_slot.lock() {
            if let Some(old) = slot.take() {
                if old.room_id == room_id {
                    return;
                }
                let _ = old.cancel.send(());
            }
        }
        // A build already in flight for an older room must not publish when it
        // finishes; it takes the room label and never touches the slot again.
        let build = generation.fetch_add(1, Ordering::SeqCst) + 1;

        self.rt.spawn(async move {
            let ctx = MapContext {
                me: me.clone(),
                network,
            };
            if let Err(e) = run_timeline(
                client,
                room_id,
                ctx,
                tx.clone(),
                open_slot,
                generation,
                build,
            )
            .await
            {
                let _ = tx.send(BackendEvent::Notice(format!("timeline failed: {e:#}")));
            }
        });
    }

    fn request_older(&self, chat_id: &str, limit: usize) {
        let Some(timeline) = self.open.lock().ok().and_then(|o| {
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

    fn take_events(&self) -> Option<Receiver<BackendEvent>> {
        self.rx.lock().ok().and_then(|mut rx| rx.take())
    }
}

impl Drop for LiveBackend {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.open.lock() {
            if let Some(old) = slot.take() {
                let _ = old.cancel.send(());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// One open room
// ---------------------------------------------------------------------------

async fn run_timeline(
    client: matrix_sdk::Client,
    room_id: String,
    ctx: MapContext,
    tx: Sender<BackendEvent>,
    open_slot: Arc<Mutex<Option<OpenTimeline>>>,
    generation: Arc<AtomicU64>,
    build: u64,
) -> Result<()> {
    let id = RoomId::parse(&room_id).context("parsing the room id")?;
    let Some(room) = client.get_room(&id) else {
        return Ok(());
    };
    let label = room_label(&room_id);
    let opened_at = std::time::Instant::now();
    let current = || generation.load(Ordering::SeqCst) == build;

    // What the event cache can hand a live timeline *before* this open. Only a
    // non-empty cache can have a stale tail.
    let cached_tail = cache_tail(&client, &id).await;
    if !current() {
        trace(format_args!("{label}: superseded before it opened"));
        return Ok(());
    }
    if cached_tail.is_none() {
        // No cached timeline and therefore no pagination token: matrix-sdk would
        // wait 3 s for a `prev_batch`. Seed the newest page from history.
        seed_history(&client, &room, &label).await;
    }

    let timeline = open_timeline(&room).await?;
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
        });
    }
    let (mut items, mut stream) = timeline.subscribe().await;
    trace(format_args!(
        "{label}: opened with {} source items in {:?}",
        items.len(),
        opened_at.elapsed()
    ));

    let inputs: Vec<_> = items.iter().map(|item| decode_item(item, &ctx)).collect();
    let (mut window, _) = TimelineWindow::from_inputs(ctx.clone(), inputs);
    // A seeded room already has its newest page; only a still-empty timeline
    // pays for history before the first paint.
    let mut at_start = false;
    if window.visible_len() == 0 {
        at_start = fill_initial(
            &timeline,
            &mut stream,
            &mut window,
            &mut items,
            &ctx,
            &label,
        )
        .await;
    }
    if !current() {
        trace(format_args!("{label}: superseded before the first page"));
        return Ok(());
    }
    if tx
        .send(BackendEvent::TimelineReset {
            chat_id: room_id.clone(),
            rows: window.rows(),
        })
        .is_err()
    {
        return Ok(());
    }

    // A live matrix-sdk-ui timeline can only paginate *backwards*, so anything
    // the event cache missed at the tail is invisible forever. Compare the
    // cache tail with the server (one read-only `/messages` page) and rebuild
    // from the newest page when the store is behind. Old rows stay on screen
    // until the repaired snapshot arrives.
    if let Some((cached_newest, cached_len)) = cached_tail {
        let server_newest = remote_tail(&room).await;
        trace(format_args!(
            "{label}: tail check: cache {cached_len} events, newest {}; server newest {}",
            clock(cached_newest),
            server_newest.map_or_else(|| "-".to_owned(), clock)
        ));
        if let Some(server_newest) = stale_tail(cached_newest, server_newest) {
            trace(format_args!(
                "{label}: STALE TAIL: server is {} ms ahead; clearing the event cache",
                server_newest - cached_newest
            ));
            // `forget_room` leaves a state entry behind in matrix-sdk 0.19 and
            // later `event_cache().room()` calls fail; the documented
            // "clear everything, keep the handles" path is the safe repair.
            match client.event_cache().clear_all_rooms().await {
                Ok(()) => {
                    drain_until_cleared(&mut stream, &mut window, &mut items, &ctx).await;
                    seed_history(&client, &room, &label).await;
                    at_start = fill_initial(
                        &timeline,
                        &mut stream,
                        &mut window,
                        &mut items,
                        &ctx,
                        &label,
                    )
                    .await;
                    let late = drain_quiet(&mut stream, &mut window, &mut items, &ctx).await;
                    trace(format_args!(
                        "{label}: repaired: {late} late batches, {} rows",
                        window.visible_len()
                    ));
                    if tx
                        .send(BackendEvent::TimelineReset {
                            chat_id: room_id.clone(),
                            rows: window.rows(),
                        })
                        .is_err()
                    {
                        return Ok(());
                    }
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
                if !at_start && window.visible_len() < INITIAL_VISIBLE_TARGET {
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
            }
            batch = stream.next() => {
                match batch {
                    Some(diffs) => {
                        let mut changes = Vec::new();
                        for diff in diffs {
                            apply_source(&mut window, &mut items, diff, &ctx, &mut changes);
                        }
                        if !changes.is_empty()
                            && tx
                                .send(BackendEvent::TimelineChanges {
                                    chat_id: room_id.clone(),
                                    changes,
                                })
                                .is_err()
                        {
                            return Ok(());
                        }
                    }
                    None => break,
                }
            }
        }
    }
    Ok(())
}

/// Build the room's live timeline. Receipt tracking is observation-only: this
/// module never calls a receipt-sending method.
async fn open_timeline(room: &matrix_sdk::Room) -> Result<Arc<Timeline>> {
    let timeline = TimelineBuilder::new(room)
        .with_focus(TimelineFocus::Live {
            hide_threaded_events: false,
        })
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

/// Page backwards until roughly a screenful of visible rows exists (state
/// events, dividers and hidden content do not count) or the start is reached.
/// Returns `true` when the room's start was reached.
async fn fill_initial<S>(
    timeline: &Timeline,
    stream: &mut S,
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    ctx: &MapContext,
    label: &str,
) -> bool
where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<TimelineItem>>>> + Unpin,
{
    let mut pages = 0usize;
    while window.visible_len() < INITIAL_VISIBLE_TARGET && pages < 8 {
        match timeline.paginate_backwards(30).await {
            Ok(hit_start) => {
                pages += 1;
                drain_one_batch(stream, window, items, ctx).await;
                if hit_start {
                    return true;
                }
            }
            Err(e) => {
                // A room holding only hidden state events (membership, profile
                // changes, redactions) has no visible row and may have no
                // pagination token either; say so instead of looking blank with
                // no clue in the trace.
                trace(format_args!(
                    "{label}: back-pagination failed after {pages} pages ({} rows): {e}",
                    window.visible_len()
                ));
                break;
            }
        }
    }
    false
}

/// Fill an empty room cache from the end of its history in one read-only
/// `/messages` round-trip.
async fn seed_history(client: &matrix_sdk::Client, room: &matrix_sdk::Room, label: &str) {
    match beeper_lite_core::eventcache::seed_from_history(client, room).await {
        Ok(true) => trace(format_args!("{label}: seeded the newest history page")),
        Ok(false) => {}
        Err(e) => trace(format_args!("{label}: could not seed history: {e}")),
    }
}

/// `(newest cached event timestamp in ms, event count)`, or `None` when empty.
async fn cache_tail(client: &matrix_sdk::Client, room_id: &RoomId) -> Option<(i64, usize)> {
    let (cache, _handle) = client.event_cache().room(room_id).await.ok()?;
    let events = cache.events().await.ok()?;
    let newest = events
        .iter()
        .filter_map(|event| event.timestamp_raw())
        .map(|ts| u64::from(ts.0) as i64)
        .max()?;
    Some((newest, events.len()))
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

async fn drain_one_batch<S>(
    stream: &mut S,
    window: &mut TimelineWindow,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<TimelineItem>>,
    ctx: &MapContext,
) where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<TimelineItem>>>> + Unpin,
{
    if let Ok(Some(diffs)) =
        tokio::time::timeout(std::time::Duration::from_secs(5), stream.next()).await
    {
        for diff in diffs {
            apply_source(window, items, diff, ctx, &mut Vec::new());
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
    let (sender_name, avatar_url) = match event.sender_profile() {
        TimelineDetails::Ready(profile) => (
            profile
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty()),
            profile.avatar_url.as_ref().map(ToString::to_string),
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
            reply = msglike.in_reply_to.as_ref().map(reply_input);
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
        avatar_url,
        own,
        timestamp_ms,
        kind,
        send_state: send_state(event.send_state()),
        read_by_others,
        reactions,
        reply,
    }
}

fn blank(id: String, kind: Kind) -> EventInput {
    EventInput {
        event_id: id,
        sender_id: String::new(),
        sender_name: None,
        avatar_url: None,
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

fn reply_input(reply: &InReplyToDetails) -> ReplyInput {
    match &reply.event {
        TimelineDetails::Ready(embedded) => ReplyInput {
            sender: Some(sender_from_profile(
                &embedded.sender_profile,
                &embedded.sender.to_string(),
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

fn sender_from_profile(profile: &TimelineDetails<Profile>, fallback: &str) -> String {
    if let TimelineDetails::Ready(profile) = profile
        && let Some(name) = profile.display_name.as_deref()
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    fallback.to_owned()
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

/// `BEEPER_TIMELINE_TRACE=1` prints per-room timeline diagnostics (counts,
/// timestamps, hashed room ids only — never bodies or names).
fn trace(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("BEEPER_TIMELINE_TRACE").is_some() {
        eprintln!("[timeline] {args}");
    }
}

fn room_label(room_id: &str) -> String {
    format!("{:08x}", (crate::mock::hash64(room_id) >> 32) as u32)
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

#[cfg(test)]
mod tests {
    use super::stale_tail;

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
}
