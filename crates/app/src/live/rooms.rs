//! Classic-sync room list → `ChatData` mapping.
//!
//! The reusable inbox logic lives in `beeper_lite_core::roomlist`: it consumes
//! classic `/sync`, classifies rooms, sorts by recency/pin and emits
//! `RoomDiff`s. This module is the thin app-side adapter:
//!
//! * keeps a mirror of the GTK store order so `Remove` diffs can carry an index;
//! * maps `RoomRow` → `ChatData` (network badge, preview text, inbox flags);
//! * forwards `com.beeper.bridge_state` changes to the accounts rail.
//!
//! The UI only ever applies diffs, never a rebuild: `Reset` happens once for the
//! warm-start cache (and never again), later syncs produce `Append`/`Set`/
//! `Remove` sized to what actually changed.

use std::collections::HashMap;
use std::sync::Arc;

use beeper_lite_core::classify::ChatType;
use beeper_lite_core::roomlist::{RoomDiff, RoomListEvent, RoomRow};

use super::Shared;
use super::proto::{BackendEvent, ChatDiff};
use crate::model::{ChatData, Network, SendStatus};

struct InboxMapper {
    shared: Arc<Shared>,
    /// Mirrors the order of rows in the GTK `ListStore` exactly. Core emits
    /// additions in the same order we append them, so this stays in lockstep.
    order: Vec<String>,
    index: HashMap<String, usize>,
}

impl InboxMapper {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            order: Vec::new(),
            index: HashMap::new(),
        }
    }

    /// Feed one core event to the UI. Must run on the sync task, in order.
    fn handle(&mut self, event: RoomListEvent) {
        match event {
            RoomListEvent::Diffs(diffs) => self.handle_diffs(diffs),
            RoomListEvent::Accounts(inventory) => {
                let accounts = super::accounts_from_inventory(&inventory);
                {
                    let mut st = self.shared.state.lock().unwrap();
                    st.known_bridges = inventory.bridge_ids();
                    st.accounts = accounts.clone();
                }
                let _ = self.shared.tx.send(BackendEvent::Accounts(accounts));
            }
            RoomListEvent::Warning(text) => {
                let _ = self.shared.tx.send(BackendEvent::SyncWarning(text));
            }
        }
    }

    fn handle_diffs(&mut self, diffs: Vec<RoomDiff>) {
        let mut structural = Vec::new();
        let mut updates = Vec::new();
        for diff in diffs {
            match diff {
                RoomDiff::Reset(rows) => {
                    self.order = rows.iter().map(|row| row.room_id.clone()).collect();
                    self.index = self
                        .order
                        .iter()
                        .enumerate()
                        .map(|(i, id)| (id.clone(), i))
                        .collect();
                    for row in &rows {
                        self.remember_caps(row);
                    }
                    structural.push(ChatDiff::Reset(rows.iter().map(chat_data).collect()));
                }
                RoomDiff::Added(row) => {
                    self.remember_caps(&row);
                    let at = self.order.len();
                    self.index.insert(row.room_id.clone(), at);
                    self.order.push(row.room_id.clone());
                    structural.push(ChatDiff::Append(vec![chat_data(&row)]));
                }
                RoomDiff::Updated(row) => {
                    self.remember_caps(&row);
                    updates.push(chat_data(&row));
                }
                RoomDiff::Removed { room_id } => {
                    let Some(at) = self.index.remove(&room_id) else {
                        continue;
                    };
                    self.order.remove(at);
                    for slot in self.index.values_mut() {
                        if *slot > at {
                            *slot -= 1;
                        }
                    }
                    structural.push(ChatDiff::Remove { index: at });
                }
            }
        }
        if !structural.is_empty() {
            let _ = self.shared.tx.send(BackendEvent::Chats(structural));
        }
        if !updates.is_empty() {
            let _ = self.shared.tx.send(BackendEvent::ChatUpdates(updates));
        }
    }

    /// Store the room's `com.beeper.room_features` result for `Backend::chat_caps`.
    fn remember_caps(&self, row: &RoomRow) {
        let caps = crate::backend::ChatCaps {
            text: row.can_send_text,
            reply: row.can_reply,
        };
        self.shared
            .caps
            .lock()
            .unwrap()
            .insert(row.room_id.clone(), caps);
    }
}

/// Run the classic-sync inbox forever, mapping core diffs onto backend events.
///
/// Ordering matters: the warm-start cache is painted first, then the store is
/// reconciled, then the long-running sync loop starts emitting incremental
/// diffs. All three share one mapper so the GTK store index mirror stays exact.
pub async fn run_inbox(shared: Arc<Shared>, mut list: beeper_lite_core::roomlist::ClassicRoomList) {
    let mut mapper = InboxMapper::new(shared);
    let cached = list.load_cached();
    if !cached.is_empty() {
        let rows: usize = cached.iter().map(RoomDiff::len).sum();
        crate::util::trace(&format!("inbox cache loaded ({rows} rows)"));
        mapper.handle(RoomListEvent::Diffs(cached));
    }
    let store = list.reconcile_store().await;
    if !store.is_empty() {
        crate::util::trace(&format!("inbox store reconcile ({} changes)", store.len()));
        mapper.handle(RoomListEvent::Diffs(store));
    }
    list.run(move |event| mapper.handle(event)).await;
}

