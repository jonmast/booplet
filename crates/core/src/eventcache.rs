//! Durable `/sync` and event-cache seeding, shared by the app and the CLI.
//!
//! Two invariants live here.
//!
//! **1. A `/sync` that advances the persisted token must also retain its events.**
//! Classic `/sync` moves the sync token stored in the Matrix store. The token is
//! shared with every process that opens this store (the app and any `booplet`
//! diagnostic command), while the events themselves only reach a timeline
//! through matrix-sdk's **event cache**. A process that syncs and exits before
//! the event cache's background room-updates task has handled the response
//! leaves the store *ahead of its own event cache*: the next process starts
//! after those events, and because a live timeline can only paginate backwards,
//! the newest messages are missing from the chat until the cache is rebuilt.
//! [`sync_once_retaining`] subscribes the event cache and waits until every
//! room's events from the response are durably readable before returning, so a
//! `booplet` run can never eat an app's messages.
//!
//! **2. Back-pagination needs a token before it can start.** matrix-sdk starts a
//! live timeline from the event cache and, for a room with no cached events,
//! waits `DEFAULT_WAIT_FOR_TOKEN_DURATION` (3 s) for a `prev_batch` token from a
//! sync that a quiet room never sends before paginating from the end anyway.
//! [`seed_pagination`] supplies that token up front from one tiny read-only
//! `/messages` request, so the first page arrives in one round-trip.
//!
//! PURELY READ-ONLY: `/sync` (with `set_presence=offline` where the caller sets
//! it), `GET /rooms/{id}/messages` and local event-cache writes only. Nothing
//! here sends a message, receipt, typing notification or account-data write.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use matrix_sdk::config::SyncSettings;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, UInt};
use matrix_sdk::sync::SyncResponse;
use matrix_sdk::{Client, Room};
use matrix_sdk_base::sync::{JoinedRoomUpdate, RoomUpdates, Timeline};
use tracing::{debug, info, warn};

/// Events requested when seeding an empty room cache from its history.
pub const SEED_EVENTS: u32 = 30;

/// How long [`retain_events`] waits for the event cache's background task to
/// handle a sync response. The task normally finishes in milliseconds; the
/// bound only exists so a `booplet` command can never hang.
pub const RETAIN_TIMEOUT: Duration = Duration::from_secs(20);

/// How many events of one room the event cache holds after a retaining sync.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    /// Rooms whose `/sync` timeline had at least one event.
    pub rooms: usize,
    /// Of those, rooms whose events are readable from the event cache now.
    pub retained: usize,
    /// Rooms whose events did not reach the cache before the deadline.
    pub missing: usize,
}

impl Retention {
    /// Did every room's events land in the event cache?
    pub fn complete(&self) -> bool {
        self.missing == 0
    }
}

/// Sync once and make sure the events are durably in the event cache before
/// returning, so the advanced sync token never points past messages this store
/// cannot show.
///
/// Subscribing is idempotent; a long-running client (the app) has already done
/// it and only pays the (short) retention wait.
pub async fn sync_once_retaining(client: &Client, settings: SyncSettings) -> Result<SyncResponse> {
    client
        .event_cache()
        .subscribe()
        .context("subscribing the event cache before syncing")?;
    let response = client
        .sync_once(settings)
        .await
        .context("classic /sync failed")?;
    let retention = retain_events(client, &response).await;
    if !retention.complete() {
        warn!(
            rooms = retention.rooms,
            missing = retention.missing,
            "event cache did not retain every synced room"
        );
    }
    // Visible by default in the CLI (`booplet_core=info`) and greppable by
    // scripts that guard the "a diagnostic run must not eat sync batches"
    // invariant.
    info!(
        rooms = retention.rooms,
        retained = retention.retained,
        missing = retention.missing,
        "sync events retained in the event cache"
    );
    Ok(response)
}

