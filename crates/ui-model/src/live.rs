//! The read-only live backend.
//!
//! This is the foundation, not the finished adapter: it opens the stored
//! session, paints the inbox from `beeper_lite_core::roomlist` (warm cache,
//! store reconcile, then classic `/sync` diffs) and opens one room's
//! matrix-sdk-ui timeline at a time for reading. It never sends: there is no
//! outgoing call in this file, and `can_send` is false unless the caller
//! compiled the (still unimplemented here) `live-send` feature.
//!
//! Rich mapping — reactions on redactions, edits, per-message profiles, media
//! textures, delivery reports — lives in `crates/app/src/live/timeline.rs`
//! today and is package P8 in `docs/port/rune-port.md`. This file keeps only
//! what the foundation view needs and uses `eventcache::seed_from_history` so a
//! chat opens in one round-trip instead of matrix-sdk's 3 s token wait.

use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use beeper_lite_core::bridges::{BridgeInventory, BridgeStateSource};
use beeper_lite_core::matrix::build_client;
use beeper_lite_core::roomlist::{ClassicRoomList, RoomDiff, RoomListEvent, RoomRow};
use beeper_lite_core::{Config, session};
use matrix_sdk::Client;
use matrix_sdk::ruma::{OwnedRoomId, RoomId};
use matrix_sdk_ui::timeline::{
    EventSendState, MsgLikeKind, Timeline, TimelineBuilder, TimelineItemContent,
    TimelineReadReceiptTracking,
};
use tokio::runtime::Builder;
use tokio::sync::oneshot;
use crate::backend::{Backend, BackendEvent, ChatDiff};
use crate::model::{Account, AccountState, Chat, Media, Msg, Network, Reaction, ReplyRef, Tick, inbox_order};

