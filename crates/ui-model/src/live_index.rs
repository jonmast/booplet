//! The live global-search indexer (booplet-2th).
//!
//! The persistent store itself is [`booplet_core::search_index`]; this module is
//! the policy that fills it from a running Matrix session, read-only:
//!
//! * **Startup** — every joined room's already-decrypted event cache is indexed.
//!   No network, no timeline: a chat the app has ever opened (or seeded) is
//!   searchable immediately.
//! * **Incremental** — `EventCache::subscribe_to_room_generic_updates` names a
//!   room whenever its cache changed (new sync events, a timeline seed, a
//!   `/messages` page). The room's cache is re-read and the rows newer than the
//!   index's high-water mark (with an overlap for late decryption) are written.
//!   Edits and redactions always apply, even to older messages.
//! * **Backfill** — rooms whose history the cache never held are paged backwards
//!   with `/messages` (which decrypts), one page at a time with a gap, resuming
//!   from the stored token. Bounded per session and by the index's age limit.
//!
//! Mapping goes through the same [`crate::live_map::map_event`] the timeline
//! uses, so an indexed body and its snippet are exactly what the bubble shows.
//! `m.replace` edits are written under the *target* event id (or a hit would
//! point at the edit event and the jump would land on the wrong row), and a
//! redaction deletes the target row.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::RoomId;
use matrix_sdk::{Client, Room, RoomState};
use serde_json::Value;
use tokio::sync::broadcast::Receiver;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

use booplet_core::search_index::{DEFAULT_SCAN_CAP, Message, RoomMeta, SearchIndex, now_ms};

use crate::live::SessionShared;
use crate::live_map::{self, EventInput, Kind, MapContext, SendState};
use crate::model::Network;
use crate::search_hits;

/// Messages per backfill `/messages` page.
pub const BACKFILL_PAGE: u32 = 100;
/// The gap between two backfill pages: one request at a time, gentle on the
/// server. The event cache path is unaffected (it is local).
pub const BACKFILL_GAP: Duration = Duration::from_millis(250);
/// How many messages one session may backfill before it stops; the next session
/// resumes from the stored token.
pub const SESSION_BUDGET: usize = 20_000;
/// Re-index this much history before the high-water mark on every cache update,
/// so a late-decrypted event is not lost.
pub const OVERLAP_MS: i64 = 60 * 60 * 1000;
/// How many indexed messages between background prunes in a long session.
pub const PRUNE_EVERY: usize = 5_000;
/// The index's age bound, mirrored here so a cache pass never inserts a row the
/// next prune would delete.
pub const MAX_AGE_DAYS: i64 = 365;

/// A write the indexer applies for one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Put(Message),
    Delete(String),
}

/// The backfill's one policy (booplet-8id): run a `/messages` page only while
/// the reader is not in a global search. The query and the backfill share one
/// SDK client, and a backfill page decrypting in the background must not make a
/// search wait behind it.
///
/// Kept as a small state machine instead of inline loop code so a test can prove
/// pause and resume without a homeserver: a paused tick leaves the queue
/// untouched (and the stored token unadvanced), so the resume is the same page.
#[derive(Debug, Default)]
pub struct BackfillGate {
    paused_ticks: u64,
}

impl BackfillGate {
    /// The next room to page, or `None` when this tick must be skipped. A paused
    /// tick counts itself and consumes nothing.
    pub fn next_room(&mut self, search_active: bool, queue: &mut Vec<String>) -> Option<String> {
        if search_active {
            self.paused_ticks += 1;
            return None;
        }
        if queue.is_empty() {
            return None;
        }
        Some(queue.remove(0))
    }

    /// How many ticks the gate skipped because a search was open.
    pub fn paused_ticks(&self) -> u64 {
        self.paused_ticks
    }
}

