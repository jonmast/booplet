//! Sync + measurement + report collection.
//!
//! PURELY OBSERVATIONAL: this module may read rooms, state, account data and
//! latest events. It never sends messages, receipts, typing, read markers,
//! reactions or account-data writes.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use matrix_sdk::{
    Client, Room, RoomMemberships, RoomState,
    deserialized_responses::{TimelineEvent, TimelineEventKind},
    ruma::{
        OwnedRoomId, RoomId,
        events::{
            AnySyncMessageLikeEvent, AnySyncTimelineEvent, GlobalAccountDataEventType,
            RoomAccountDataEventType, StateEventType, SyncMessageLikeEvent,
            room::message::MessageType,
        },
    },
};
use matrix_sdk_base::latest_event::LatestEventValue;
use matrix_sdk_ui::{
    RoomListService,
    room_list_service::RoomListLoadingState,
    sync_service::{State as SyncState, SyncService},
};
use serde::Serialize;
use tracing::{debug, info, warn};

use crate::api::BeeperApi;
use crate::bridges::{
    BRIDGE_STATE_EVENT, BridgeAccount, BridgeInventory, BridgeStateSource, BridgeSummary,
    parse_bridge_state,
};
use crate::classify::{ChatType, HiddenReason, RoomClassification, RoomFacts, classify};
use crate::inbox::{InboxDoneContent, MarkedUnreadContent, MuteContent, TagEventContent};
use crate::matrix::{OpenedSession, live_room_count};
use crate::session::SessionRecord;
use crate::util::{now_ms, preview_body, proc_rss_kb};

const META_LIST_NAME: &str = "beeper_meta";
/// Upper bound for the metadata list's selective range. The server returns at
/// most the rooms that exist, so overshooting is harmless.
const META_MAX_ROOMS: u32 = 5000;
const PREVIEW_CHARS: usize = 40;

