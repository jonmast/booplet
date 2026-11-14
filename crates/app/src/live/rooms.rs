//! Room-list → `ChatData` mapping.
//!
//! Two passes:
//!   * a **fast** pass with only in-memory room info (no store round-trips), so
//!     the first page paints well under a second on a warm cache;
//!   * an **enrich** pass (bounded concurrency) that reads `m.tag`,
//!     `com.beeper.inbox.done`, `m.marked_unread`, `com.beeper.mute`, `m.bridge`
//!     and joined members, then applies core's `classify()`.
//!
//! The room list is consumed as `VectorDiff`s from
//! `RoomList::entries_with_dynamic_adapters`; the UI applies them incrementally.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use beeper_lite_core::classify::{MemberFacts, RoomFacts, classify, detect_network};
use beeper_lite_core::util::now_ms;
use futures_util::StreamExt;
use matrix_sdk::{Client, Room};
use matrix_sdk_ui::RoomListService;
use matrix_sdk_ui::eyeball_im::VectorDiff;
use matrix_sdk_ui::room_list_service::RoomListItem;
use tokio::sync::Semaphore;
use tracing::debug;

use super::Shared;
use super::proto::{BackendEvent, ChatDiff};
use crate::model::{ChatData, Network, SendStatus};
use crate::util;

const PAGE_SIZE: usize = 50;
const MAX_PAGES: usize = 80;
const ENRICH_CONCURRENCY: usize = 4;

/// Consume the dynamic room-list entries forever.
pub async fn run_room_list(shared: Arc<Shared>, room_list: Arc<RoomListService>) {
    let all = match room_list.all_rooms().await {
        Ok(all) => all,
        Err(e) => {
            let _ = shared.tx.send(BackendEvent::SyncWarning(format!(
                "room list unavailable: {e}"
            )));
            return;
        }
    };
    let (stream, controller) = all.entries_with_dynamic_adapters(PAGE_SIZE);
    // Keep every room in the vector (spaces are rendered as hidden rows) so the
    // diff indices from matrix-sdk-ui map 1:1 onto the UI store.
    let _ = controller.set_filter(Box::new(|_room: &RoomListItem| true));
    futures_util::pin_mut!(stream);

    let (known, direct, me) = {
        let st = shared.state.lock().unwrap();
        (
            st.known_bridges.clone(),
            st.direct_rooms.clone(),
            st.record
                .as_ref()
                .map(|r| r.user_id.clone())
                .unwrap_or_default(),
        )
    };
    let semaphore = Arc::new(Semaphore::new(ENRICH_CONCURRENCY));
    let mut seen: HashSet<String> = HashSet::new();
    let mut pages = 0usize;
    let mut stale = 0usize;

    loop {
        let next = tokio::time::timeout(Duration::from_millis(280), stream.next()).await;
        match next {
            Ok(Some(diffs)) => {
                stale = 0;
                let (chat_diffs, rooms) = map_diffs(&diffs, &known, &me, &mut seen);
                if !chat_diffs.is_empty() {
                    let _ = shared.tx.send(BackendEvent::Chats(chat_diffs));
                }
                for room in rooms {
                    spawn_enrich(
                        shared.clone(),
                        room,
                        direct.clone(),
                        known.clone(),
                        me.clone(),
                        semaphore.clone(),
                    );
                }
            }
            Ok(None) => {
                debug!("room list stream ended");
                return;
            }
            Err(_) => {
                // No diffs in this window: either the cache is fully consumed or
                // sync is idle. Add another page (bounded), and stop once two
                // pages in a row produced nothing new.
                if !seen.is_empty() {
                    stale += 1;
                }
            }
        }

        let max = match all.loading_state().get() {
            matrix_sdk_ui::room_list_service::RoomListLoadingState::Loaded {
                maximum_number_of_rooms,
            } => maximum_number_of_rooms,
            _ => None,
        };
        let need_more = match max {
            Some(max) => (seen.len() as u32) < max,
            None => seen.len() >= PAGE_SIZE.saturating_sub(1),
        };
        if need_more && pages < MAX_PAGES && stale < 12 {
            controller.add_one_page();
            pages += 1;
        } else if stale >= 12 {
            debug!(rooms = seen.len(), pages, "room list pagination settled");
        }
    }
}

fn spawn_enrich(
    shared: Arc<Shared>,
    room: Room,
    direct: HashSet<matrix_sdk::ruma::OwnedRoomId>,
    known: Vec<String>,
    me: String,
    semaphore: Arc<Semaphore>,
) {
    let client = {
        let st = shared.state.lock().unwrap();
        st.client.clone()
    };
    let Some(client) = client else {
        return;
    };
    let rt = shared.rt.handle().clone();
    rt.spawn(async move {
        let _permit = match semaphore.acquire().await {
            Ok(p) => p,
            Err(_) => return,
        };
        let data = enrich_room(&client, &room, &direct, &known, &me).await;
        let _ = shared.tx.send(BackendEvent::ChatUpdates(vec![data]));
    });
}

