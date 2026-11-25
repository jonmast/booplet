//! The classic `/sync` inbox driver (booplet-8zm).
//!
//! Warm-start seeding, the store reconcile, one-shot sync handling and the
//! long-running sync loop with restart/backoff. READ-ONLY, like the parent
//! module: no mutating Matrix API is named here.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures_util::StreamExt;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::ruma::api::client::filter::FilterDefinition;
use matrix_sdk::ruma::api::client::filter::LazyLoadOptions;
use matrix_sdk::ruma::api::client::sync::sync_events::v3::Filter;
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::ruma::{OwnedRoomId, RoomId, UserId};
use matrix_sdk::sync::SyncResponse;
use matrix_sdk::{Client, Room, RoomState};
use tracing::{debug, info, warn};

use super::avatars::{bridge_avatar, display_name, needs_sender_resolution, room_avatar};
use super::preview::{BackupKey, apply_preview, latest_from_room, preview_needs_fetch};
use super::*;
use crate::bridges::{BRIDGE_STATE_EVENT, BridgeInventory, BridgeStateSource, parse_bridge_state};
use crate::classify::{ChatType, classify};
use crate::config::Config;
use crate::report::room_facts;
use crate::util::{fallback_sender_name, is_displayable_name, now_ms};

pub struct ClassicRoomList {
    client: Client,
    me: String,
    cache: PathBuf,
    known_bridges: Vec<String>,
    direct_rooms: HashSet<OwnedRoomId>,
    model: RoomListModel,
    options: ClassicOptions,
    /// Global profile display names learned from `GET /profile/{user}`, keyed by
    /// user id. The room member state store is always consulted first, so a
    /// later `m.room.member` update still wins.
    sender_profiles: std::sync::Mutex<HashMap<String, String>>,
}

