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
pub mod timeline;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use beeper_lite_core::bridges::{
    BRIDGE_STATE_EVENT, BridgeInventory, BridgeStateSource, parse_bridge_state,
};
use beeper_lite_core::matrix::build_client;
use beeper_lite_core::{Config, SessionRecord, session};
use matrix_sdk::Client;
use matrix_sdk::ruma::events::GlobalAccountDataEventType;
use matrix_sdk_ui::RoomListService;
use matrix_sdk_ui::sync_service::{State as SyncState, SyncService};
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
}

#[derive(Default)]
pub struct LiveState {
    pub client: Option<Client>,
    pub record: Option<SessionRecord>,
    pub sync: Option<Arc<SyncService>>,
    pub room_list: Option<Arc<RoomListService>>,
    pub known_bridges: Vec<String>,
    pub accounts: Vec<AccountData>,
    pub direct_rooms: HashSet<matrix_sdk::ruma::OwnedRoomId>,
    pub started: bool,
    pub account_name: String,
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

/// Publish the account, start sliding sync and kick off incremental room diffs.
pub async fn begin_session(shared: Arc<Shared>, record: SessionRecord, client: Client) {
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

    {
        let mut st = shared.state.lock().unwrap();
        st.client = Some(client.clone());
        st.record = Some(record.clone());
        st.known_bridges = inventory.bridge_ids();
        st.accounts = accounts.clone();
        st.direct_rooms = direct_rooms;
        st.account_name = account_name.clone();
    }

    let _ = shared.tx.send(BackendEvent::SessionReady {
        account_name,
        accounts,
    });

    let sync = match SyncService::builder(client.clone())
        // Keep the per-room tail small: inbox previews need one event, the open
        // timeline back-paginates on demand. 900 rooms × 20 events is a lot of
        // RAM for no UI benefit.
        .with_room_list_timeline_limit(6)
        .build()
        .await
    {
        Ok(sync) => Arc::new(sync),
        Err(e) => {
            let _ = shared
                .tx
                .send(BackendEvent::SyncWarning(format!("sync setup failed: {e}")));
            return;
        }
    };
    let room_list = sync.room_list_service();
    sync.start().await;
    {
        let mut st = shared.state.lock().unwrap();
        st.sync = Some(sync.clone());
        st.room_list = Some(room_list.clone());
        st.started = true;
    }

    spawn_sync_watchdog(shared.clone(), sync.clone());
    spawn_account_refresh(shared.clone(), client.clone());
    rooms::run_room_list(shared, room_list).await;
}

/// `com.beeper.bridge_state` from the local store (no network fallback).
async fn load_cached_inventory(client: &Client) -> BridgeInventory {
    let Ok(Some(raw)) = client
        .account()
        .account_data_raw(GlobalAccountDataEventType::from(BRIDGE_STATE_EVENT))
        .await
    else {
        return BridgeInventory::default();
    };
    let Ok(value) = serde_json::to_value(&raw) else {
        return BridgeInventory::default();
    };
    let Some(content) = value.get("content") else {
        return BridgeInventory::default();
    };
    match parse_bridge_state(content) {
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

fn spawn_sync_watchdog(shared: Arc<Shared>, sync: Arc<SyncService>) {
    let tx = shared.tx.clone();
    let rt = shared.rt.handle().clone();
    rt.clone().spawn(async move {
        let mut state = sync.state();
        let mut backoff = Duration::from_secs(1);
        loop {
            match state.next().await {
                Some(SyncState::Error(e)) => {
                    let _ = tx.send(BackendEvent::SyncWarning(format!(
                        "sync error ({e}); retrying"
                    )));
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    sync.start().await;
                }
                Some(SyncState::Terminated) | None => {
                    let _ = tx.send(BackendEvent::SyncWarning(
                        "sync stopped; reconnecting".into(),
                    ));
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    sync.start().await;
                }
                Some(SyncState::Running) => backoff = Duration::from_secs(1),
                Some(SyncState::Idle) | Some(SyncState::Offline) => {}
            }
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

    fn send(&self, _chat_id: &str, body: &str) -> MessageObject {
        // This phase is read-only. Even with `live-send` enabled the sending
        // path is not implemented yet, so never pretend the message left.
        let mut msg = MsgData::text("You", body, crate::util::now_secs(), true);
        msg.status = SendStatus::Failed;
        MessageObject::new(msg)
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
        if mxc.is_empty() {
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
                Err(_) => {
                    let _ = shared.tx.send(BackendEvent::MediaFailed { key });
                }
            }
        });
    }
}