// ---------------------------------------------------------------------------
// Row mapping
// ---------------------------------------------------------------------------

fn chat_data(row: &RoomRow) -> ChatData {
    let network = row
        .network
        .as_deref()
        .map(Network::from_bridge_id)
        .unwrap_or(Network::Other);
    let mut chat = ChatData::new(row.room_id.clone(), &row.name, network);
    // `0` means "no message yet" and must sort last, not "now": the old fallback
    // to `now_secs()` put empty rooms at the top of the inbox.
    chat.ts = row.ts_ms.max(0) / 1000;
    chat.avatar_url = row.avatar_url.clone();
    chat.hidden = row.hidden || row.is_space || row.chat_type == ChatType::Space;
    chat.is_dm = row.chat_type == ChatType::Dm;
    chat.members = row.members.max(2);
    chat.member_names = row.member_names.clone();
    chat.unread = row.unread_messages.max(row.marked_unread as u32);
    chat.mention = row.highlights > 0;
    chat.pinned = row.pinned;
    chat.favorite = row.pinned;
    chat.muted = row.muted;
    chat.archived = row.archived;
    chat.low_priority = row.low_priority;

    let sender = row.preview_sender.as_deref().map(pretty_sender);
    chat.last_sender = sender.clone().unwrap_or_else(|| chat.name.clone());
    chat.preview = preview_text(row, sender.as_deref(), chat.is_dm);
    chat.send_status = if row.preview_own && !row.preview_utd && row.preview.is_some() {
        SendStatus::Sent
    } else {
        SendStatus::None
    };
    chat
}

/// Beeper-style one-line preview: `You:`, `Sender:`, or just the body for DMs.
fn preview_text(row: &RoomRow, sender: Option<&str>, is_dm: bool) -> String {
    if row.preview_utd {
        // Quiet placeholder while the recovery key has not been imported. Deliberately
        // not an error: most of the account looks like this before recovery.
        return "Waiting for message keys".to_owned();
    }
    let Some(body) = row.preview.as_deref() else {
        return String::new();
    };
    if row.preview_own {
        format!("You: {body}")
    } else if is_dm || sender.is_none() {
        body.to_owned()
    } else {
        format!("{}: {body}", sender.unwrap_or_default())
    }
}

fn pretty_sender(user_id: &str) -> String {
    let local = user_id
        .split(':')
        .next()
        .unwrap_or(user_id)
        .trim_start_matches('@');
    pretty_localpart(local)
}

fn pretty_localpart(local: &str) -> String {
    let base = local.rsplit_once('.').map(|(_, b)| b).unwrap_or(local);
    let base = base.split_once('_').map(|(_, b)| b).unwrap_or(base);
    let mut out = String::with_capacity(base.len());
    let mut capitalize = true;
    for c in base.chars() {
        if c == '_' || c == '.' || c == '-' {
            out.push(' ');
            capitalize = true;
        } else if capitalize {
            out.extend(c.to_uppercase());
            capitalize = false;
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use beeper_lite_core::roomlist::RoomRow;

    fn row(overrides: impl FnOnce(&mut RoomRow)) -> RoomRow {
        let raw = include_str!("../../../core/tests/fixtures/roomlist/rows.json");
        let mut rows: Vec<RoomRow> = serde_json::from_str(raw).unwrap();
        let mut row = rows.remove(0);
        overrides(&mut row);
        row
    }

    #[test]
    fn preview_formatting_matches_beeper() {
        let mut direct = row(|r| {
            r.preview = Some("Dinner at 7".into());
            r.preview_sender = Some("@whatsapp_15551234567:beeper.com".into());
            r.preview_own = false;
        });
        assert_eq!(
            preview_text(&direct, Some("15551234567"), true),
            "Dinner at 7"
        );
        direct.preview_own = true;
        assert_eq!(preview_text(&direct, None, true), "You: Dinner at 7");
        direct.preview_utd = true;
        assert_eq!(
            preview_text(&direct, None, true),
            "Waiting for message keys"
        );
    }

    #[test]
    fn group_previews_are_prefixed_with_the_sender() {
        let group = row(|r| {
            r.chat_type = ChatType::Group;
            r.preview = Some("See you there".into());
            r.preview_sender = Some("@signal_abcdef:beeper.com".into());
        });
        assert_eq!(
            preview_text(&group, Some("Abcdef"), false),
            "Abcdef: See you there"
        );
    }

    /// A room with no real message must sort at the bottom, not at "now".
    #[test]
    fn a_message_less_room_sorts_last_not_now() {
        let empty = row(|r| {
            r.ts_ms = 0;
            r.preview = None;
            r.preview_ts_ms = None;
        });
        let chat = chat_data(&empty);
        assert_eq!(chat.ts, 0);
    }

    #[test]
    fn localpart_pretty_printing() {
        assert_eq!(pretty_localpart("whatsapp_15551234567"), "15551234567");
        assert_eq!(pretty_localpart("discord_Deploy_Bot"), "Deploy Bot");
        assert_eq!(pretty_localpart("alice"), "Alice");
    }
}
