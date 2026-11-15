//! Live backend: `beeper-lite-core` + matrix-sdk-ui on a tokio thread, with
//! every cross-thread value kept as plain data (see `proto`).
//!
//! READ-ONLY: this module never sends messages, receipts/read markers, typing,
//! reactions, edits, redactions or account-data writes. `send` is present only
//! because the UI trait has it; it produces a failed local echo and the composer
//! is disabled unless the (OFF by default) `live-send` feature is enabled.
//!
//! Avatars and image thumbnails are fetched through matrix-sdk's media cache,
//! decoded on the UI thread, and held in a bounded in-memory texture cache.

pub mod auth;
pub mod proto;
pub mod rooms;
#[cfg(feature = "live-send")]
pub mod send;
pub mod timeline;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use beeper_lite_core::bridges::{BridgeInventory, BridgeStateSource};
use beeper_lite_core::matrix::build_client;
use beeper_lite_core::roomlist::ClassicRoomList;
use beeper_lite_core::{Config, SessionRecord, session};
use matrix_sdk::Client;
use tokio::runtime::{Builder, Runtime};
use tracing::warn;

use crate::backend::Backend;
use crate::model::*;
use proto::BackendEvent;
use timeline::{LiveTimeline, MediaSpec};

/// Shared with the auth flow, the sync task, the room-list task and every open
/// timeline. Deliberately `Send + Sync`.
pub struct Shared {
    pub config: Config,
    pub tx: Sender<BackendEvent>,
    pub rt: Runtime,
    pub state: Mutex<LiveState>,
    pub media: Mutex<MediaRegistry>,
    pub inflight: Mutex<HashSet<String>>,
    /// Per-room compose capabilities from `com.beeper.room_features`, filled by
    /// the inbox adapter as rows arrive.
    pub caps: Mutex<HashMap<String, crate::backend::ChatCaps>>,
    /// The one open room timeline and its outgoing-message registry. Both are
    /// empty in read-only builds (the module does not exist there).
    #[cfg(feature = "live-send")]
    pub active: Mutex<Option<send::ActiveTimeline>>,
    #[cfg(feature = "live-send")]
    pub outgoing: Mutex<send::Outgoing>,
}

#[derive(Default)]
pub struct LiveState {
    pub client: Option<Client>,
    pub record: Option<SessionRecord>,
    pub known_bridges: Vec<String>,
    pub accounts: Vec<AccountData>,
    pub direct_rooms: HashSet<matrix_sdk::ruma::OwnedRoomId>,
    pub started: bool,
    pub account_name: String,
}

/// Media pipeline diagnostics.
///
/// The app installs no `tracing` subscriber, so `tracing::debug!` never reaches
/// the terminal. Media rendering is hard to inspect from the UI alone (a failed
/// fetch, a failed decode and a failed texture upload all end up as the same
/// placeholder), so this prints one line per stage when `BEEPER_MEDIA_TRACE=1`.
pub fn media_trace(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("BEEPER_MEDIA_TRACE").is_some() {
        eprintln!("[media] {args}");
    }
}

/// `JPEG`/`PNG`/`GIF`/`WEBP`/`HEIC`/`other` from the first bytes, for logs.
pub fn sniff_image(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => "jpeg",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        [0, 0, 0, _, b'f', b't', b'y', b'p', ..] => "heif",
        [] => "empty",
        _ => "unknown",
    }
}

#[derive(Default)]
pub struct MediaRegistry {
    specs: HashMap<String, MediaSpec>,
}

impl MediaRegistry {
    pub fn register(&mut self, id: String, spec: MediaSpec) {
        // Only the open room's media is ever live at once; a small ceiling keeps
        // the registry from growing for the life of the process.
        if self.specs.len() > 1024 {
            self.specs.clear();
        }
        self.specs.insert(id, spec);
    }

    pub fn get(&self, id: &str) -> Option<&MediaSpec> {
        self.specs.get(id)
    }
}

pub struct MatrixBackend {
    shared: Arc<Shared>,
    events: RefCell<Option<Receiver<BackendEvent>>>,
    auth: std::sync::Arc<auth::AuthFlow>,
    account_name: String,
    live: bool,
}