impl ClassicRoomList {
    pub fn new(
        client: Client,
        config: &Config,
        known_bridges: Vec<String>,
        direct_rooms: HashSet<OwnedRoomId>,
    ) -> Self {
        let me = client
            .user_id()
            .map(ToString::to_string)
            .unwrap_or_default();
        Self {
            client,
            me,
            cache: cache_path(config),
            known_bridges,
            direct_rooms,
            model: RoomListModel::new(),
            options: ClassicOptions::default(),
            sender_profiles: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn with_options(mut self, options: ClassicOptions) -> Self {
        self.options = options;
        self
    }

    pub fn model(&self) -> &RoomListModel {
        &self.model
    }

    pub fn known_bridges(&self) -> &[String] {
        &self.known_bridges
    }

    /// Warm start: seed the model from the local row cache (no network, no store
    /// round-trips). Returns `Reset(rows)` when a cache exists.
    pub fn load_cached(&mut self) -> Vec<RoomDiff> {
        let rows = load_cache(&self.cache);
        if rows.is_empty() {
            return Vec::new();
        }
        info!(rows = rows.len(), "inbox rows restored from cache");
        self.model.seed(rows)
    }

    /// Rebuild every row from the local Matrix store (no network). Used at
    /// startup and after bridge/direct account-data changes.
    pub async fn reconcile_store(&mut self) -> Vec<RoomDiff> {
        let rooms: Vec<Room> = self
            .client
            .rooms()
            .into_iter()
            .filter(|room| matches!(room.state(), RoomState::Joined | RoomState::Invited))
            .collect();
        let live: HashSet<String> = rooms
            .iter()
            .map(|room| room.room_id().to_string())
            .collect();
        let mut rows = Vec::with_capacity(rooms.len());
        for chunk in rooms.chunks(8) {
            let futures = chunk.iter().map(|room| self.build_row(room, None));
            rows.extend(futures_util::future::join_all(futures).await);
        }
        let mut diffs = self.model.upsert(rows);
        let stale: Vec<String> = self
            .model
            .snapshot()
            .into_iter()
            .map(|row| row.room_id)
            .filter(|id| !live.contains(id))
            .collect();
        for id in stale {
            if let Some(diff) = self.model.remove(&id) {
                diffs.push(diff);
            }
        }
        // A preview restored from an older cache still has its raw sender id
        // but no display name. Resolve those from member state/profile without
        // refetching history, so a UUID never survives a warm start.
        let mut unresolved = Vec::new();
        for row in self.model.snapshot() {
            if !needs_sender_resolution(&row) {
                continue;
            }
            let Ok(room_id) = RoomId::parse(&row.room_id) else {
                continue;
            };
            let Some(room) = self.client.get_room(&room_id) else {
                continue;
            };
            let mut row = row;
            self.resolve_row_sender(&room, &mut row).await;
            unresolved.push(row);
        }
        if !unresolved.is_empty() {
            diffs.extend(self.model.upsert(unresolved));
        }
        self.persist();
        diffs
    }

    /// One read-only `/sync` request. Warm starts use the stored token, so this
    /// is incremental.
    ///
    /// The events are retained in the event cache before this returns: the sync
    /// token is shared with every other process that opens this store, so a
    /// caller that exits right after syncing must not leave the token ahead of
    /// what the timelines can show (see [`crate::eventcache`]).
    pub async fn sync_once(&mut self) -> Result<SyncOutcome> {
        let response =
            crate::eventcache::sync_once_retaining(&self.client, self.settings()).await?;
        let outcome = self.handle_response(&response).await;
        if !outcome.diffs.is_empty() {
            self.persist();
        }
        Ok(outcome)
    }

    pub fn settings(&self) -> SyncSettings {
        let mut filter = FilterDefinition::default();
        filter.room.timeline.limit = Some(self.options.timeline_limit.into());
        filter.room.state.lazy_load_options = LazyLoadOptions::Enabled {
            include_redundant_members: false,
        };
        // Needed so a room left elsewhere disappears from the inbox.
        filter.room.include_leave = true;
        let settings = SyncSettings::new()
            .timeout(self.options.sync_timeout)
            .ignore_timeout_on_first_sync(true)
            // A test build must not advertise the user as online.
            .set_presence(PresenceState::Offline)
            .filter(Filter::FilterDefinition(filter));
        if self.options.force_initial_sync {
            // Removing the stored token is not enough: the client keeps it in
            // memory after opening the store.
            settings.token(matrix_sdk::config::SyncToken::NoToken)
        } else {
            settings
        }
    }

    /// Rebuild the rooms present in one sync response and diff them in.
    pub async fn handle_response(&mut self, response: &SyncResponse) -> SyncOutcome {
        let mut outcome = SyncOutcome::default();

        // Global account data first: classification needs the current bridge
        // list, and the first sync may deliver it in the same batch.
        for raw in &response.account_data {
            let Ok(value) = serde_json::to_value(raw) else {
                continue;
            };
            let event_type = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(content) = value.get("content") else {
                continue;
            };
            match event_type {
                BRIDGE_STATE_EVENT => {
                    if let Some(parsed) = parse_bridge_state(content) {
                        let inventory =
                            BridgeInventory::from_content(&parsed, BridgeStateSource::AccountData);
                        let ids = inventory.bridge_ids();
                        if ids != self.known_bridges {
                            self.known_bridges = ids;
                            outcome.needs_reconcile = true;
                        }
                        outcome.inventory = Some(inventory);
                    }
                }
                "m.direct" => {
                    if self.merge_direct_rooms(content) {
                        outcome.needs_reconcile = true;
                    }
                }
                _ => {}
            }
        }

        let mut rows = Vec::new();
        for (room_id, update) in &response.rooms.joined {
            let Some(room) = self.client.get_room(room_id) else {
                debug!(%room_id, "sync referenced an unknown room");
                continue;
            };
            rows.push(self.build_row(&room, Some(update)).await);
        }
        for (room_id, _) in &response.rooms.invited {
            if let Some(room) = self.client.get_room(room_id) {
                rows.push(self.build_row(&room, None).await);
            }
        }
        if !rows.is_empty() {
            debug!(
                rooms = rows.len(),
                names = ?rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
                "sync response rooms"
            );
        }
        // Compare before the model merges: `upsert` keeps the old row for a room
        // whose rebuild changed nothing, so an arrival is exactly "the newest
        // real message moved". The caller decides whether this response is live.
        outcome.arrivals = rows
            .iter()
            .filter_map(|row| arrival_from(self.model.get(&row.room_id), row))
            .collect();
        outcome.diffs = self.model.upsert(rows);
        if !outcome.diffs.is_empty() {
            debug!(changes = outcome.diffs.len(), "room list diff from sync");
        }
        for room_id in response.rooms.left.keys() {
            if let Some(diff) = self.model.remove(room_id.as_str()) {
                outcome.diffs.push(diff);
            }
        }
        outcome
    }

    fn merge_direct_rooms(&mut self, content: &serde_json::Value) -> bool {
        let Some(map) = content.as_object() else {
            return false;
        };
        let mut changed = false;
        for rooms in map.values() {
            let Some(list) = rooms.as_array() else {
                continue;
            };
            for id in list {
                let Some(text) = id.as_str() else {
                    continue;
                };
                if let Ok(room_id) = RoomId::parse(text)
                    && self.direct_rooms.insert(room_id)
                {
                    changed = true;
                }
            }
        }
        changed
    }

    /// Fetch a preview for the first screen of inbox rows that genuinely have
    /// no message in their sync window, and retry UTD previews whose keys may
    /// now be available. Read-only history GETs, bounded concurrency, only for
    /// visible (inbox) rows.
    ///
    /// A retry row first asks the key backup for its exact Megolm session
    /// (`GET /room_keys/keys/{room}/{session}`). If the backup does not have it,
    /// the row is marked `preview_key_missing` so later starts do not refetch
    /// history forever; an incoming room key clears that flag (see
    /// [`Self::retry_utd_previews`]).
    pub async fn prefetch_previews(&mut self, max: usize) -> Vec<RoomDiff> {
        let candidates: Vec<RoomRow> = self
            .model
            .snapshot()
            .into_iter()
            .filter(|row| row.in_inbox() && preview_needs_fetch(row))
            .take(max)
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        let concurrency = self.options.preview_concurrency.max(1);
        let mut updated = Vec::new();
        for chunk in candidates.chunks(concurrency) {
            let this: &ClassicRoomList = self;
            let futures = chunk.iter().map(|row| async move {
                let retry = row.preview_checked && row.preview_utd;
                let mut backup_missing = false;
                if retry && let Some(session_id) = row.preview_session_id.as_deref() {
                    match this.download_backup_key(&row.room_id, session_id).await {
                        BackupKey::Downloaded => {
                            debug!(room_id = %row.room_id, "room key pulled from the backup");
                        }
                        BackupKey::NotInBackup => backup_missing = true,
                        BackupKey::Error => {}
                    }
                }
                let preview = this.history_preview(&row.room_id).await;
                (row.clone(), preview, backup_missing)
            });
            let previews = futures_util::future::join_all(futures).await;
            for (mut row, preview, backup_missing) in previews {
                let retry = row.preview_checked && row.preview_utd;
                row.preview_checked = true;
                if let Some(preview) = preview {
                    apply_preview(&mut row, &preview);
                }
                // Rows restored from a v3 cache have an id but no display name;
                // resolve it once even when history did not change the preview.
                if let Ok(room_id) = RoomId::parse(&row.room_id)
                    && let Some(room) = self.client.get_room(&room_id)
                {
                    self.resolve_row_sender(&room, &mut row).await;
                }
                // The retry pass has done everything it can: asked the backup
                // for the exact session and refetched history. If the message is
                // still UTD, do not repeat this on every start. An incoming room
                // key clears the flag (retry_utd_previews).
                if retry && row.preview_utd {
                    row.preview_key_missing = true;
                }
                let _ = backup_missing;
                updated.push(row);
            }
        }
        let diffs = self.model.upsert(updated);
        if !diffs.is_empty() {
            info!(rows = diffs.len(), "inbox previews filled from history");
            self.persist();
        }
        diffs
    }

    /// A room key arrived (from the backup or from another own device such as
    /// Fractal). Re-derive previews for the affected rooms, including rows that
    /// were marked `preview_key_missing` before the key existed.
    async fn retry_utd_previews(&mut self, rooms: &[OwnedRoomId]) -> Vec<RoomDiff> {
        if rooms.is_empty() {
            return Vec::new();
        }
        let wanted: HashSet<&str> = rooms.iter().map(AsRef::as_ref).collect();
        let mut candidates: Vec<RoomRow> = self
            .model
            .snapshot()
            .into_iter()
            .filter(|row| {
                row.preview_utd && row.in_inbox() && wanted.contains(row.room_id.as_str())
            })
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        for row in &mut candidates {
            row.preview_key_missing = false;
        }
        let concurrency = self.options.preview_concurrency.max(1);
        let mut updated = Vec::new();
        for chunk in candidates.chunks(concurrency) {
            let this: &ClassicRoomList = self;
            let futures = chunk.iter().map(|row| async move {
                let preview = this.history_preview(&row.room_id).await;
                (row.clone(), preview)
            });
            let previews = futures_util::future::join_all(futures).await;
            for (mut row, preview) in previews {
                if let Some(preview) = preview {
                    apply_preview(&mut row, &preview);
                }
                row.preview_checked = true;
                if let Ok(room_id) = RoomId::parse(&row.room_id)
                    && let Some(room) = self.client.get_room(&room_id)
                {
                    self.resolve_row_sender(&room, &mut row).await;
                }
                updated.push(row);
            }
        }
        let diffs = self.model.upsert(updated);
        if !diffs.is_empty() {
            info!(
                rows = diffs.len(),
                "UTD previews retried after room keys arrived"
            );
            self.persist();
        }
        diffs
    }

    /// Ask the key backup for one Megolm session. Read-only (`GET
    /// /room_keys/keys/{room}/{session}`); importing the key mutates only the
    /// local crypto store, which is the same thing a timeline decryption does.
    async fn download_backup_key(&self, room_id: &str, session_id: &str) -> BackupKey {
        let backups = self.client.encryption().backups();
        if backups.state() != matrix_sdk::encryption::backups::BackupState::Enabled {
            return BackupKey::Error;
        }
        let Ok(room_id) = RoomId::parse(room_id) else {
            return BackupKey::Error;
        };
        match backups.download_room_key(&room_id, session_id).await {
            Ok(true) => BackupKey::Downloaded,
            Ok(false) => BackupKey::Error,
            Err(e) => {
                if e.client_api_error_kind()
                    == Some(&matrix_sdk::ruma::api::error::ErrorKind::NotFound)
                {
                    BackupKey::NotInBackup
                } else {
                    debug!(%e, "could not download a room key from the backup");
                    BackupKey::Error
                }
            }
        }
    }

    /// Long-running classic sync with restart/backoff. The token is persisted by
    /// matrix-sdk, so a restart resumes incrementally.
    pub async fn run<F>(mut self, mut emit: F)
    where
        F: FnMut(RoomListEvent) + Send,
    {
        // Subscribing the event cache is what makes this stream's events
        // durable: it retains them per room (~60 MB on a 245-room account) and
        // feeds every room's live timeline. The app subscribes before starting
        // this loop; doing it here too keeps any other caller of `run` correct.
        let _ = self.client.event_cache().subscribe();
        let mut backoff = Duration::from_secs(1);
        let mut first_batch = true;
        let mut last_warning: Option<Instant> = None;
        // Keys imported while the process runs: backup download or a forward
        // from another verified own device.
        let mut key_stream = self.client.encryption().room_keys_received_stream().await;

        loop {
            let settings = self.settings();
            // A stream generation starts with catch-up: everything in its first
            // response was sent while this process was not listening (cold
            // start, warm start after the app was closed, a reconnect after a
            // network drop or a server error), so it is not a new message and
            // must never notify. `arrivals_from` is the local time we went live;
            // a later response whose arrival is older than that is backlog the
            // server split across several responses.
            let mut baseline = true;
            let mut live_since_ms = 0;
            // Clone the client (Arc) so the stream's borrow does not block the
            // mutable row-list updates inside the loop.
            let client = self.client.clone();
            let mut stream = Box::pin(client.sync_stream(settings).await);
            let mut progressed = false;
            loop {
                // Room keys can arrive from the key backup or from another
                // verified own device (secret forwarding / m.room_key_request)
                // while /sync long-polls. Retry the affected UTD previews as
                // soon as they land instead of waiting for the next sync.
                let key_next = async {
                    match key_stream.as_mut() {
                        Some(keys) => keys.next().await,
                        None => {
                            futures_util::future::pending::<()>().await;
                            None
                        }
                    }
                };
                tokio::select! {
                    result = stream.next() => match result {
                        Some(Ok(response)) => {
                            progressed = true;
                            backoff = Duration::from_secs(1);
                            let outcome = self.handle_response(&response).await;
                            let catch_up = baseline;
                            if baseline {
                                baseline = false;
                                live_since_ms = now_ms();
                            }
                            if outcome.needs_reconcile {
                                let mut diffs = self.reconcile_store().await;
                                if !diffs.is_empty() {
                                    self.persist();
                                    emit(RoomListEvent::Diffs(std::mem::take(&mut diffs)));
                                }
                            }
                            if !outcome.diffs.is_empty() {
                                self.persist();
                                emit(RoomListEvent::Diffs(outcome.diffs));
                            }
                            if let Some(inventory) = outcome.inventory {
                                emit(RoomListEvent::Accounts(inventory));
                            }
                            // Arrivals last: the row each one names is already in
                            // the UI, so a click has somewhere to go.
                            let arrivals = live_arrivals(
                                outcome.arrivals,
                                catch_up,
                                live_since_ms,
                            );
                            if !arrivals.is_empty() {
                                emit(RoomListEvent::Arrived(arrivals));
                            }
                            if first_batch {
                                first_batch = false;
                                self.fill_previews(&mut emit).await;
                            }
                        }
                        Some(Err(e)) => {
                            let suppressed = last_warning.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
                            if !suppressed {
                                warn!(%e, "classic /sync error; retrying with backoff");
                                emit(RoomListEvent::Warning(format!(
                                    "sync error ({e}); retrying in {}s",
                                    backoff.as_secs()
                                )));
                                last_warning = Some(Instant::now());
                            }
                            break;
                        }
                        None => break,
                    },
                    keys = key_next => {
                        let Some(Ok(keys)) = keys else {
                            // The import stream ended or lagged; keep syncing.
                            if keys.is_none() {
                                key_stream = None;
                            }
                            continue;
                        };
                        let mut rooms: Vec<OwnedRoomId> =
                            keys.into_iter().map(|key| key.room_id).collect();
                        rooms.sort();
                        rooms.dedup();
                        if !rooms.is_empty() {
                            let diffs = self.retry_utd_previews(&rooms).await;
                            if !diffs.is_empty() {
                                emit(RoomListEvent::Diffs(diffs));
                            }
                        }
                    }
                }
            }
            if !progressed {
                debug!("classic sync stream ended without a response; restarting");
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }

    /// Fill previews for inbox rows that have no message in their sync window.
    ///
    /// Runs after the first sync batch: the first screen is fetched immediately,
    /// then the rest in small batches with bounded concurrency. Progress is
    /// persisted (`preview_checked`), so this only happens once per room; later
    /// starts cost no history requests. Doing it before the long-running sync
    /// loop keeps `/sync` long-polls from being cancelled mid-request.
    async fn fill_previews<F>(&mut self, emit: &mut F)
    where
        F: FnMut(RoomListEvent),
    {
        let first = self.prefetch_previews(self.options.preview_rows).await;
        if !first.is_empty() {
            emit(RoomListEvent::Diffs(first));
        }
        loop {
            let diffs = self.prefetch_previews(16).await;
            if diffs.is_empty() {
                break;
            }
            emit(RoomListEvent::Diffs(diffs));
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    fn persist(&self) {
        if let Err(e) = save_cache(&self.cache, &self.model.snapshot()) {
            debug!(%e, "could not persist the inbox row cache");
        }
    }

    /// Fill `preview_sender` with a display name for a row, in Beeper's order:
    /// the room member in the state store, the `m.room.member` state event
    /// fetched on demand, Beeper's per-message profile, the global profile,
    /// then a neutral fallback. Never a raw id or UUID.
    async fn resolve_row_sender(&self, room: &Room, row: &mut RoomRow) {
        row.preview_sender = None;
        // DMs show the body alone; own messages use the `You:` prefix.
        if row.preview_own || row.chat_type == ChatType::Dm {
            return;
        }
        let Some(sender_id) = row.preview_sender_id.clone() else {
            return;
        };
        let name = self
            .resolve_sender_name(room, &sender_id, row.preview_sender_profile.as_deref())
            .await;
        row.preview_sender = Some(name);
    }

    async fn resolve_sender_name(
        &self,
        room: &Room,
        sender_id: &str,
        per_message: Option<&str>,
    ) -> String {
        if sender_id == self.me {
            return "You".to_owned();
        }
        let Ok(user_id) = UserId::parse(sender_id) else {
            return fallback_sender_name(sender_id);
        };

        // 1. The room member already in the state store (classic sync with
        //    lazy-loaded members usually has the timeline senders).
        let mut member = room
            .get_member_no_sync(&user_id)
            .await
            .ok()
            .flatten()
            .and_then(|member| member.display_name().map(str::to_owned));
        if member
            .as_deref()
            .is_none_or(|name| !is_displayable_name(name))
        {
            // 2. Fetch just this member's state event (read-only GET
            //    /rooms/{id}/state/m.room.member/{user}) when lazy loading left
            //    it out of the store. The state store cannot be populated from
            //    this response, so remember the result in this process.
            member = self
                .fetch_member_displayname(room, &user_id)
                .await
                .or(member);
        }
        if let Some(name) = member
            .as_deref()
            .map(str::trim)
            .filter(|name| is_displayable_name(name))
        {
            return name.to_owned();
        }

        // 3. Beeper bridgev2 per-message profile on the preview event.
        if let Some(name) = per_message
            .map(str::trim)
            .filter(|name| is_displayable_name(name))
        {
            return name.to_owned();
        }

        // 4. Global profile, cached for the process lifetime.
        if let Some(name) = self.sender_profiles.lock().unwrap().get(sender_id).cloned() {
            return name;
        }
        if let Some(name) = self.fetch_global_displayname(&user_id).await {
            self.sender_profiles
                .lock()
                .unwrap()
                .insert(sender_id.to_owned(), name.clone());
            return name;
        }

        // 5. Neutral fallback. A ghost/uuid localpart becomes `Someone`.
        pick_sender_name(sender_id, None, None, None)
    }

    /// Read-only `GET /rooms/{id}/state/m.room.member/{user}`.
    async fn fetch_member_displayname(&self, room: &Room, user_id: &UserId) -> Option<String> {
        use matrix_sdk::ruma::api::client::state::get_state_event_for_key;
        use matrix_sdk::ruma::events::StateEventType;

        let request = get_state_event_for_key::v3::Request::new(
            room.room_id().to_owned(),
            StateEventType::RoomMember,
            user_id.to_string(),
        );
        match self.client.send(request).await {
            Ok(response) => {
                serde_json::from_str::<serde_json::Value>(response.event_or_content.get())
                    .ok()
                    .and_then(|content| {
                        content
                            .get("displayname")
                            .and_then(|name| name.as_str())
                            .map(str::to_owned)
                    })
            }
            Err(e) => {
                debug!(%e, room_id = %room.room_id(), "member state for preview sender unavailable");
                None
            }
        }
    }

    /// Read-only `GET /profile/{user}`.
    async fn fetch_global_displayname(&self, user_id: &UserId) -> Option<String> {
        match self.client.account().fetch_user_profile_of(user_id).await {
            Ok(profile) => profile
                .data
                .get("displayname")
                .and_then(|name| name.as_str())
                .map(str::trim)
                .filter(|name| is_displayable_name(name))
                .map(str::to_owned),
            Err(e) => {
                debug!(%e, %user_id, "global profile for preview sender unavailable");
                None
            }
        }
    }

    async fn history_preview(&self, room_id: &str) -> Option<MessagePreview> {
        let room_id = RoomId::parse(room_id).ok()?;
        let room = self.client.get_room(&room_id)?;
        let mut options = matrix_sdk::room::MessagesOptions::backward();
        options.limit = 40u32.into();
        let messages = match room.messages(options).await {
            Ok(messages) => messages,
            Err(e) => {
                debug!(%e, %room_id, "could not fetch inbox preview history");
                return None;
            }
        };
        preview_from_events(&messages.chunk, &self.me)
    }

    async fn build_row(
        &self,
        room: &Room,
        update: Option<&matrix_sdk::sync::JoinedRoomUpdate>,
    ) -> RoomRow {
        let now = now_ms();
        let facts = room_facts(&self.client, room, &self.direct_rooms).await;
        let class = classify(&facts, &self.known_bridges, now);
        let caps = crate::features::room_capabilities(room).await;
        let name = display_name(&facts, room);
        // Beeper can send an encrypted avatar (`avatar_file`) instead of a
        // plain `avatar_url`; the encrypted one wins when both are present
        // because the plain URI then needs the file's key to decode.
        let avatar = match bridge_avatar(&facts) {
            Some(pick) => Some(pick),
            None => room_avatar(room).await,
        };
        let (avatar_url, avatar_file) = match avatar {
            Some(pick) => (Some(pick.mxc), pick.file),
            None => (None, None),
        };

        let preview = match update {
            Some(update) => preview_from_events(&update.timeline.events, &self.me)
                .or_else(|| latest_from_room(room, &self.me)),
            None => latest_from_room(room, &self.me),
        };
        // Only a real message moves a chat. The sync batch also carries state,
        // membership, receipts, reactions and edits; none of those may bump the
        // inbox row (Beeper ordering).
        let message_ts = update
            .map(|u| newest_message_ts(&u.timeline.events))
            .unwrap_or(0);
        let ts_ms = message_ts.max(preview.as_ref().and_then(|p| p.sort_ts_ms).unwrap_or(0));

        let mut row = RoomRow {
            room_id: facts.room_id.clone(),
            name,
            network: class.network.clone(),
            network_display: class.network_display.clone(),
            avatar_url,
            avatar_file,
            chat_type: class.chat_type,
            is_space: class.chat_type == ChatType::Space,
            hidden: class.hidden,
            members: facts.joined_members.max(1) as u32,
            member_names: facts
                .members
                .iter()
                .filter(|member| !member.is_self)
                .filter_map(|member| member.display_name.clone())
                .filter(|name| !name.trim().is_empty())
                .take(5)
                .collect(),
            ts_ms,
            preview: None,
            preview_sender: None,
            preview_sender_id: None,
            preview_sender_profile: None,
            preview_own: false,
            preview_utd: false,
            preview_session_id: None,
            preview_key_missing: false,
            preview_deleted: false,
            preview_decrypted: false,
            preview_ts_ms: None,
            preview_checked: false,
            unread_messages: class.inbox.unread_messages.min(u32::MAX as u64) as u32,
            highlights: class.inbox.highlights.min(u32::MAX as u64) as u32,
            marked_unread: class.inbox.marked_unread,
            pinned: class.inbox.pinned,
            pin_order: class.inbox.pin_order,
            muted: class.inbox.muted,
            archived: class.inbox.archived,
            low_priority: class.inbox.low_priority,
            caps,
        };
        if let Some(preview) = preview {
            apply_preview(&mut row, &preview);
        }
        self.resolve_row_sender(room, &mut row).await;
        row
    }
}