fn map_diffs(
    diffs: &[VectorDiff<RoomListItem>],
    known: &[String],
    me: &str,
    seen: &mut HashSet<String>,
) -> (Vec<ChatDiff>, Vec<Room>) {
    let now = util::now_secs();
    let now_ms = now_ms();
    let mut rooms = Vec::new();
    let out = diffs
        .iter()
        .map(|diff| {
            let out = match diff {
                VectorDiff::Append { values } => ChatDiff::Append(
                    values
                        .iter()
                        .map(|r| fast_room(r, known, me, now, now_ms))
                        .collect(),
                ),
                VectorDiff::Clear => ChatDiff::Clear,
                VectorDiff::PushFront { value } => {
                    ChatDiff::PushFront(fast_room(value, known, me, now, now_ms))
                }
                VectorDiff::PushBack { value } => {
                    ChatDiff::PushBack(fast_room(value, known, me, now, now_ms))
                }
                VectorDiff::PopFront => ChatDiff::PopFront,
                VectorDiff::PopBack => ChatDiff::PopBack,
                VectorDiff::Insert { index, value } => ChatDiff::Insert {
                    index: *index,
                    value: fast_room(value, known, me, now, now_ms),
                },
                VectorDiff::Set { index, value } => ChatDiff::Set {
                    index: *index,
                    value: fast_room(value, known, me, now, now_ms),
                },
                VectorDiff::Remove { index } => ChatDiff::Remove { index: *index },
                VectorDiff::Truncate { length } => ChatDiff::Truncate { length: *length },
                VectorDiff::Reset { values } => ChatDiff::Reset(
                    values
                        .iter()
                        .map(|r| fast_room(r, known, me, now, now_ms))
                        .collect(),
                ),
            };
            for room in diff_values(diff) {
                seen.insert(room.room_id().to_string());
                rooms.push(room);
            }
            out
        })
        .collect();
    (out, rooms)
}