impl MatrixBackend {
    /// Start the live backend. Session restoration runs in the background; the
    /// UI gets `NeedsLogin` or `SessionReady` on the event channel.
    pub fn start() -> Result<Rc<Self>> {
        Self::start_inner(None)
    }

    /// Used when the environment itself is broken: the onboarding screen is
    /// still shown, carrying the error text.
    pub fn failed(message: String) -> Rc<Self> {
        Self::start_inner(Some(message))
            .unwrap_or_else(|e| panic!("could not construct the fallback backend: {e}"))
    }

    fn start_inner(error: Option<String>) -> Result<Rc<Self>> {
        // A live-send build can write to the real account; say so wherever the
        // desktop reports the running program. `application-name` is not a
        // GApplication property (setting it by name panicked), so use GLib's
        // typed setter. No window exists yet at this point — the backend is
        // built before the window in `ui::build` — and the UI already renders
        // `Backend::live_badge`, so the window title is left alone. Read-only
        // builds keep the plain application name.
        #[cfg(feature = "live-send")]
        gtk::glib::set_application_name("beeper-lite · live send");
        let config = Config::from_env().unwrap_or_else(|_| Config {
            data_dir: std::env::temp_dir().join("beeper-lite"),
            domain: beeper_lite_core::config::DEFAULT_DOMAIN.to_owned(),
        });
        let (tx, rx) = channel();
        let rt = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("beeper-lite-sync")
            .enable_all()
            .build()
            .context("building the tokio runtime")?;
        let shared = Arc::new(Shared {
            config,
            tx,
            rt,
            state: Mutex::new(LiveState::default()),
            media: Mutex::new(MediaRegistry::default()),
            inflight: Mutex::new(HashSet::new()),
            caps: Mutex::new(HashMap::new()),
            #[cfg(feature = "live-send")]
            active: Mutex::new(None),
            #[cfg(feature = "live-send")]
            outgoing: Mutex::new(send::Outgoing::default()),
        });
        let auth = auth::AuthFlow::new(shared.clone());

        let backend = Rc::new(MatrixBackend {
            shared: shared.clone(),
            events: RefCell::new(Some(rx)),
            auth,
            account_name: String::new(),
            live: true,
        });

        if let Some(message) = error {
            let _ = shared.tx.send(BackendEvent::NeedsLogin {
                message: Some(message),
            });
        } else {
            let sh = shared.clone();
            shared.rt.spawn(async move {
                restore(sh).await;
            });
        }
        Ok(backend)
    }
}

async fn restore(shared: Arc<Shared>) {
    crate::util::trace("restore start");
    let config = shared.config.clone();
    let loaded = match session::load(&config).await {
        Ok(v) => v,
        Err(e) => {
            let _ = shared.tx.send(BackendEvent::NeedsLogin {
                message: Some(format!("could not read the stored session: {e}")),
            });
            return;
        }
    };
    crate::util::trace("session record loaded");
    let Some(record) = loaded else {
        let _ = shared.tx.send(BackendEvent::NeedsLogin { message: None });
        return;
    };

    match build_client(&config, &record).await {
        Ok(client) => {
            crate::util::trace("matrix client built");
            begin_session(shared, record, client).await;
        }
        Err(e) => {
            let _ = shared.tx.send(BackendEvent::NeedsLogin {
                message: Some(format!("stored session could not be opened: {e}")),
            });
        }
    }
}