/// Start the indexer on the current runtime. The returned handles are aborted
/// with the rest of the session (a sign-in replaces the client and the store).
pub(crate) fn spawn(
    shared: SessionShared,
    client: Client,
    secret: String,
    owner: String,
) -> Vec<JoinHandle<()>> {
    vec![tokio::spawn(run(shared, client, secret, owner))]
}

async fn run(shared: SessionShared, client: Client, secret: String, owner: String) {
    let config = shared.config.clone();
    let opened = tokio::task::spawn_blocking(move || {
        SearchIndex::open(&config, secret.as_bytes(), &owner).map(Arc::new)
    })
    .await;
    let index = match opened {
        Ok(Ok(index)) => index,
        Ok(Err(e)) => {
            warn!(%e, "global search index unavailable; message search stays off");
            return;
        }
        Err(e) => {
            warn!(%e, "global search index task failed; message search stays off");
            return;
        }
    };
    if let Ok(mut slot) = shared.index.lock() {
        *slot = Some(index.clone());
    }
    let pruned = index.clone();
    let pruned = tokio::task::spawn_blocking(move || pruned.prune(now_ms())).await;
    if let Ok(Ok(stats)) = pruned {
        debug!(?stats, "search index pruned at startup");
    }
    if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_some() {
        let counts = index.stats().unwrap_or_default();
        eprintln!(
            "[search-index] opened: {} rows, {} bytes",
            counts.0, counts.1
        );
    }

    // The room list is syncing; wait for it (or for the warm row cache) so the
    // startup pass and the backfill queue see the account's rooms instead of an
    // empty `client.rooms()`. A quiet account that takes longer still indexes
    // whatever arrives through the generic-update path below.
    wait_for_rooms(&shared, &client).await;
    // Subscribe before the startup pass, so an update during it is queued rather
    // than missed. A lagged receiver skips a batch, but the startup pass and the
    // next update re-read the whole room cache.
    let updates = client.event_cache().subscribe_to_room_generic_updates();
    let mut names: HashMap<String, MapContext> = HashMap::new();
    startup_pass(&shared, &client, &index, &mut names).await;
    loop_updates(&shared, &client, &index, updates, names).await;
}