/// One live account, one session, one timeline. Dropping this stops the sync
/// loop and the open timeline.
pub struct LiveBackend {
    tx: Sender<BackendEvent>,
    rx: Mutex<Option<Receiver<BackendEvent>>>,
    chats: Arc<Mutex<Vec<Chat>>>,
    accounts: Arc<Mutex<Vec<Account>>>,
    account_name: Arc<Mutex<String>>,
    client: Arc<Mutex<Option<Client>>>,
    me: Arc<Mutex<String>>,
    /// The one open timeline and its cancellation channel.
    open: Arc<Mutex<Option<OpenTimeline>>>,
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
            rt,
        };

        backend.rt.spawn(async move {
            if let Err(e) = run_session(config, tx.clone(), chats, accounts, account_name, client, me).await {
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
    client_slot: Arc<Mutex<Option<Client>>>,
    me: Arc<Mutex<String>>,
) -> Result<()> {
    let Some(record) = session::load(&config).await.context("reading the stored session")? else {
        let _ = tx.send(BackendEvent::NeedsLogin(None));
        return Ok(());
    };
    let client = build_client(&config, &record).await.context("opening the Matrix client")?;
    let _ = client.event_cache().subscribe();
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
        publish(tx.clone(), chats.clone(), cached);
    }
    let reconciled = list.reconcile_store().await;
    if !reconciled.is_empty() {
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
        let logins: Vec<_> = inv.accounts.iter().filter(|a| a.bridge_id == bridge.bridge_id).collect();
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
    let local = user_id.split(':').next().unwrap_or(user_id).trim_start_matches('@');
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

        self.rt.spawn(async move {
            let Ok(id) = RoomId::parse(&room_id) else { return };
            let Some(room) = client.get_room(&id) else { return };
            // One round-trip: seed the newest page so the timeline does not wait
            // 3 s for a `prev_batch` and then paginate anyway.
            if let Err(e) = beeper_lite_core::eventcache::seed_from_history(&client, &room).await {
                let _ = tx.send(BackendEvent::Notice(format!("history seed failed: {e}")));
            }
            let timeline = match TimelineBuilder::new(&room)
                .track_read_marker_and_receipts(TimelineReadReceiptTracking::Disabled)
                .build()
                .await
            {
                Ok(timeline) => Arc::new(timeline),
                Err(e) => {
                    let _ = tx.send(BackendEvent::Notice(format!("timeline failed: {e}")));
                    return;
                }
            };
            let (items, mut stream) = timeline.subscribe().await;
            let (cancel_tx, mut cancel_rx) = oneshot::channel();
            if let Ok(mut slot) = open_slot.lock() {
                *slot = Some(OpenTimeline {
                    room_id: room_id.clone(),
                    timeline: timeline.clone(),
                    cancel: cancel_tx,
                });
            }
            let rows = map_items(&items, &me, network);
            let _ = tx.send(BackendEvent::TimelineReset {
                chat_id: room_id.clone(),
                rows,
            });
            use futures_util::StreamExt;
            loop {
                tokio::select! {
                    _ = &mut cancel_rx => break,
                    next = stream.next() => match next {
                        Some(_batch) => {
                            let rows = map_items(&timeline.items().await, &me, network);
                            let _ = tx.send(BackendEvent::TimelineReset {
                                chat_id: room_id.clone(),
                                rows,
                            });
                        }
                        None => break,
                    }
                }
            }
        });
    }

    fn request_older(&self, _chat_id: &str, limit: usize) {
        let Some(timeline) = self.open.lock().ok().and_then(|o| o.as_ref().map(|o| o.timeline.clone())) else {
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

/// Map the timeline's items to plain rows. Virtual items (day dividers, the read
/// marker) are skipped: the view draws day dividers from `Msg::day` itself.
fn map_items(
    items: &matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    me: &str,
    network: Network,
) -> Vec<Msg> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if item.as_virtual().is_some() {
            continue;
        }
        let Some(event) = item.as_event() else { continue };
        let ts = i64::try_from(u64::from(event.timestamp().0) / 1000).unwrap_or(0);
        let sender_id = event.sender().to_string();
        let sender = match event.sender_profile() {
            matrix_sdk_ui::timeline::TimelineDetails::Ready(profile) => profile
                .display_name
                .clone()
                .unwrap_or_else(|| localpart(&sender_id)),
            _ => localpart(&sender_id),
        };
        let mine = event.is_own() || sender_id == me;
        let id = event
            .event_id()
            .map(|e| e.to_string())
            .or_else(|| event.transaction_id().map(|t| t.to_string()))
            .unwrap_or_else(|| item.unique_id().0.clone());

        match event.content() {
            TimelineItemContent::MsgLike(msglike) => match &msglike.kind {
                MsgLikeKind::Message(message) => {
                    let (media, body) = match message.msgtype() {
                        matrix_sdk::ruma::events::room::message::MessageType::Image(_) => {
                            (Media::Image, message.body().to_string())
                        }
                        matrix_sdk::ruma::events::room::message::MessageType::Video(_) => {
                            (Media::Video, message.body().to_string())
                        }
                        matrix_sdk::ruma::events::room::message::MessageType::Audio(_) => {
                            (Media::Voice, String::new())
                        }
                        matrix_sdk::ruma::events::room::message::MessageType::File(_) => {
                            (Media::File, message.body().to_string())
                        }
                        matrix_sdk::ruma::events::room::message::MessageType::Emote(_) => {
                            (Media::None, format!("* {}", message.body()))
                        }
                        _ => (Media::None, message.body().to_string()),
                    };
                    let mut msg = Msg::new(id, sender, body, mine, ts);
                    msg.sender_id = Some(sender_id);
                    msg.media = media;
                    msg.edited = message.is_edited();
                    msg.reactions = reactions(&msglike.reactions, me);
                    msg.reply = msglike.in_reply_to.as_ref().map(reply_ref);
                    msg.tick = tick_for(event, mine, network);
                    out.push(msg);
                }
                MsgLikeKind::Sticker(_) => {
                    let mut msg = Msg::new(id, sender, String::new(), mine, ts);
                    msg.sender_id = Some(sender_id);
                    msg.media = Media::Sticker;
                    msg.tick = tick_for(event, mine, network);
                    out.push(msg);
                }
                MsgLikeKind::Redacted => {
                    let mut msg = Msg::new(id, sender, String::new(), mine, ts);
                    msg.sender_id = Some(sender_id);
                    msg.redacted = true;
                    msg.tick = tick_for(event, mine, network);
                    out.push(msg);
                }
                MsgLikeKind::UnableToDecrypt(_) => {
                    let mut msg = Msg::new(id, sender, "Waiting for message keys", mine, ts);
                    msg.sender_id = Some(sender_id);
                    msg.tick = tick_for(event, mine, network);
                    out.push(msg);
                }
                _ => {}
            },
            TimelineItemContent::MembershipChange(change) => {
                let mut msg = Msg::new(id, sender, membership_text(change), false, ts);
                msg.sender_id = Some(sender_id);
                msg.notice = true;
                out.push(msg);
            }
            _ => {}
        }
    }
    out
}

fn localpart(user_id: &str) -> String {
    user_id
        .split(':')
        .next()
        .unwrap_or(user_id)
        .trim_start_matches('@')
        .to_string()
}

fn reactions(
    reactions: &matrix_sdk_ui::timeline::ReactionsByKeyBySender,
    me: &str,
) -> Vec<Reaction> {
    let mut out: Vec<Reaction> = Vec::new();
    for (key, by_sender) in reactions.iter() {
        let mine = by_sender.keys().any(|u| u.as_str() == me);
        out.push(Reaction {
            emoji: key.clone(),
            count: by_sender.len() as u32,
            mine,
        });
    }
    out.truncate(6);
    out
}

fn reply_ref(reply: &matrix_sdk_ui::timeline::InReplyToDetails) -> ReplyRef {
    let (sender, excerpt) = match &reply.event {
        matrix_sdk_ui::timeline::TimelineDetails::Ready(event) => {
            (localpart(event.sender.as_str()), String::from("replied message"))
        }
        _ => (String::new(), String::from("replied message")),
    };
    ReplyRef {
        sender,
        excerpt,
        event_id: Some(reply.event_id.to_string()),
    }
}

fn tick_for(
    event: &matrix_sdk_ui::timeline::EventTimelineItem,
    mine: bool,
    _network: Network,
) -> Tick {
    if !mine {
        return Tick::None;
    }
    match event.send_state() {
        Some(EventSendState::Sent { .. }) => Tick::Sent,
        Some(EventSendState::SendingFailed { .. }) => Tick::Failed,
        Some(EventSendState::NotSentYet { .. }) => Tick::None,
        None => Tick::Sent,
    }
}

fn membership_text(change: &matrix_sdk_ui::timeline::RoomMembershipChange) -> String {
    let who = localpart(change.user_id().as_str());
    match change.change() {
        Some(matrix_sdk_ui::timeline::MembershipChange::Joined) => format!("{who} joined the chat"),
        Some(matrix_sdk_ui::timeline::MembershipChange::Left) => format!("{who} left the chat"),
        Some(matrix_sdk_ui::timeline::MembershipChange::Invited) => format!("{who} was invited"),
        Some(matrix_sdk_ui::timeline::MembershipChange::Kicked) => format!("{who} was removed"),
        Some(matrix_sdk_ui::timeline::MembershipChange::Banned) => format!("{who} was banned"),
        _ => format!("{who} changed membership"),
    }
}