/// Publish the account, paint the cached inbox and start classic `/sync`.
///
/// Warm start order matters: the row cache is painted immediately after the
/// session is ready (no network, no store round-trips), then the store is
/// reconciled and the long-running sync loop takes over. Beeper's Simplified
/// Sliding Sync only exposes ~12 shell rooms, so this always uses classic sync.
pub async fn begin_session(shared: Arc<Shared>, record: SessionRecord, client: Client) {
    // Timelines read from matrix-sdk's event cache. It must be subscribed
    // before classic /sync starts, otherwise sync events are never retained and
    // every open room builds an empty Timeline.
    if let Err(e) = client.event_cache().subscribe() {
        warn!(%e, "could not subscribe the event cache");
    }
    // Read the cached account data only: on a warm start this is a single
    // store read, and waiting for a /whoami network round-trip here would
    // directly delay the first inbox paint.
    let inventory =
        match tokio::time::timeout(Duration::from_secs(2), load_cached_inventory(&client)).await {
            Ok(inventory) => inventory,
            Err(_) => {
                warn!("bridge inventory lookup timed out; continuing without it");
                BridgeInventory::default()
            }
        };
    crate::util::trace("bridge inventory read");
    let accounts = accounts_from_inventory(&inventory);
    let account_name = account_label(&record);
    let direct_rooms = beeper_lite_core::report::load_direct_rooms(&client).await;
    let known_bridges = inventory.bridge_ids();

    {
        let mut st = shared.state.lock().unwrap();
        st.client = Some(client.clone());
        st.record = Some(record.clone());
        st.known_bridges = known_bridges.clone();
        st.accounts = accounts.clone();
        st.direct_rooms = direct_rooms.clone();
        st.account_name = account_name.clone();
        st.started = true;
    }

    let _ = shared.tx.send(BackendEvent::SessionReady {
        account_name,
        accounts,
    });

    // The inbox driver owns the row list from here on. It runs on the sync
    // runtime and only sends plain data + diffs to the GTK thread.
    let config = shared.config.clone();
    let task_shared = shared.clone();
    let rt = shared.rt.handle().clone();
    rt.spawn(async move {
        let list = ClassicRoomList::new(client, &config, known_bridges, direct_rooms);
        rooms::run_inbox(task_shared, list).await;
    });

    spawn_account_refresh(shared.clone(), {
        let st = shared.state.lock().unwrap();
        st.client.clone().expect("client stored above")
    });

    // Keep the same startup timing hook the SSS path used.
    crate::util::trace("classic inbox sync starting");
}

/// `com.beeper.bridge_state` from the local store (no network fallback).
async fn load_cached_inventory(client: &Client) -> BridgeInventory {
    match beeper_lite_core::report::load_cached_bridge_state(client).await {
        Some(parsed) => BridgeInventory::from_content(&parsed, BridgeStateSource::AccountData),
        None => BridgeInventory::default(),
    }
}

/// `com.beeper.bridge_state` can land only after the first sync on a fresh
/// login. Poll the local account data a few times and refresh the rail.
fn spawn_account_refresh(shared: Arc<Shared>, client: Client) {
    let rt = shared.rt.handle().clone();
    rt.spawn(async move {
        for delay in [2u64, 6, 15, 30] {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            let inventory = load_cached_inventory(&client).await;
            if inventory.accounts.is_empty() && inventory.bridges.is_empty() {
                continue;
            }
            let known = inventory.bridge_ids();
            if let Ok(mut st) = shared.state.lock() {
                if st.known_bridges == known {
                    // Nothing new; stop polling.
                    return;
                }
                st.known_bridges = known;
            }
            let accounts = accounts_from_inventory(&inventory);
            if let Ok(mut st) = shared.state.lock() {
                st.accounts = accounts.clone();
            }
            let _ = shared.tx.send(BackendEvent::Accounts(accounts));
            return;
        }
    });
}

// ---------------------------------------------------------------------------
// Accounts from com.beeper.bridge_state
// ---------------------------------------------------------------------------

fn account_label(record: &SessionRecord) -> String {
    let local = record
        .user_id
        .split(':')
        .next()
        .unwrap_or(&record.user_id)
        .trim_start_matches('@');
    let base = local
        .rsplit_once('.')
        .map(|(_, b)| b)
        .unwrap_or(local)
        .to_owned();
    let mut chars = base.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Beeper".to_owned(),
    }
}