#[derive(Debug, Clone, Copy)]
pub struct ReportOptions {
    pub timeout: Duration,
    pub sample: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Timings {
    /// Process start -> client built and cached rooms visible.
    pub cache_ready_ms: u64,
    pub cached_rooms: usize,
    /// Process start -> sliding sync started.
    pub sync_start_ms: u64,
    /// Process start -> first room-list batch available.
    pub first_batch_ms: Option<u64>,
    /// Process start -> every room in the list fetched.
    pub all_rooms_ms: Option<u64>,
    /// Process start -> end of the extra metadata (m.bridge) sync, if it ran.
    pub metadata_sync_ms: Option<u64>,
    pub metadata_sync_ran: bool,
    /// Process start -> status-collection finished.
    pub total_ms: u64,
    pub restarts: u32,
}

impl Timings {
    pub fn new(process_start: Instant, cached_rooms: usize) -> Self {
        Self {
            cache_ready_ms: millis(process_start),
            cached_rooms,
            sync_start_ms: millis(process_start),
            first_batch_ms: None,
            all_rooms_ms: None,
            metadata_sync_ms: None,
            metadata_sync_ran: false,
            total_ms: 0,
            restarts: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MemoryStats {
    pub rss_kb: Option<u64>,
    pub peak_rss_kb: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NetworkCounts {
    pub rooms: usize,
    pub inbox: usize,
    pub dm: usize,
    pub group_dm: usize,
    pub group: usize,
    pub hidden: usize,
    pub archived: usize,
    pub unread_rooms: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RoomCounts {
    pub total: usize,
    pub joined: usize,
    pub invited: usize,
    pub left: usize,
    pub hidden: usize,
    pub visible: usize,
    pub dm: usize,
    pub group_dm: usize,
    pub group: usize,
    pub space: usize,
    pub unknown: usize,
    pub by_network: BTreeMap<String, NetworkCounts>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct InboxCounts {
    pub archived: usize,
    pub raw_archived: usize,
    pub low_priority: usize,
    pub in_archive_view: usize,
    pub pinned: usize,
    pub muted: usize,
    pub marked_unread: usize,
    pub unread_rooms: usize,
    pub unread_messages: u64,
    pub highlights: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LatestMessageReport {
    pub timestamp_ms: Option<u64>,
    /// `decrypted`, `plaintext` or `utd` (unable to decrypt).
    pub encryption: &'static str,
    pub utd_reason: Option<String>,
    pub event_type: Option<String>,
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SampleRoom {
    pub room_id: String,
    pub name: Option<String>,
    pub network: Option<String>,
    pub network_display: Option<String>,
    pub chat_type: ChatType,
    pub unread_messages: u64,
    pub marked_unread: bool,
    pub pinned: bool,
    pub muted: bool,
    pub latest: Option<LatestMessageReport>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReport {
    pub user_id: String,
    pub device_id: String,
    pub homeserver: String,
    pub fully_loaded: bool,
    pub timings: Timings,
    pub memory: MemoryStats,
    pub rooms: RoomCounts,
    pub inbox: InboxCounts,
    pub bridge_state_source: String,
    pub matrix_account: Option<BridgeSummary>,
    pub bridges: Vec<BridgeSummary>,
    pub accounts: Vec<BridgeAccount>,
    pub sample: Vec<SampleRoom>,
    pub warnings: Vec<String>,
}

/// Start sliding sync (RoomListService) over Simplified Sliding Sync.
pub struct RunningSync {
    pub service: SyncService,
    pub room_list: std::sync::Arc<RoomListService>,
}

pub async fn start_sync(client: &Client) -> Result<RunningSync> {
    let service = SyncService::builder(client.clone())
        .with_room_list_timeline_limit(1)
        .build()
        .await
        .context("building SyncService")?;
    let room_list = service.room_list_service();
    service.start().await;
    info!("sliding sync started");
    Ok(RunningSync { service, room_list })
}

/// RoomListService does not request `m.bridge`, and its SlidingSync instance is
/// private. On a cold store we therefore run one extra read-only SSS pass with a
/// dedicated list to fetch bridge state for all rooms. On a warm store the state
/// is already cached and this is skipped.
pub async fn ensure_bridge_metadata(client: &Client, timeout: Duration) -> (bool, bool, Duration) {
    let started = Instant::now();
    let rooms = client.rooms();
    let mut missing = 0usize;
    let mut total = 0usize;
    for room in &rooms {
        if !matches!(room.state(), RoomState::Joined | RoomState::Invited) {
            continue;
        }
        total += 1;
        if load_bridge_info(room).await.0.is_none() {
            missing += 1;
        }
    }
    if total == 0 || missing * 10 <= total {
        debug!(
            missing,
            total, "bridge metadata already cached; skipping extra sync"
        );
        return (false, true, started.elapsed());
    }

    info!(
        missing,
        total, "fetching bridge metadata with an extra sliding-sync pass"
    );
    let builder = match client.sliding_sync("beeper-meta") {
        Ok(builder) => builder,
        Err(e) => {
            warn!(%e, "could not create metadata sliding sync");
            return (true, false, started.elapsed());
        }
    };
    let meta = matrix_sdk::SlidingSyncList::builder(META_LIST_NAME)
        // Cover the whole account, with headroom, but avoid an absurd range.
        .sync_mode(
            matrix_sdk::SlidingSyncMode::new_selective()
                .add_range(0..=(total as u32).saturating_add(50).clamp(100, META_MAX_ROOMS)),
        )
        .timeline_limit(0)
        .required_state(vec![
            // m.bridge/uk.half-shot.bridge use the protocol ID as state key.
            (StateEventType::from("m.bridge"), "*".to_owned()),
            (StateEventType::from("uk.half-shot.bridge"), "*".to_owned()),
            (StateEventType::RoomCreate, String::new()),
            (
                StateEventType::from("com.beeper.exclude_from_timeline"),
                "*".to_owned(),
            ),
        ]);

    let sliding_sync = match builder.add_list(meta).build().await {
        Ok(sss) => sss,
        Err(e) => {
            warn!(%e, "could not build metadata sliding sync");
            return (true, false, started.elapsed());
        }
    };

    let deadline = Instant::now() + timeout;
    let stream = sliding_sync.sync();
    futures_util::pin_mut!(stream);
    let mut ok = false;
    loop {
        if Instant::now() >= deadline {
            warn!("metadata sync timed out");
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, stream.next()).await {
            Ok(Some(Ok(_))) => {
                let state = sliding_sync
                    .on_list(META_LIST_NAME, |list| std::future::ready(list.state()))
                    .await;
                if matches!(
                    state,
                    Some(matrix_sdk::SlidingSyncListLoadingState::FullyLoaded)
                ) {
                    ok = true;
                    break;
                }
            }
            Ok(Some(Err(e))) => {
                warn!(%e, "metadata sliding sync error");
                break;
            }
            Ok(None) => break,
            Err(_) => {
                warn!("metadata sync timed out");
                break;
            }
        }
    }
    let _ = sliding_sync.stop_sync();
    (true, ok, started.elapsed())
}

struct WaitOutcome {
    fully_loaded: bool,
    first_batch_ms: Option<u64>,
    all_rooms_ms: Option<u64>,
    restarts: u32,
}

/// Wait until the room list and metadata list are fully loaded, restarting sync
/// with backoff on errors. Returns a partial outcome on timeout (go/no-go data).
async fn wait_until_ready(
    client: &Client,
    running: &RunningSync,
    process_start: Instant,
    timeout: Duration,
    progress: &mut dyn FnMut(String),
) -> Result<WaitOutcome> {
    let all_rooms = running.room_list.all_rooms().await?;
    let mut loading = all_rooms.loading_state();
    let mut sync_state = running.service.state();

    let deadline = Instant::now() + timeout;
    let mut first_batch_ms = None;
    let mut all_rooms_ms = None;
    let mut restarts = 0u32;
    let mut backoff = Duration::from_secs(1);
    let mut last_progress = Instant::now();
    let mut last_count = 0usize;

    loop {
        if Instant::now() >= deadline {
            warn!("sync timeout reached before the room list was fully loaded");
            break;
        }

        tokio::select! {
            biased;
            state = sync_state.next() => {
                match state {
                    Some(SyncState::Error(e)) => {
                        warn!(error = %e, "sliding sync error; restarting with backoff");
                        progress(format!("sync error ({e}); retrying in {}s", backoff.as_secs()));
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(30));
                        running.service.start().await;
                        restarts += 1;
                    }
                    Some(SyncState::Terminated) | None => {
                        warn!("sliding sync terminated unexpectedly; restarting");
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(30));
                        running.service.start().await;
                        restarts += 1;
                    }
                    Some(SyncState::Running) => {
                        backoff = Duration::from_secs(1);
                        debug!("sync service running");
                    }
                    Some(SyncState::Idle) | Some(SyncState::Offline) => {}
                }
            }
            loading_state = loading.next() => {
                if let Some(RoomListLoadingState::Loaded { .. }) = loading_state
                    && first_batch_ms.is_none()
                {
                    first_batch_ms = Some(millis(process_start));
                    let max = match loading.get() {
                        RoomListLoadingState::Loaded { maximum_number_of_rooms } => maximum_number_of_rooms,
                        RoomListLoadingState::NotLoaded => None,
                    };
                    info!(?max, "first room-list batch available");
                    progress(format!("first batch at {:.1}s", millis(process_start) as f64 / 1000.0));
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(200)) => {}
        }

        let max = match loading.get() {
            RoomListLoadingState::Loaded {
                maximum_number_of_rooms,
            } => maximum_number_of_rooms,
            RoomListLoadingState::NotLoaded => None,
        };
        let count = live_room_count(client);

        if let Some(max) = max
            && count >= max as usize
        {
            if first_batch_ms.is_none() {
                first_batch_ms = Some(millis(process_start));
            }
            all_rooms_ms = Some(millis(process_start));
            info!(rooms = count, max, "all rooms loaded");
            progress(format!(
                "all {count} rooms loaded at {:.1}s",
                millis(process_start) as f64 / 1000.0
            ));
            break;
        }

        if max.is_none() && count > 0 && first_batch_ms.is_some() {
            // Server did not report a maximum: accept a stable count for 3s.
            if count == last_count && last_progress.elapsed() >= Duration::from_secs(3) {
                all_rooms_ms = Some(millis(process_start));
                info!(rooms = count, "room count stable; treating as fully loaded");
                break;
            }
        }

        if last_progress.elapsed() >= Duration::from_secs(3) {
            progress(format!(
                "syncing… {count}/{} rooms",
                max.map(|m| m.to_string()).unwrap_or_else(|| "?".into())
            ));
            last_progress = Instant::now();
            last_count = count;
        }
    }

    Ok(WaitOutcome {
        fully_loaded: all_rooms_ms.is_some(),
        first_batch_ms,
        all_rooms_ms,
        restarts,
    })
}

pub async fn collect_report(
    opened: &OpenedSession,
    process_start: Instant,
    opts: ReportOptions,
    progress: &mut dyn FnMut(String),
) -> Result<SyncReport> {
    let client = &opened.client;
    let mut warnings: Vec<String> = Vec::new();

    let cached_rooms = live_room_count(client);
    let mut timings = Timings::new(process_start, cached_rooms);
    progress(format!(
        "cache ready: {cached_rooms} rooms in {:.2}s",
        timings.cache_ready_ms as f64 / 1000.0
    ));

    let running = start_sync(client).await?;
    timings.sync_start_ms = millis(process_start);
    progress(format!(
        "sync started at {:.2}s",
        timings.sync_start_ms as f64 / 1000.0
    ));

    let outcome = wait_until_ready(client, &running, process_start, opts.timeout, progress).await?;
    timings.first_batch_ms = outcome.first_batch_ms;
    timings.all_rooms_ms = outcome.all_rooms_ms;
    timings.restarts = outcome.restarts;
    if !outcome.fully_loaded {
        warnings.push(format!(
            "room list was not fully loaded within {}s (partial report)",
            opts.timeout.as_secs()
        ));
    }

    // m.bridge is not part of RoomListService's required state; fetch it with a
    // short extra read-only pass on cold stores.
    let (metadata_ran, metadata_ok, metadata_elapsed) =
        ensure_bridge_metadata(client, Duration::from_secs(60)).await;
    timings.metadata_sync_ran = metadata_ran;
    if metadata_ran {
        timings.metadata_sync_ms = Some(millis(process_start));
        progress(format!(
            "bridge metadata pass finished in {:.1}s (ok={metadata_ok})",
            metadata_elapsed.as_secs_f64()
        ));
    }
    if metadata_ran && !metadata_ok {
        warnings
            .push("bridge metadata sync did not fully load; some networks may be unknown".into());
    }

    // Let OneShot key-backup download/decryption settle before sampling bodies.
    let backup_steady = tokio::time::timeout(
        Duration::from_secs(30),
        client.encryption().backups().wait_for_steady_state(),
    )
    .await;
    if backup_steady.is_err() {
        warnings.push("key backup did not reach a steady state within 30s".into());
    }

    // ---- bridge inventory -------------------------------------------------
    let (inventory, bridge_warnings) =
        load_bridge_inventory_for_client(client, &opened.record).await;
    warnings.extend(bridge_warnings);
    if matches!(inventory.source, BridgeStateSource::None) {
        warnings.push(
            "com.beeper.bridge_state account data not found; networks inferred from ghost members"
                .into(),
        );
    }
    let known_bridges = inventory.bridge_ids();

    // ---- room facts + classification -------------------------------------
    let direct_rooms = load_direct_rooms(client).await;
    let now = now_ms();
    let mut rooms = RoomCounts::default();
    let mut inbox = InboxCounts::default();
    let mut sample_candidates: Vec<(u64, SampleRoom)> = Vec::new();
    let mut bridge_missing = 0usize;

    for room in client.rooms() {
        match room.state() {
            RoomState::Joined => rooms.joined += 1,
            RoomState::Invited => rooms.invited += 1,
            RoomState::Left | RoomState::Knocked | RoomState::Banned => {
                rooms.left += 1;
                continue;
            }
        }
        rooms.total += 1;

        let facts = room_facts(client, &room, &direct_rooms).await;
        if facts.bridge.is_none() && !facts.members.is_empty() {
            bridge_missing += 1;
        }
        let class = classify(&facts, &known_bridges, now);
        tally(&mut rooms, &mut inbox, &class);

        let latest = latest_message(&room);
        if class.in_inbox() {
            let ts = latest.as_ref().and_then(|l| l.timestamp_ms).unwrap_or(0);
            sample_candidates.push((
                ts,
                SampleRoom {
                    room_id: facts.room_id.clone(),
                    name: facts.name.clone(),
                    network: class.network.clone(),
                    network_display: class.network_display.clone(),
                    chat_type: class.chat_type,
                    unread_messages: class.inbox.unread_messages,
                    marked_unread: class.inbox.marked_unread,
                    pinned: class.inbox.pinned,
                    muted: class.inbox.muted,
                    latest,
                },
            ));
        }
    }

    if bridge_missing > 0 {
        warnings.push(format!(
            "{bridge_missing} rooms had no m.bridge state locally (network may rely on ghosts)"
        ));
    }

    sample_candidates.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
    let mut sample: Vec<SampleRoom> = sample_candidates
        .into_iter()
        .take(opts.sample)
        .map(|(_, room)| room)
        .collect();

    // Latest events stored before the recovery code was entered can still be
    // UTD. Refetch only the sampled events (<= `sample` GETs, read-only) so the
    // report reflects whether decryption now works.
    for room in &mut sample {
        refresh_latest_if_utd(client, room).await;
    }

    let (rss, peak) = proc_rss_kb()
        .map(|(r, p)| (Some(r), Some(p)))
        .unwrap_or((None, None));
    let memory = MemoryStats {
        rss_kb: rss,
        peak_rss_kb: peak,
    };

    timings.total_ms = millis(process_start);

    // Stop the sync loop cleanly; this process is about to exit anyway.
    running.service.stop().await;

    Ok(SyncReport {
        user_id: opened.record.user_id.clone(),
        device_id: opened.record.device_id.clone(),
        homeserver: opened.record.homeserver.clone(),
        fully_loaded: outcome.fully_loaded,
        timings,
        memory,
        rooms,
        inbox,
        bridge_state_source: inventory.source.to_string(),
        matrix_account: inventory.matrix.clone(),
        bridges: inventory.bridges.clone(),
        accounts: inventory.accounts.clone(),
        sample,
        warnings,
    })
}

fn tally(rooms: &mut RoomCounts, inbox: &mut InboxCounts, class: &RoomClassification) {
    match class.chat_type {
        ChatType::Dm => rooms.dm += 1,
        ChatType::GroupDm => rooms.group_dm += 1,
        ChatType::Group => rooms.group += 1,
        ChatType::Space => rooms.space += 1,
        ChatType::Unknown => rooms.unknown += 1,
    }
    if class.hidden {
        rooms.hidden += 1;
    } else {
        rooms.visible += 1;
    }
    if class.inbox.archived {
        inbox.archived += 1;
    }
    if class.inbox.raw_archived {
        inbox.raw_archived += 1;
    }
    if class.inbox.low_priority {
        inbox.low_priority += 1;
    }
    if class.inbox.in_archive_view {
        inbox.in_archive_view += 1;
    }
    if class.inbox.pinned {
        inbox.pinned += 1;
    }
    if class.inbox.muted {
        inbox.muted += 1;
    }
    if class.inbox.marked_unread {
        inbox.marked_unread += 1;
    }
    inbox.unread_messages += class.inbox.unread_messages;
    inbox.highlights += class.inbox.highlights;
    if class.inbox.is_unread {
        inbox.unread_rooms += 1;
    }

    if class.chat_type == ChatType::Space {
        return;
    }
    let key = class
        .network
        .clone()
        .unwrap_or_else(|| "(unknown)".to_owned());
    let entry = rooms.by_network.entry(key).or_default();
    entry.rooms += 1;
    if class.in_inbox() {
        entry.inbox += 1;
    }
    match class.chat_type {
        ChatType::Dm => entry.dm += 1,
        ChatType::GroupDm => entry.group_dm += 1,
        ChatType::Group => entry.group += 1,
        _ => {}
    }
    if class.hidden {
        entry.hidden += 1;
    }
    if class.inbox.archived {
        entry.archived += 1;
    }
    if class.inbox.is_unread {
        entry.unread_rooms += 1;
    }
}

pub async fn room_facts(
    client: &Client,
    room: &Room,
    direct_rooms: &HashSet<OwnedRoomId>,
) -> RoomFacts {
    let me = client
        .user_id()
        .map(ToString::to_string)
        .unwrap_or_default();
    let room_id = room.room_id().to_string();
    let name = room
        .name()
        .or_else(|| room.cached_display_name().map(|n| n.to_string()));

    let (bridge, bridge_legacy) = load_bridge_info(room).await;

    let members = room
        .members_no_sync(RoomMemberships::JOIN)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| crate::classify::MemberFacts {
            user_id: m.user_id().to_string(),
            is_self: m.user_id().as_str() == me,
            membership: "join".to_owned(),
        })
        .collect();

    let tag_event = room_account_data(room, "m.tag")
        .await
        .and_then(|v| serde_json::from_value::<TagEventContent>(v).ok());
    let inbox_done = room_account_data(room, crate::inbox::INBOX_DONE_EVENT)
        .await
        .and_then(|v| serde_json::from_value::<InboxDoneContent>(v).ok());
    let marked_unread = room_account_data(room, crate::inbox::MARKED_UNREAD_EVENT)
        .await
        .and_then(|v| serde_json::from_value::<MarkedUnreadContent>(v).ok());
    let mute = room_account_data(room, crate::inbox::MUTE_EVENT)
        .await
        .and_then(|v| serde_json::from_value::<MuteContent>(v).ok());

    let exclude_from_timeline =
        match state_events_content(room, "com.beeper.exclude_from_timeline").await {
            Some(v) => truthy(&v),
            None => room_account_data(room, "com.beeper.exclude_from_timeline")
                .await
                .is_some_and(|v| truthy(&v)),
        };

    let counts = room.unread_notification_counts();
    let unread_messages = room.num_unread_messages();
    let highlights = room.num_unread_mentions().max(counts.highlight_count);

    RoomFacts {
        room_id,
        name,
        bridge,
        bridge_legacy,
        is_space: room.is_space(),
        create_type: room.is_space().then(|| "m.space".to_owned()),
        direct_from_account_data: direct_rooms.contains(room.room_id()),
        joined_members: room.joined_members_count(),
        members,
        tag_event,
        inbox_done,
        marked_unread,
        mute,
        exclude_from_timeline,
        unread_messages,
        highlights,
        is_invite: room.state() == RoomState::Invited,
    }
}

async fn load_bridge_info(room: &Room) -> (Option<crate::classify::BridgeInfo>, bool) {
    for (event_type, legacy) in [("m.bridge", false), ("uk.half-shot.bridge", true)] {
        let events = match room
            .get_state_events(StateEventType::from(event_type))
            .await
        {
            Ok(events) => events,
            Err(e) => {
                debug!(%e, event_type, "get_state_events failed");
                continue;
            }
        };
        for raw in events {
            let Ok(value) = serde_json::to_value(&raw) else {
                continue;
            };
            let Some(content) = value.get("content") else {
                continue;
            };
            if content.get("protocol").is_none() {
                continue;
            }
            if let Ok(info) = serde_json::from_value::<crate::classify::BridgeInfo>(content.clone())
            {
                return (Some(info), legacy);
            }
        }
    }
    (None, false)
}

async fn state_events_content(room: &Room, event_type: &str) -> Option<serde_json::Value> {
    let events = room
        .get_state_events(StateEventType::from(event_type))
        .await
        .ok()?;
    for raw in events {
        if let Ok(value) = serde_json::to_value(&raw)
            && let Some(content) = value.get("content")
        {
            return Some(content.clone());
        }
    }
    None
}

async fn room_account_data(room: &Room, event_type: &str) -> Option<serde_json::Value> {
    let raw = room
        .account_data(RoomAccountDataEventType::from(event_type))
        .await
        .ok()
        .flatten()?;
    let value = serde_json::to_value(&raw).ok()?;
    value.get("content").cloned()
}

fn truthy(v: &serde_json::Value) -> bool {
    v.as_bool().unwrap_or(false)
        || v.get("exclude_from_timeline")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        || v.get("excludeFromTimeline")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        || v.get("enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

pub async fn load_direct_rooms(client: &Client) -> HashSet<OwnedRoomId> {
    let mut out = HashSet::new();
    let raw = match client
        .account()
        .account_data_raw(GlobalAccountDataEventType::Direct)
        .await
    {
        Ok(Some(raw)) => raw,
        _ => return out,
    };
    let Ok(value) = serde_json::to_value(&raw) else {
        return out;
    };
    let Some(content) = value.get("content").and_then(|v| v.as_object()) else {
        return out;
    };
    for rooms in content.values() {
        let Some(list) = rooms.as_array() else {
            continue;
        };
        for id in list {
            if let Some(s) = id.as_str()
                && let Ok(room_id) = RoomId::parse(s)
            {
                out.insert(room_id);
            }
        }
    }
    out
}

/// Account-data-first bridge inventory (needs a live client).
pub async fn load_bridge_inventory_for_client(
    client: &Client,
    record: &SessionRecord,
) -> (BridgeInventory, Vec<String>) {
    let mut warnings = Vec::new();
    if let Ok(Some(raw)) = client
        .account()
        .account_data_raw(GlobalAccountDataEventType::from(BRIDGE_STATE_EVENT))
        .await
        && let Ok(value) = serde_json::to_value(&raw)
        && let Some(content) = value.get("content")
        && let Some(parsed) = parse_bridge_state(content)
    {
        let inv = BridgeInventory::from_content(&parsed, BridgeStateSource::AccountData);
        if !inv.bridges.is_empty() || inv.matrix.is_some() {
            return (inv, warnings);
        }
    }

    match BeeperApi::new(record.api_base()) {
        Ok(api) => match api.whoami(&record.access_token).await {
            Ok(Some(content)) => {
                warnings
                    .push("com.beeper.bridge_state missing; bridge list came from /whoami".into());
                (
                    BridgeInventory::from_content(&content, BridgeStateSource::Whoami),
                    warnings,
                )
            }
            Ok(None) => {
                warnings.push("/whoami returned no bridge data".into());
                (BridgeInventory::default(), warnings)
            }
            Err(e) => {
                warnings.push(format!("/whoami fallback failed: {e}"));
                (BridgeInventory::default(), warnings)
            }
        },
        Err(e) => {
            warnings.push(format!("could not build Beeper API client: {e}"));
            (BridgeInventory::default(), warnings)
        }
    }
}

fn latest_message(room: &Room) -> Option<LatestMessageReport> {
    let LatestEventValue::Remote(event) = room.latest_event() else {
        return None;
    };
    Some(summarize_event(&event))
}

/// Re-fetch a single latest event if it was stored as undecryptable. Uses
/// `GET /rooms/{id}/event/{eventId}`, which matrix-sdk decrypts locally.
async fn refresh_latest_if_utd(client: &Client, sample: &mut SampleRoom) {
    if sample.latest.as_ref().map(|l| l.encryption) != Some("utd") {
        return;
    }
    let Ok(room_id) = RoomId::parse(&sample.room_id) else {
        return;
    };
    let Some(room) = client.get_room(&room_id) else {
        return;
    };
    let LatestEventValue::Remote(event) = room.latest_event() else {
        return;
    };
    let Some(event_id) = event.event_id().map(ToOwned::to_owned) else {
        return;
    };
    match room.event(&event_id, None).await {
        Ok(fresh) => sample.latest = Some(summarize_event(&fresh)),
        Err(e) => debug!(%e, room_id = %room_id, "could not refetch UTD latest event"),
    }
}

fn summarize_event(event: &TimelineEvent) -> LatestMessageReport {
    let (encryption, utd_reason) = match &event.kind {
        TimelineEventKind::Decrypted(_) => ("decrypted", None),
        TimelineEventKind::PlainText { .. } => ("plaintext", None),
        TimelineEventKind::UnableToDecrypt { utd_info, .. } => {
            ("utd", Some(format!("{:?}", utd_info.reason)))
        }
    };

    let event_type = serde_json::to_value(event.kind.raw())
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned));

    let preview = match event.kind.raw().deserialize() {
        Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
            SyncMessageLikeEvent::Original(message),
        ))) => Some(msgtype_preview(&message.content.msgtype)),
        Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
            SyncMessageLikeEvent::Redacted(_),
        ))) => Some("[deleted]".to_owned()),
        Ok(_) => event_type
            .as_deref()
            .map(|ty| format!("[{ty}]"))
            .or_else(|| Some("[event]".to_owned())),
        Err(_) => None,
    }
    .map(|body| preview_body(&body, PREVIEW_CHARS));

    LatestMessageReport {
        timestamp_ms: event.timestamp.map(|t| u64::from(t.0)),
        encryption,
        utd_reason,
        event_type,
        preview,
    }
}

fn msgtype_preview(msgtype: &MessageType) -> String {
    match msgtype {
        MessageType::Text(t) => t.body.clone(),
        MessageType::Emote(t) => format!("* {}", t.body),
        MessageType::Notice(t) => t.body.clone(),
        MessageType::Image(m) => format!("[image] {}", m.body),
        MessageType::File(m) => format!("[file] {}", m.body),
        MessageType::Audio(m) => format!("[audio] {}", m.body),
        MessageType::Video(m) => format!("[video] {}", m.body),
        MessageType::Location(m) => format!("[location] {}", m.body),
        _ => "[non-text message]".to_owned(),
    }
}

fn millis(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

// ---------------------------------------------------------------------------
// Text rendering
// ---------------------------------------------------------------------------

pub fn render_text(report: &SyncReport) -> String {
    use std::fmt::Write;

    let mut out = String::new();
    let _ = writeln!(out, "beeper-lite sync report");
    let _ = writeln!(out, "user:       {}", report.user_id);
    let _ = writeln!(out, "device:     {}", report.device_id);
    let _ = writeln!(out, "homeserver: {}", report.homeserver);
    let _ = writeln!(
        out,
        "loaded:     {}",
        if report.fully_loaded {
            "yes"
        } else {
            "NO (partial)"
        }
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "Timings");
    let _ = writeln!(
        out,
        "  cache ready      {:>8.2} s  ({} rooms already stored)",
        report.timings.cache_ready_ms as f64 / 1000.0,
        report.timings.cached_rooms
    );
    if let Some(ms) = report.timings.first_batch_ms {
        let _ = writeln!(out, "  first batch      {:>8.2} s", ms as f64 / 1000.0);
    }
    if let Some(ms) = report.timings.all_rooms_ms {
        let _ = writeln!(out, "  all rooms        {:>8.2} s", ms as f64 / 1000.0);
    }
    if let Some(ms) = report.timings.metadata_sync_ms {
        let _ = writeln!(out, "  bridge metadata  {:>8.2} s", ms as f64 / 1000.0);
    }
    let _ = writeln!(
        out,
        "  report finished  {:>8.2} s  ({} sync restarts)",
        report.timings.total_ms as f64 / 1000.0,
        report.timings.restarts
    );
    let _ = writeln!(out, "Memory");
    let _ = writeln!(
        out,
        "  RSS              {:>8.1} MB",
        report.memory.rss_kb.unwrap_or(0) as f64 / 1024.0
    );
    let _ = writeln!(
        out,
        "  peak RSS         {:>8.1} MB",
        report.memory.peak_rss_kb.unwrap_or(0) as f64 / 1024.0
    );
    let _ = writeln!(out);

    let r = &report.rooms;
    let _ = writeln!(
        out,
        "Rooms ({} total: {} joined, {} invited, {} left)",
        r.total, r.joined, r.invited, r.left
    );
    let _ = writeln!(
        out,
        "  dm {}  group_dm {}  group {}  space {}  unknown {}",
        r.dm, r.group_dm, r.group, r.space, r.unknown
    );
    let _ = writeln!(out, "  visible {}  hidden {}", r.visible, r.hidden);
    let _ = writeln!(out);
    let _ = writeln!(out, "By network");
    let mut networks: Vec<_> = r.by_network.iter().collect();
    networks.sort_by_key(|(_, n)| std::cmp::Reverse(n.rooms));
    for (network, n) in networks {
        let display = if network == "(unknown)" {
            "(unknown)".to_owned()
        } else {
            crate::bridges::network_display_name(network)
        };
        let _ = writeln!(
            out,
            "  {:<18} {:>4} rooms  {:>4} inbox  {:>4} dm  {:>3} gdm  {:>3} group  {:>3} hidden  {:>3} archived  {:>3} unread",
            display,
            n.rooms,
            n.inbox,
            n.dm,
            n.group_dm,
            n.group,
            n.hidden,
            n.archived,
            n.unread_rooms
        );
    }
    let _ = writeln!(out);

    let i = &report.inbox;
    let _ = writeln!(out, "Inbox");
    let _ = writeln!(
        out,
        "  archived {} (raw {})  low priority {}  archive view {}",
        i.archived, i.raw_archived, i.low_priority, i.in_archive_view
    );
    let _ = writeln!(
        out,
        "  pinned {}  muted {}  marked unread {}  unread rooms {}  messages {}  highlights {}",
        i.pinned, i.muted, i.marked_unread, i.unread_rooms, i.unread_messages, i.highlights
    );
    let _ = writeln!(out);

    let _ = writeln!(
        out,
        "Bridge accounts (source: {})",
        report.bridge_state_source
    );
    if let Some(matrix) = &report.matrix_account {
        let _ = writeln!(
            out,
            "  {} (Matrix account): {}",
            matrix.bridge_id, matrix.state
        );
    }
    for bridge in &report.bridges {
        let _ = writeln!(
            out,
            "  {} [{}]: {} — {} login(s)",
            bridge.network_display, bridge.bridge_id, bridge.state, bridge.login_count
        );
    }
    for account in &report.accounts {
        let label = account
            .display_name
            .clone()
            .or_else(|| account.username.clone())
            .unwrap_or_else(|| "?".to_owned());
        let mut extra = String::new();
        if let Some(action) = &account.user_action {
            let _ = write!(extra, " action={action}");
        }
        if let Some(message) = &account.message {
            let _ = write!(extra, " \"{}\"", preview_body(message, 60));
        }
        let _ = writeln!(
            out,
            "    login {} {} {} ({}){extra}",
            account.login_id, account.network_display, account.state, label
        );
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "Sample inbox rooms (latest message)");
    for (idx, room) in report.sample.iter().enumerate() {
        let name = room.name.clone().unwrap_or_else(|| room.room_id.clone());
        let network = room
            .network_display
            .clone()
            .unwrap_or_else(|| "unknown network".to_owned());
        let mut flags = Vec::new();
        if room.unread_messages > 0 {
            flags.push(format!("unread={}", room.unread_messages));
        }
        if room.marked_unread {
            flags.push("marked-unread".to_owned());
        }
        if room.pinned {
            flags.push("pinned".to_owned());
        }
        if room.muted {
            flags.push("muted".to_owned());
        }
        let flagstr = if flags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", flags.join(", "))
        };
        let _ = writeln!(
            out,
            "  {:>2}. {} ({}/{}){}",
            idx + 1,
            name,
            network,
            room.chat_type.as_str(),
            flagstr
        );
        match &room.latest {
            Some(latest) => {
                let enc = match latest.encryption {
                    "decrypted" => "decrypted".to_owned(),
                    "plaintext" => "plaintext".to_owned(),
                    "utd" => format!(
                        "NOT DECRYPTED ({})",
                        latest.utd_reason.as_deref().unwrap_or("unknown")
                    ),
                    other => other.to_owned(),
                };
                let _ = writeln!(
                    out,
                    "      {} | {}",
                    enc,
                    latest.preview.as_deref().unwrap_or("(no body)")
                );
            }
            None => {
                let _ = writeln!(out, "      (no latest event)");
            }
        }
    }
    if report.sample.is_empty() {
        let _ = writeln!(out, "  (no inbox rooms)");
    }

    if !report.warnings.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Warnings");
        for w in &report.warnings {
            let _ = writeln!(out, "  - {w}");
        }
    }
    out
}

/// Hidden reasons are currently only used in tests/debug output.
pub fn hidden_reason_label(reason: HiddenReason) -> &'static str {
    reason.as_str()
}