/// Wait (bounded) for the first inbox snapshot before the startup pass.
async fn wait_for_rooms(shared: &SessionShared, client: &Client) {
    for _ in 0..120 {
        let have_rows = shared
            .chats
            .lock()
            .map(|chats| !chats.is_empty())
            .unwrap_or(false);
        if have_rows || !client.rooms().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn startup_pass(
    shared: &SessionShared,
    client: &Client,
    index: &Arc<SearchIndex>,
    names: &mut HashMap<String, MapContext>,
) {
    let mut joined: std::collections::HashSet<String> = std::collections::HashSet::new();
    for room in client.rooms() {
        if room.state() != RoomState::Joined {
            continue;
        }
        joined.insert(room.room_id().to_string());
        let Some(meta) = room_meta(shared, &room) else {
            continue;
        };
        let ctx = context_for(shared, &room, names).await;
        // The room row must exist even with an empty cache, so backfill can
        // record its token and the index knows its name.
        let touched = index.clone();
        let meta_touch = meta.clone();
        let _ = tokio::task::spawn_blocking(move || touched.touch_room(&meta_touch)).await;
        index_room_cache(index, client, &room, &meta, &ctx, age_floor()).await;
    }
    // Rooms left while this client was not running: their rows are stale, and a
    // global hit must never open a conversation the account no longer has.
    let listed = index.clone();
    let indexed = tokio::task::spawn_blocking(move || listed.rooms())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    for progress in indexed {
        if !joined.contains(&progress.room_id) {
            forget_room_id(index, &progress.room_id).await;
        }
    }
}

async fn loop_updates(
    shared: &SessionShared,
    client: &Client,
    index: &Arc<SearchIndex>,
    mut updates: Receiver<matrix_sdk::event_cache::RoomEventCacheGenericUpdate>,
    mut names: HashMap<String, MapContext>,
) {
    let mut queue = backfill_queue(shared, client);
    let mut budget = SESSION_BUDGET;
    let mut since_prune = 0usize;
    let mut gate = BackfillGate::default();
    let mut ticker = tokio::time::interval(BACKFILL_GAP);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first tick fires immediately; skip it so startup has settled.
    ticker.tick().await;
    while !queue.is_empty() && budget > 0 {
        tokio::select! {
            update = updates.recv() => {
                match update {
                    Ok(update) => {
                        handle_room_update(shared, client, index, &update.room_id, &mut names).await
                    }
                    // A lagged receiver only means one update was coalesced
                    // away; the next update for the room re-reads its cache.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = ticker.tick() => {
                if budget == 0 || queue.is_empty() {
                    continue;
                }
                // booplet-8id: a global search is open, so this page waits. The
                // queue and the room's token are untouched, so the resume pages
                // the same room; the next tick tries again.
                let searching = shared.search_active.load(Ordering::Relaxed);
                let Some(room_id) = gate.next_room(searching, &mut queue) else {
                    continue;
                };
                // A `None` page means that room failed; it is parked until the
                // next launch (its token is unchanged, so the resume starts at
                // the same page) rather than eating the session's whole budget.
                if let Some(examined) =
                    backfill_page(shared, client, index, &room_id, &mut names).await
                {
                    let done = match index.progress(&room_id) {
                        Ok(Some(progress)) => progress.done,
                        _ => true,
                    };
                    if !done {
                        queue.push(room_id);
                    }
                    budget = budget.saturating_sub(examined);
                    since_prune += examined;
                }
                if since_prune >= PRUNE_EVERY {
                    since_prune = 0;
                    let pruned = index.clone();
                    let _ = tokio::task::spawn_blocking(move || pruned.prune(now_ms())).await;
                }
            }
        }
    }
    debug!(
        paused_ticks = gate.paused_ticks(),
        "search index backfill finished for this session"
    );
    // Keep indexing arrivals for as long as the session lives, even after the
    // backfill budget is spent: that is the cheap, always-on path.
    loop {
        let update = match updates.recv().await {
            Ok(update) => update,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        };
        handle_room_update(shared, client, index, &update.room_id, &mut names).await;
    }
}

/// One cache update: re-index the room's newest events. A room that is no
/// longer joined (left, kicked, forgotten) has its rows deleted instead, so
/// global search cannot surface a conversation the account no longer has.
async fn handle_room_update(
    shared: &SessionShared,
    client: &Client,
    index: &Arc<SearchIndex>,
    room_id: &RoomId,
    names: &mut HashMap<String, MapContext>,
) {
    let Some(room) = client.get_room(room_id) else {
        forget_room(index, room_id).await;
        return;
    };
    if room.state() != RoomState::Joined {
        forget_room(index, room_id).await;
        return;
    }
    let Some(meta) = room_meta(shared, &room) else {
        return;
    };
    let ctx = context_for(shared, &room, names).await;
    let floor = index
        .newest_ts(room_id.as_str())
        .ok()
        .flatten()
        .map(|ts| ts.saturating_sub(OVERLAP_MS))
        .unwrap_or(0);
    index_room_cache(index, client, &room, &meta, &ctx, floor).await;
}

async fn forget_room(index: &Arc<SearchIndex>, room_id: &RoomId) {
    let index = index.clone();
    let room_id = room_id.to_string();
    let _ = tokio::task::spawn_blocking(move || index.forget_room(&room_id)).await;
}

async fn forget_room_id(index: &Arc<SearchIndex>, room_id: &str) {
    let index = index.clone();
    let room_id = room_id.to_string();
    let _ = tokio::task::spawn_blocking(move || index.forget_room(&room_id)).await;
}

/// Rooms to backfill, in inbox order: the chats the reader actually uses first.
fn backfill_queue(shared: &SessionShared, client: &Client) -> Vec<String> {
    let mut queue: Vec<String> = shared
        .chats
        .lock()
        .map(|chats| chats.iter().map(|c| c.id.clone()).collect())
        .unwrap_or_default();
    for room in client.rooms() {
        if room.state() != RoomState::Joined {
            continue;
        }
        let id = room.room_id().to_string();
        if !queue.contains(&id) {
            queue.push(id);
        }
    }
    queue.retain(|id| RoomId::parse(id).is_ok_and(|room_id| client.get_room(&room_id).is_some()));
    queue
}

/// The oldest timestamp the index keeps, in ms.
fn age_floor() -> i64 {
    now_ms().saturating_sub(MAX_AGE_DAYS * 86_400_000)
}

/// Fetch one page of `/messages` and index it. Returns how many events were
/// examined (the session budget's unit).
async fn backfill_page(
    shared: &SessionShared,
    client: &Client,
    index: &Arc<SearchIndex>,
    room_id: &str,
    names: &mut HashMap<String, MapContext>,
) -> Option<usize> {
    let parsed = RoomId::parse(room_id).ok()?;
    let room = client.get_room(&parsed)?;
    if room.state() != RoomState::Joined {
        forget_room(index, &parsed).await;
        return None;
    }
    let meta = room_meta(shared, &room)?;
    let token = index.progress(room_id).ok().flatten().and_then(|p| p.token);
    let mut options = MessagesOptions::backward();
    options.limit = matrix_sdk::ruma::UInt::from(BACKFILL_PAGE);
    options.from = token;
    let page = match room.messages(options).await {
        Ok(page) => page,
        Err(e) => {
            debug!(%e, room = %room_id, "search backfill page failed; retrying next session");
            return None;
        }
    };
    let examined = page.chunk.len();
    let cutoff = age_floor();
    let ctx = context_for(shared, &room, names).await;
    let ops = ops_from_events(&page.chunk, &ctx, cutoff);
    let at_start = page.end.is_none();
    let indexed = apply_ops(index, &meta, ops);
    // The page's own newest row is already below the age bound: everything older
    // is too, so the room is done.
    let oldest = page
        .chunk
        .iter()
        .filter_map(|event| {
            event
                .timestamp()
                .map(|ts| i64::try_from(u64::from(ts.0)).unwrap_or(0))
        })
        .min()
        .unwrap_or(0);
    let past_age = oldest > 0 && oldest < cutoff;
    let cloned = index.clone();
    let progress_meta = meta.clone();
    let token = page.end.clone();
    let done = at_start || past_age;
    let _ = tokio::task::spawn_blocking(move || {
        cloned.set_backfill(&progress_meta, token.as_deref(), done)
    })
    .await;
    debug!(room = %room_id, examined, indexed, done, "search backfill page");
    Some(examined.max(1))
}

/// Map and apply a room's cached events. `floor` (ms) skips messages older than
/// the high-water mark; edits and redactions always apply.
async fn index_room_cache(
    index: &Arc<SearchIndex>,
    client: &Client,
    room: &Room,
    meta: &RoomMeta,
    ctx: &MapContext,
    floor: i64,
) {
    let Ok((cache, _handle)) = client.event_cache().room(room.room_id()).await else {
        return;
    };
    let Ok(events) = cache.events().await else {
        return;
    };
    let ops = ops_from_events(&events, ctx, floor);
    if ops.is_empty() {
        return;
    }
    let index = index.clone();
    let meta_clone = meta.clone();
    let wrote = tokio::task::spawn_blocking(move || apply_ops(&index, &meta_clone, ops)).await;
    if let Ok(wrote) = wrote {
        debug!(room = %meta.room_id, wrote, "search index cache pass");
    }
}

/// Puts first, then deletes, so a redaction in the same batch wins.
fn apply_ops(index: &SearchIndex, meta: &RoomMeta, ops: Vec<Op>) -> usize {
    let messages: Vec<Message> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Put(message) => Some(message.clone()),
            Op::Delete(_) => None,
        })
        .collect();
    let mut wrote = index.index(meta, &messages).unwrap_or(0);
    for op in ops {
        if let Op::Delete(event_id) = op {
            let _ = index.delete(&meta.room_id, &event_id);
            wrote += 1;
        }
    }
    wrote
}

async fn context_for(
    shared: &SessionShared,
    room: &Room,
    names: &mut HashMap<String, MapContext>,
) -> MapContext {
    let room_id = room.room_id().to_string();
    if let Some(ctx) = names.get(&room_id) {
        return ctx.clone();
    }
    let network = shared
        .chats
        .lock()
        .ok()
        .and_then(|chats| chats.iter().find(|c| c.id == room_id).map(|c| c.network))
        .unwrap_or(Network::Other);
    let me = shared.me.lock().map(|m| m.clone()).unwrap_or_default();
    let mut ctx = MapContext::new(me, network);
    ctx.names = crate::live::member_names(room).await;
    names.insert(room_id, ctx.clone());
    ctx
}

fn room_meta(shared: &SessionShared, room: &Room) -> Option<RoomMeta> {
    let room_id = room.room_id().to_string();
    let chat = shared
        .chats
        .lock()
        .ok()
        .and_then(|chats| chats.iter().find(|c| c.id == room_id).cloned());
    let name = chat
        .as_ref()
        .map(|c| c.name.clone())
        .filter(|n| !n.trim().is_empty())
        .or_else(|| room.name())
        .unwrap_or_else(|| "Chat".to_string());
    // The inbox's own classification is the one the UI draws; a joined room the
    // row cache does not know yet is treated as a group (the safe default for a
    // DM/group filter: a DM never hides behind "groups").
    let is_dm = chat.as_ref().is_some_and(|c| c.is_dm);
    let network = chat.map(|c| c.network.label().to_string());
    Some(RoomMeta {
        room_id,
        name,
        network,
        is_dm,
    })
}

/// The index operations for one batch of decrypted events.
///
/// Only messages and stickers with text are kept; notices, redactions,
/// undecryptable events and delivery reports are not searchable. A `m.replace`
/// edit is written under the *target* event id with the edit's timestamp, and a
/// redaction becomes a delete of its target.
pub fn ops_from_events(events: &[TimelineEvent], ctx: &MapContext, floor_ms: i64) -> Vec<Op> {
    let mut ops = Vec::new();
    for event in events {
        if event.kind.is_utd() {
            continue;
        }
        let Some(event_id) = event.event_id().map(ToString::to_string) else {
            continue;
        };
        // The event cache and `/messages` hand back decrypted events, so their
        // raw JSON is the plaintext event. A UTD was skipped above.
        let Ok(raw) = serde_json::from_str::<Value>(event.raw().json().get()) else {
            continue;
        };
        let kind = live_map::kind_from_json(&raw);
        match &kind {
            Kind::Redacted => {
                if let Some(target) = redaction_target(&raw) {
                    ops.push(Op::Delete(target));
                }
                continue;
            }
            Kind::Message { .. } | Kind::Sticker { .. } => {}
            _ => continue,
        }
        let sender_id = event
            .sender()
            .map(|sender| sender.to_string())
            .unwrap_or_else(|| {
                raw.get("sender")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            });
        let timestamp_ms = event
            .timestamp()
            .map(|ts| i64::try_from(u64::from(ts.0)).unwrap_or(0))
            .or_else(|| {
                raw.get("origin_server_ts")
                    .and_then(Value::as_i64)
                    .filter(|ms| *ms > 0)
            })
            .unwrap_or(0);
        let input = EventInput {
            event_id: event_id.clone(),
            sender_name: ctx.names.get(&sender_id).cloned(),
            sender_id: sender_id.clone(),
            avatar: None,
            own: sender_id == ctx.me,
            timestamp_ms,
            kind: kind.clone(),
            send_state: SendState::None,
            read_by_others: false,
            reactions: Vec::new(),
            reply: None,
        };
        let Some(row) = live_map::map_event(&input, ctx, &HashMap::new()).row else {
            continue;
        };
        if !search_hits::searchable(&row) {
            continue;
        }
        // `map_event` leaves a sticker's body empty; its `body` field is the
        // sticker's name/description and is worth finding.
        let body = match &kind {
            Kind::Sticker { content } => content
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            _ => row.body.clone(),
        };
        let Some(target) = edit_target(&raw) else {
            if timestamp_ms < floor_ms || body.trim().is_empty() {
                continue;
            }
            ops.push(Op::Put(Message {
                event_id,
                ts: timestamp_ms,
                sender: row.sender,
                body,
            }));
            continue;
        };
        // An edit may target a message older than the floor: the new text must
        // still land, under the original event id so a jump finds the row.
        if body.trim().is_empty() {
            ops.push(Op::Delete(target));
        } else {
            ops.push(Op::Put(Message {
                event_id: target,
                ts: timestamp_ms,
                sender: row.sender,
                body,
            }));
        }
    }
    ops
}

/// The message a `m.replace` edit changes, when this event is an edit.
fn edit_target(raw: &Value) -> Option<String> {
    let relates = raw.get("content")?.get("m.relates_to")?;
    if relates.get("rel_type").and_then(Value::as_str)? != "m.replace" {
        return None;
    }
    let target = relates.get("event_id").and_then(Value::as_str)?;
    Some(target.to_string())
}

/// The event a redaction removes. v11 keeps it in `content.redacts`, older room
/// versions at the top level.
fn redaction_target(raw: &Value) -> Option<String> {
    raw.get("content")
        .and_then(|content| content.get("redacts"))
        .and_then(Value::as_str)
        .or_else(|| raw.get("redacts").and_then(Value::as_str))
        .map(str::to_owned)
}

/// Query the persistent index for one page. Shared by the backend's
/// [`crate::backend::Backend::search_messages`] implementation. The filters are
/// the request's own snapshot, so a continuation repeats them exactly.
pub fn query(
    index: &SearchIndex,
    needle: &str,
    after: Option<(i64, String)>,
    limit: usize,
    filters: &crate::global_search::Filters,
) -> booplet_core::search_index::Page {
    let cursor = after.map(|(ts, event_id)| booplet_core::search_index::Cursor { ts, event_id });
    index
        .query(&booplet_core::search_index::Query {
            needle,
            room: None,
            network: filters.network.map(|network| network.label()),
            dm: filters.dm,
            since_ts: filters.since_ts,
            after: cursor.as_ref(),
            limit,
            scan_cap: DEFAULT_SCAN_CAP,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use serde_json::json;

    fn ctx() -> MapContext {
        let mut ctx = MapContext::new("@me:beeper.com", Network::WhatsApp);
        ctx.names
            .insert("@maya:beeper.com".to_string(), "Maya".to_string());
        ctx
    }

    fn event(value: Value) -> TimelineEvent {
        let raw = serde_json::from_value(value).expect("a sync event");
        TimelineEvent::from_plaintext(raw)
    }

    fn text_event(id: &str, ts: u64, sender: &str, body: &str) -> TimelineEvent {
        event(json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": sender,
            "origin_server_ts": ts,
            "content": {"msgtype": "m.text", "body": body},
        }))
    }

    #[test]
    fn messages_are_mapped_with_the_timeline_sender_and_body() {
        let ops = ops_from_events(
            &[text_event(
                "$a",
                5_000,
                "@maya:beeper.com",
                "the radiator is fixed",
            )],
            &ctx(),
            0,
        );
        assert_eq!(
            ops,
            vec![Op::Put(Message {
                event_id: "$a".into(),
                ts: 5_000,
                sender: "Maya".into(),
                body: "the radiator is fixed".into(),
            })]
        );
    }

    #[test]
    fn notices_redactions_utds_and_delivery_reports_are_not_indexed() {
        let notice = event(json!({
            "type": "m.room.member",
            "event_id": "$join",
            "sender": "@maya:beeper.com",
            "origin_server_ts": 1_000,
            "state_key": "@maya:beeper.com",
            "content": {"membership": "join"},
        }));
        let status = event(json!({
            "type": "com.beeper.message_send_status",
            "event_id": "$status",
            "sender": "@me:beeper.com",
            "origin_server_ts": 2_000,
            "content": {"m.relates_to": {"event_id": "$a"}, "status": "SUCCESS"},
        }));
        let ops = ops_from_events(&[notice, status], &ctx(), 0);
        assert!(ops.is_empty(), "no searchable rows: {ops:?}");
    }

    #[test]
    fn a_redaction_deletes_its_target() {
        let redaction = event(json!({
            "type": "m.room.redaction",
            "event_id": "$r",
            "sender": "@me:beeper.com",
            "origin_server_ts": 9_000,
            "content": {"redacts": "$a"},
        }));
        assert_eq!(
            ops_from_events(&[redaction], &ctx(), 0),
            vec![Op::Delete("$a".into())]
        );
    }

    #[test]
    fn an_edit_is_written_under_the_target_id_and_beats_the_floor() {
        let edit = event(json!({
            "type": "m.room.message",
            "event_id": "$edit",
            "sender": "@me:beeper.com",
            "origin_server_ts": 9_000,
            "content": {
                "msgtype": "m.text",
                "body": "* the radiator is fixed now",
                "m.new_content": {"msgtype": "m.text", "body": "the radiator is fixed now"},
                "m.relates_to": {"rel_type": "m.replace", "event_id": "$a"},
            },
        }));
        // The edit's own timestamp is above the floor, but the *target* is old;
        // either way the new text lands under the target id.
        let ops = ops_from_events(&[edit], &ctx(), 8_000);
        assert_eq!(
            ops,
            vec![Op::Put(Message {
                event_id: "$a".into(),
                ts: 9_000,
                sender: "You".into(),
                body: "the radiator is fixed now".into(),
            })]
        );
    }

    #[test]
    fn the_floor_skips_old_messages_but_not_new_ones() {
        let events = [
            text_event("$old", 1_000, "@maya:beeper.com", "the radiator"),
            text_event("$new", 5_000, "@maya:beeper.com", "the radiator again"),
        ];
        let ops = ops_from_events(&events, &ctx(), 4_000);
        assert_eq!(ops.len(), 1);
        assert!(matches!(&ops[0], Op::Put(m) if m.event_id == "$new"));
    }

    #[test]
    fn the_backfill_pauses_while_a_search_is_open_and_resumes() {
        let mut gate = BackfillGate::default();
        let mut queue = vec!["!a:beeper.com".to_string(), "!b:beeper.com".to_string()];

        assert_eq!(gate.next_room(true, &mut queue), None);
        assert_eq!(
            queue,
            vec!["!a:beeper.com".to_string(), "!b:beeper.com".to_string()],
            "a paused tick consumes nothing, so the resume is the same room"
        );
        assert_eq!(gate.paused_ticks(), 1);

        assert_eq!(
            gate.next_room(false, &mut queue).as_deref(),
            Some("!a:beeper.com")
        );
        assert_eq!(gate.next_room(true, &mut queue), None);
        assert_eq!(
            gate.next_room(false, &mut queue).as_deref(),
            Some("!b:beeper.com")
        );
        assert_eq!(gate.next_room(false, &mut queue), None, "an empty queue");
        assert_eq!(gate.paused_ticks(), 2);
    }
}
