//! Inbox publication for the live adapter (booplet-wz9): turning a
//! `ClassicRoomList` batch into chats/accounts and remembering avatar mxc URIs.

use super::*;

pub(crate) fn diff_rows(diffs: &[RoomDiff]) -> usize {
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
pub(crate) fn publish(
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

pub(crate) fn note_avatars(avatars: &Arc<Mutex<HashMap<String, Avatar>>>, rows: &[RoomRow]) {
    let mut map = avatars.lock().unwrap_or_else(|e| e.into_inner());
    map.clear();
    for row in rows {
        if let Some(avatar) = avatar_from_row(row) {
            map.insert(row.room_id.clone(), avatar);
        }
    }
}

pub(crate) fn note_avatar(avatars: &Arc<Mutex<HashMap<String, Avatar>>>, row: &RoomRow) {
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
pub(crate) fn avatar_from_row(row: &RoomRow) -> Option<Avatar> {
    let mxc = row.avatar_url.as_deref().filter(|url| !url.is_empty())?;
    Some(match &row.avatar_file {
        Some(json) => Avatar::encrypted(mxc, json.clone()),
        None => Avatar::plain(mxc),
    })
}

pub(crate) fn chat_from_row(row: &RoomRow) -> Chat {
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

pub(crate) fn accounts_from_inventory(inv: &BridgeInventory) -> Vec<Account> {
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

pub(crate) fn account_label(user_id: &str) -> String {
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