/// Wait until the event cache holds at least one event of every room the
/// response carried a timeline for.
///
/// One event per room is enough: it proves the response's room update reached
/// the cache (which applies a room's timeline in one go). Rooms whose events
/// were already in the cache satisfy it immediately, and an empty timeline
/// needs nothing.
pub async fn retain_events(client: &Client, response: &SyncResponse) -> Retention {
    // `matrix_sdk::sync::SyncResponse` holds the SDK's processed rooms, whose
    // timeline events are already `TimelineEvent`s (decrypted where possible).
    let wanted: Vec<(OwnedRoomId, Vec<OwnedEventId>)> = response
        .rooms
        .joined
        .iter()
        .filter_map(|(room_id, room)| {
            let ids: Vec<OwnedEventId> = room
                .timeline
                .events
                .iter()
                .filter_map(|event| event.event_id().map(ToOwned::to_owned))
                .collect();
            (!ids.is_empty()).then(|| (room_id.clone(), ids))
        })
        .collect();

    let mut retention = Retention {
        rooms: wanted.len(),
        ..Default::default()
    };
    if wanted.is_empty() {
        return retention;
    }

    let mut pending: Vec<(OwnedRoomId, Vec<OwnedEventId>)> = Vec::with_capacity(wanted.len());
    for (room_id, ids) in wanted {
        let retained = room_has_any_event(client, &room_id, &ids).await;
        if retained {
            retention.retained += 1;
        } else {
            pending.push((room_id, ids));
        }
    }

    let deadline = Instant::now() + RETAIN_TIMEOUT;
    while !pending.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let mut still_pending = Vec::with_capacity(pending.len());
        for (room_id, ids) in pending {
            if room_has_any_event(client, &room_id, &ids).await {
                retention.retained += 1;
            } else {
                still_pending.push((room_id, ids));
            }
        }
        pending = still_pending;
    }
    retention.missing = pending.len();
    retention
}

async fn room_has_any_event(client: &Client, room_id: &OwnedRoomId, ids: &[OwnedEventId]) -> bool {
    let Ok((cache, _handle)) = client.event_cache().room(room_id).await else {
        return false;
    };
    for id in ids {
        match cache.find_event(id).await {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    false
}

/// Fill a room's empty event cache from the end of its history, in one
/// round-trip: the newest page's events plus the token for the history before
/// it.
///
/// matrix-sdk starts a live timeline from the event cache; for a room with no
/// cached events it waits `DEFAULT_WAIT_FOR_TOKEN_DURATION` (3 s) for a
/// `prev_batch` from a sync that a quiet room never sends before paginating
/// from the end anyway. Seeding the page up front removes that wait *and* the
/// first pagination request: the timeline is built with the newest messages
/// already in it.
///
/// Returns `false` without touching anything when the room already has cached
/// events or cannot be read.
///
/// The events go through matrix-sdk's own room-update handling (the same path a
/// sync takes) as an empty `limited` timeline's counterpart: a gap with the
/// page's `end` token followed by the page's events. `/messages` already returns
/// decrypted `TimelineEvent`s, so encrypted rooms are handled exactly as a
/// back-pagination would handle them.
pub async fn seed_from_history(client: &Client, room: &Room) -> Result<bool> {
    client
        .event_cache()
        .subscribe()
        .context("subscribing the event cache before seeding the room")?;
    let room_id = room.room_id();
    let (cache, _handle) = client
        .event_cache()
        .room(room_id)
        .await
        .context("opening the room's event cache")?;
    if cache
        .events()
        .await
        .map(|events| !events.is_empty())
        .unwrap_or(false)
    {
        // The cache already has a timeline (and therefore a pagination token).
        return Ok(false);
    }

    let mut options = MessagesOptions::backward();
    options.limit = UInt::from(SEED_EVENTS);
    let page = room
        .messages(options)
        .await
        .context("fetching the room's newest history page")?;
    if page.chunk.is_empty() {
        return Ok(false);
    }
    let seeded = page.chunk.len();
    // `/messages?dir=b` returns the chunk **newest first**, while a sync
    // timeline (and therefore the event cache's linked chunk) is oldest first.
    // Feeding the page through unreversed showed a seeded room upside down:
    // newer timestamps above older ones, with the true newest rows scrolled off
    // the top. matrix-sdk's own back-pagination reverses its `/messages` page
    // for the same reason.
    let mut events = page.chunk;
    events.reverse();

    let mut joined = JoinedRoomUpdate::default();
    joined.timeline = Timeline {
        // `limited` keeps the `prev_batch` (older history) instead of dropping
        // it, exactly what a limited sync delivers for a busy room.
        limited: true,
        prev_batch: page.end,
        events,
    };
    let mut updates = RoomUpdates::default();
    updates.joined.insert(room_id.to_owned(), joined);
    match client.event_cache().handle_room_updates(updates).await {
        Ok(()) => {
            debug!(room_id = %room_id, seeded, "event cache seeded from history");
            Ok(true)
        }
        // `handle_room_updates` is a thin, public passthrough to matrix-sdk's
        // own sync handling (upstream marks it `doc(hidden)`); if a future
        // matrix-sdk removes it, opening a chat falls back to the 3 s token
        // wait instead of failing.
        Err(e) => {
            debug!(%e, "could not seed the room's event cache");
            Ok(false)
        }
    }
}