fn accounts_from_inventory(inv: &BridgeInventory) -> Vec<AccountData> {
    let mut out = Vec::new();
    for bridge in &inv.bridges {
        let network = Network::from_bridge_id(&bridge.network);
        let logins: Vec<_> = inv
            .accounts
            .iter()
            .filter(|a| a.bridge_id == bridge.bridge_id)
            .collect();
        if logins.is_empty() {
            // The bridge exists but exposes no usable login. A RUNNING bridge
            // with no logins is a deliberately logged-out account; any other
            // bridge state is the bridge itself being down.
            let mut state = AccountState::from_bridge(&bridge.state);
            if state == AccountState::Connected {
                state = AccountState::LoggedOut;
            }
            let mut account = AccountData::new(network, bridge.network_display.clone(), state);
            account.bridge_id = bridge.bridge_id.clone();
            account.raw_state = bridge.state.clone();
            out.push(account);
            continue;
        }
        for login in logins {
            let mut account = AccountData::new(
                network,
                login
                    .display_name
                    .clone()
                    .or_else(|| login.username.clone())
                    .unwrap_or_else(|| login.network_display.clone()),
                AccountState::from_bridge(&login.state),
            );
            account.bridge_id = login.bridge_id.clone();
            account.login_id = login.login_id.clone();
            account.username = login.username.clone();
            account.avatar_url = login.avatar_url.clone();
            account.user_action = login.user_action.as_deref().and_then(UserAction::from_wire);
            account.message = login.message.clone();
            account.raw_state = login.state.clone();
            out.push(account);
        }
    }
    if out.is_empty() {
        accounts_from_known(&[])
    } else {
        out.sort_by_key(|a| {
            Network::ALL
                .iter()
                .position(|n| *n == a.network)
                .unwrap_or(Network::ALL.len())
        });
        out
    }
}