fn diff_values(diff: &VectorDiff<RoomListItem>) -> Vec<Room> {
    match diff {
        VectorDiff::Append { values } | VectorDiff::Reset { values } => {
            values.iter().map(|r| (**r).clone()).collect()
        }
        VectorDiff::PushFront { value }
        | VectorDiff::PushBack { value }
        | VectorDiff::Insert { value, .. }
        | VectorDiff::Set { value, .. } => vec![(**value).clone()],
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Fast pass: in-memory only
// ---------------------------------------------------------------------------

fn fast_room(room: &RoomListItem, known: &[String], me: &str, now: i64, _now_ms: i64) -> ChatData {
    let id = room.room_id().to_string();
    let name = display_name(room);
    let avatar_url = room.avatar_url().map(|u| u.to_string());
    let ts = room
        .latest_event_timestamp()
        .map(|t| u64::from(t.0) as i64 / 1000)
        .or_else(|| room.recency_stamp().map(|r| u64::from(r) as i64 / 1000))
        .unwrap_or(now);
    let (preview, sender, own, utd) = latest_preview(room, me);
    let network = sender
        .as_deref()
        .and_then(|sender| fast_network(sender, known))
        .unwrap_or(Network::Other);
    let members = room.joined_members_count() as u32;
    let mut chat = ChatData::new(id, name, network);
    chat.ts = ts;
    chat.avatar_url = avatar_url;
    chat.hidden = room.is_space();
    chat.is_dm = members <= 2;
    chat.members = members.max(2);
    chat.unread = room.num_unread_messages() as u32;
    chat.mention = room.num_unread_mentions() > 0;
    let sender_display = sender.as_deref().map(|sender| {
        let local = sender
            .split(':')
            .next()
            .unwrap_or(sender)
            .trim_start_matches('@');
        pretty_localpart(local)
    });
    chat.last_sender = sender_display.unwrap_or_else(|| chat.name.clone());
    chat.preview = if utd {
        "Waiting for message keys".to_owned()
    } else if own {
        format!("You: {preview}")
    } else {
        preview
    };
    chat.send_status = if own && !utd {
        SendStatus::Sent
    } else {
        SendStatus::None
    };
    chat
}

fn fast_network(sender: &str, known: &[String]) -> Option<Network> {
    let facts = RoomFacts {
        room_id: String::new(),
        members: vec![MemberFacts {
            user_id: sender.to_owned(),
            is_self: false,
            membership: "join".to_owned(),
        }],
        ..Default::default()
    };
    let (_raw, net) = detect_network(&facts, known);
    net.map(|n| Network::from_bridge_id(&n))
}

fn display_name(room: &RoomListItem) -> String {
    room.name()
        .or_else(|| room.cached_display_name().map(|n| n.to_string()))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| room.room_id().to_string())
}

// ---------------------------------------------------------------------------
// Enriched pass
// ---------------------------------------------------------------------------

async fn enrich_room(
    client: &Client,
    room: &Room,
    direct: &HashSet<matrix_sdk::ruma::OwnedRoomId>,
    known: &[String],
    me: &str,
) -> ChatData {
    let facts = beeper_lite_core::report::room_facts(client, room, direct).await;
    let class = classify(&facts, known, now_ms());
    let now = util::now_secs();
    let (preview, sender, own, utd) = latest_preview(room, me);

    let bridge = facts.bridge.as_ref();
    let bridge_name = bridge
        .and_then(|b| b.channel.as_ref().or(b.network.as_ref()))
        .and_then(|s| s.displayname.clone())
        .filter(|n| !n.trim().is_empty());
    let name = bridge_name
        .or_else(|| facts.name.clone())
        .or_else(|| room.cached_display_name().map(|n| n.to_string()))
        .unwrap_or_else(|| facts.room_id.clone());
    let bridge_avatar = bridge
        .and_then(|b| b.channel.as_ref().or(b.network.as_ref()))
        .and_then(|s| s.avatar_url.clone())
        .filter(|u| !u.trim().is_empty());
    let avatar_url = bridge_avatar.or_else(|| room.avatar_url().map(|u| u.to_string()));

    let network = class
        .network
        .as_deref()
        .map(Network::from_bridge_id)
        .unwrap_or_else(|| {
            sender
                .as_deref()
                .and_then(|s| fast_network(s, known))
                .unwrap_or(Network::Other)
        });

    let mut chat = ChatData::new(facts.room_id.clone(), name, network);
    chat.ts = room
        .latest_event_timestamp()
        .map(|t| u64::from(t.0) as i64 / 1000)
        .unwrap_or(now);
    chat.avatar_url = avatar_url.clone();
    chat.hidden = class.hidden;
    chat.is_dm = class.chat_type == beeper_lite_core::classify::ChatType::Dm
        || (class.chat_type == beeper_lite_core::classify::ChatType::Group
            && facts.bridge.is_none()
            && !facts.is_space
            && facts.joined_members <= 2);
    chat.members = facts.joined_members.max(2) as u32;
    chat.unread = class
        .inbox
        .unread_messages
        .max(class.inbox.marked_unread as u64) as u32;
    chat.mention = class.inbox.highlights > 0;
    chat.pinned = class.inbox.pinned;
    chat.favorite = class.inbox.pinned;
    chat.muted = class.inbox.muted;
    chat.archived = class.inbox.archived;
    chat.low_priority = class.inbox.low_priority;
    let sender_display = sender.as_deref().map(|sender| {
        let local = sender
            .split(':')
            .next()
            .unwrap_or(sender)
            .trim_start_matches('@');
        pretty_localpart(local)
    });
    chat.last_sender = sender_display.unwrap_or_else(|| chat.name.clone());
    chat.preview = if utd {
        "Waiting for message keys".to_owned()
    } else if own {
        format!("You: {preview}")
    } else if chat.is_dm {
        preview
    } else if chat.last_sender.is_empty() {
        preview
    } else {
        format!("{}: {preview}", chat.last_sender)
    };
    chat.send_status = if own && !utd {
        SendStatus::Sent
    } else {
        SendStatus::None
    };

    // Member initials for composite group avatars, only when the bridge did not
    // give us a room avatar (the common case for iMessage/SMS groups).
    if avatar_url.is_none() && !chat.is_dm {
        chat.member_names = member_initials(room, me).await;
    }
    chat
}

async fn member_initials(room: &Room, me: &str) -> Vec<String> {
    let Ok(members) = room
        .members_no_sync(matrix_sdk::RoomMemberships::JOIN)
        .await
    else {
        return Vec::new();
    };
    members
        .into_iter()
        .filter(|m| m.user_id().as_str() != me)
        .filter_map(|m| {
            let display = m.display_name().map(ToOwned::to_owned);
            display.or_else(|| Some(pretty_localpart(m.user_id().localpart())))
        })
        .filter(|n| !n.trim().is_empty())
        .take(5)
        .collect()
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

// ---------------------------------------------------------------------------
// Latest-event preview (shared by both passes)
// ---------------------------------------------------------------------------

/// Returns `(preview, sender user id, is_own, is_undecryptable)`.
fn latest_preview(room: &Room, me: &str) -> (String, Option<String>, bool, bool) {
    let latest = room.latest_event();
    let event = match latest {
        matrix_sdk_base::latest_event::LatestEventValue::Remote(event) => event,
        _ => return (String::new(), None, false, false),
    };
    let utd = matches!(
        &event.kind,
        matrix_sdk::deserialized_responses::TimelineEventKind::UnableToDecrypt { .. }
    );
    let raw = match serde_json::to_value(event.kind.raw()) {
        Ok(v) => v,
        Err(_) => return (String::new(), None, false, utd),
    };
    let sender = raw
        .get("sender")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let own = sender.as_deref() == Some(me);
    if utd {
        return ("Waiting for message keys".to_owned(), sender, own, true);
    }
    let preview = preview_from_json(&raw);
    (preview, sender, own, false)
}

/// Pure JSON → inbox preview. Fixture-tested.
pub fn preview_from_json(raw: &serde_json::Value) -> String {
    let event_type = raw.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if event_type == "m.room.redaction"
        || raw
            .get("unsigned")
            .and_then(|u| u.get("redacted_because"))
            .is_some()
    {
        return "Message deleted".to_owned();
    }
    let mut content = raw.get("content").cloned().unwrap_or_default();
    // An edit's replacement content is authoritative for previews.
    if let Some(new) = content.get("m.new_content").cloned() {
        content = new;
    }
    let profile = content
        .get("com.beeper.per_message_profile")
        .and_then(|p| p.get("displayname"))
        .and_then(|v| v.as_str());
    let msgtype = content
        .get("msgtype")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let body = content.get("body").and_then(|v| v.as_str()).unwrap_or("");
    let mut text = match msgtype {
        "m.text" => body.to_owned(),
        "m.emote" => format!("* {body}"),
        "m.notice" => body.to_owned(),
        "m.image" => {
            if body.is_empty() {
                "[photo]".to_owned()
            } else {
                format!("[photo] {body}")
            }
        }
        "m.file" => {
            if body.is_empty() {
                "[file]".to_owned()
            } else {
                format!("[file] {body}")
            }
        }
        "m.audio" => {
            let voice = content.get("org.matrix.msc3245.voice").is_some();
            if voice {
                "[voice message]".to_owned()
            } else if body.is_empty() {
                "[audio]".to_owned()
            } else {
                format!("[audio] {body}")
            }
        }
        "m.video" => {
            if body.is_empty() {
                "[video]".to_owned()
            } else {
                format!("[video] {body}")
            }
        }
        "m.location" => "[location]".to_owned(),
        "" => {
            if content.get("body").is_none() {
                if event_type.is_empty() {
                    "[message]".to_owned()
                } else {
                    format!("[{event_type}]")
                }
            } else {
                body.to_owned()
            }
        }
        other => format!("[{other}]"),
    };
    text = text.replace('\n', " ");
    if let Some(profile) = profile
        && let Some(rest) = text.strip_prefix(&format!("{profile}: "))
    {
        text = rest.to_owned();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn previews_cover_text_media_edits_and_redactions() {
        let text = json!({
            "type": "m.room.message",
            "content": {"msgtype": "m.text", "body": "hello\nworld"}
        });
        assert_eq!(preview_from_json(&text), "hello world");

        let image = json!({
            "type": "m.room.message",
            "content": {"msgtype": "m.image", "body": "sunset.jpg"}
        });
        assert_eq!(preview_from_json(&image), "[photo] sunset.jpg");

        let voice = json!({
            "type": "m.room.message",
            "content": {"msgtype": "m.audio", "body": "0:04", "org.matrix.msc3245.voice": {}}
        });
        assert_eq!(preview_from_json(&voice), "[voice message]");

        let edit = json!({
            "type": "m.room.message",
            "content": {"msgtype": "m.text", "body": "* old", "m.new_content": {"msgtype": "m.text", "body": "new"}}
        });
        assert_eq!(preview_from_json(&edit), "new");

        let redacted = json!({"type": "m.room.redaction", "content": {}});
        assert_eq!(preview_from_json(&redacted), "Message deleted");
    }

    #[test]
    fn per_message_profile_fallback_prefix_is_stripped() {
        let message = json!({
            "type": "m.room.message",
            "content": {
                "msgtype": "m.text",
                "body": "Deploy Bot: shipped v1.2",
                "com.beeper.per_message_profile": {"displayname": "Deploy Bot"}
            }
        });
        assert_eq!(preview_from_json(&message), "shipped v1.2");
    }

    #[test]
    fn localpart_pretty_printing() {
        assert_eq!(pretty_localpart("whatsapp_15551234567"), "15551234567");
        assert_eq!(pretty_localpart("discord_Deploy_Bot"), "Deploy Bot");
        assert_eq!(pretty_localpart("alice"), "Alice");
    }
}