fn accounts_from_known(_known: &[String]) -> Vec<AccountData> {
    Network::ALL
        .into_iter()
        .map(|network| {
            let mut account = AccountData::new(
                network,
                network.label().to_owned(),
                AccountState::Connecting,
            );
            account.raw_state = "CONNECTING".into();
            account.message = Some("Waiting for bridge state…".into());
            account
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Backend implementation
// ---------------------------------------------------------------------------

impl Backend for MatrixBackend {
    fn account_name(&self) -> &str {
        &self.account_name
    }

    fn accounts(&self) -> Vec<AccountObject> {
        let accounts = {
            let st = self.shared.state.lock().unwrap();
            st.accounts.clone()
        };
        accounts.into_iter().map(AccountObject::new).collect()
    }

    fn chats(&self) -> Vec<ChatSummary> {
        // The live inbox is fed exclusively by incremental diffs.
        Vec::new()
    }

    fn messages(&self, _chat_id: &str) -> Vec<MessageObject> {
        Vec::new()
    }

    fn send(&self, chat_id: &str, body: &str) -> MessageObject {
        self.send_with_reply(chat_id, body, None)
    }

    fn send_with_reply(&self, chat_id: &str, body: &str, reply_to: Option<&str>) -> MessageObject {
        // Read-only builds never hand back a message that looks sent.
        let mut msg = MsgData::text("You", body, crate::util::now_secs(), true);
        msg.status = SendStatus::Sending;
        #[cfg(feature = "live-send")]
        {
            if let Err(e) = self.spawn_send(chat_id, body, reply_to) {
                tracing::warn!(%e, "could not queue the outgoing message");
                msg.status = SendStatus::Failed;
            }
        }
        #[cfg(not(feature = "live-send"))]
        {
            let _ = (chat_id, reply_to);
            msg.status = SendStatus::Failed;
        }
        MessageObject::new(msg)
    }

    fn echoes_via_timeline(&self) -> bool {
        cfg!(feature = "live-send")
    }

    fn retry_send(&self, chat_id: &str, msg: &MessageObject) -> bool {
        #[cfg(feature = "live-send")]
        {
            let Some(txn) = msg.data().event_id.clone() else {
                return false;
            };
            return self.spawn_retry(chat_id, &txn);
        }
        #[cfg(not(feature = "live-send"))]
        {
            let _ = (chat_id, msg);
            false
        }
    }

    fn chat_caps(&self, chat_id: &str) -> crate::backend::ChatCaps {
        if !self.can_send() {
            return crate::backend::ChatCaps::READ_ONLY;
        }
        let caps = self.shared.caps.lock().unwrap();
        caps.get(chat_id)
            .copied()
            // No row seen yet: a native Matrix room accepts text and replies.
            .unwrap_or(crate::backend::ChatCaps::FULL)
    }

    fn live_badge(&self) -> Option<&'static str> {
        cfg!(feature = "live-send").then_some("live")
    }

    fn auto_reply(&self, _chat_id: &str) -> (String, String) {
        (String::new(), String::new())
    }

    fn typing_after_send(&self, _chat_id: &str) -> Option<String> {
        None
    }

    fn typing_member(&self, _chat_id: &str) -> Option<String> {
        None
    }

    fn is_live(&self) -> bool {
        self.live
    }

    fn can_send(&self) -> bool {
        cfg!(feature = "live-send")
    }

    fn take_events(&self) -> Option<Receiver<BackendEvent>> {
        self.events.borrow_mut().take()
    }

    fn auth(&self) -> Option<std::sync::Arc<auth::AuthFlow>> {
        Some(self.auth.clone())
    }

    fn request_avatar(&self, mxc: &str, px: u32) {
        // Debug hook kept for RSS bisection (`BEEPER_NO_AVATARS=1`).
        if mxc.is_empty() || std::env::var_os("BEEPER_NO_AVATARS").is_some() {
            return;
        }
        let key = format!("avatar:{mxc}@{}", px * 2);
        if self.shared.inflight.lock().unwrap().contains(&key) {
            return;
        }
        let spec = MediaSpec::avatar(mxc);
        self.request_spec(key, spec, px * 2);
    }

    fn request_media(&self, media_id: &str, px: u32) {
        let spec = {
            let media = self.shared.media.lock().unwrap();
            media.get(media_id).cloned()
        };
        let Some(spec) = spec else {
            return;
        };
        let key = format!("media:{media_id}@{}", px * 2);
        self.request_spec(key, spec, px * 2);
    }

    fn open_timeline(&self, chat_id: &str, network: Network) -> Option<LiveTimeline> {
        let client = {
            let st = self.shared.state.lock().unwrap();
            st.client.clone()
        }?;
        LiveTimeline::open(self.shared.clone(), client, chat_id.to_owned(), network)
    }

    fn takes_room_diffs(&self) -> bool {
        true
    }

    fn request_media_file(&self, media_id: &str) -> bool {
        let spec = {
            let media = self.shared.media.lock().unwrap();
            media.get(media_id).cloned()
        };
        let Some(spec) = spec else {
            return false;
        };
        let key = format!("file:{media_id}");
        {
            let mut inflight = self.shared.inflight.lock().unwrap();
            if !inflight.insert(key.clone()) {
                return true;
            }
        }
        let shared = self.shared.clone();
        self.shared.rt.spawn(async move {
            let result = spec.fetch_full(shared.clone()).await;
            shared.inflight.lock().unwrap().remove(&key);
            match result {
                Ok(bytes) => {
                    let staged = match spec.kind {
                        crate::model::MediaKind::Voice | crate::model::MediaKind::File => {
                            crate::media::stage_audio(&key, &bytes)
                        }
                        _ => crate::media::stage_video(&key, &bytes),
                    };
                    match staged {
                        Some(path) => {
                            let _ = shared.tx.send(BackendEvent::MediaFileReady {
                                key,
                                path: path.to_string_lossy().to_string(),
                            });
                        }
                        None => {
                            let _ = shared.tx.send(BackendEvent::MediaFailed { key });
                        }
                    }
                }
                Err(_) => {
                    let _ = shared.tx.send(BackendEvent::MediaFailed { key });
                }
            }
        });
        true
    }

    fn provisioner(&self) -> Option<Rc<dyn beeper_lite_core::provision::Provisioning>> {
        #[cfg(feature = "live-send")]
        {
            let (base, token) = {
                let st = self.shared.state.lock().unwrap();
                let token = st.record.as_ref()?.access_token.clone();
                let base = std::env::var("BEEPER_PROVISION_BASE").ok()?;
                (base, token)
            };
            let provisioner =
                beeper_lite_core::provision::HttpProvisioner::new(base, token).ok()?;
            return Some(Rc::new(provisioner));
        }
        #[cfg(not(feature = "live-send"))]
        {
            None
        }
    }
}

impl MatrixBackend {
    /// Queue `body` on the open room timeline (feature-gated). The local echo
    /// arrives as a timeline diff, so this returns as soon as the send future
    /// is spawned.
    #[cfg(feature = "live-send")]
    fn spawn_send(&self, chat_id: &str, body: &str, reply_to: Option<&str>) -> Result<(), String> {
        let caps = self.chat_caps(chat_id);
        if !caps.text {
            return Err("this chat does not accept text messages".to_owned());
        }
        if reply_to.is_some() && !caps.reply {
            return Err("replies are not supported in this chat".to_owned());
        }
        let active = {
            let slot = self.shared.active.lock().unwrap();
            slot.clone()
                .ok_or_else(|| "no room timeline is open".to_owned())?
        };
        if active.room_id != chat_id {
            return Err(format!(
                "timeline for {} is open, not {chat_id}",
                active.room_id
            ));
        }
        let reply = reply_to
            .map(|event_id| {
                matrix_sdk::ruma::OwnedEventId::try_from(event_id)
                    .map_err(|_| format!("invalid reply event id: {event_id}"))
            })
            .transpose()?;
        let body = body.to_owned();
        let shared = self.shared.clone();
        self.shared.rt.spawn(async move {
            match send::submit(&active.timeline, &body, reply.clone()).await {
                Ok(handle) => shared
                    .outgoing
                    .lock()
                    .unwrap()
                    .handle_ready(body, handle, reply),
                Err(e) => {
                    tracing::warn!(%e, "sending the message failed");
                }
            }
        });
        Ok(())
    }

    /// Retry a failed local echo: abort it (which removes the pending bubble),
    /// clear a parked send queue, and submit the original content again.
    #[cfg(feature = "live-send")]
    fn spawn_retry(&self, chat_id: &str, txn: &str) -> bool {
        let Some((handle, body, reply_to)) = self.shared.outgoing.lock().unwrap().take(txn) else {
            return false;
        };
        let active = self.shared.active.lock().unwrap().clone();
        let Some(active) = active else {
            return false;
        };
        if active.room_id != chat_id {
            return false;
        }
        let shared = self.shared.clone();
        self.shared.rt.spawn(async move {
            // Any send error disables the room's queue; re-enable it before the
            // retry, or the unwedged request would never be picked up again.
            active.timeline.room().send_queue().set_enabled(true);
            // The send queue retries the exact same event (same transaction id,
            // content and reply relation) in place, so the local echo stays.
            match handle.unwedge().await {
                Ok(()) => {}
                Err(e) => {
                    tracing::warn!(%e, "retry could not unwedge the request; resending");
                    let _ = handle.abort().await;
                    match send::submit(&active.timeline, &body, reply_to.clone()).await {
                        Ok(new_handle) => shared
                            .outgoing
                            .lock()
                            .unwrap()
                            .handle_ready(body, new_handle, reply_to),
                        Err(e) => tracing::warn!(%e, "retrying the message failed"),
                    }
                }
            }
        });
        true
    }

    fn request_spec(&self, key: String, spec: MediaSpec, px: u32) {
        {
            let mut inflight = self.shared.inflight.lock().unwrap();
            if !inflight.insert(key.clone()) {
                return;
            }
        }
        let shared = self.shared.clone();
        self.shared.rt.spawn(async move {
            let result = spec.fetch(shared.clone(), px).await;
            shared.inflight.lock().unwrap().remove(&key);
            match result {
                Ok(bytes) => {
                    let _ = shared.tx.send(BackendEvent::MediaReady { key, bytes });
                }
                Err(e) => {
                    tracing::warn!(%e, key = %key, "live media fetch failed");
                    media_trace(format_args!("fetch failed key={key}: {e:#}"));
                    let _ = shared.tx.send(BackendEvent::MediaFailed { key });
                }
            }
        });
    }
}
