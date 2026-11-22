//! Room classification: network, DM/group, infrastructure hiding, inbox state.
//!
//! `RoomFacts` is plain data (deserialisable) so the whole decision table can be
//! unit-tested with fixture JSON, independent of a live Matrix client.

use serde::{Deserialize, Serialize};

use crate::bridges::{KNOWN_BRIDGE_IDS, network_display_name, normalize_network_id};
use crate::inbox::{
    InboxDoneContent, InboxState, MarkedUnreadContent, MuteContent, TagEventContent, TagsFacts,
    compute,
};
use crate::util::{localpart, looks_like_service_user};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BridgeSection {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub displayname: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Encrypted `avatar_file` (`EncryptedFileInfo`): the mxc is its `url`.
    #[serde(default)]
    pub avatar_file: Option<serde_json::Value>,
    #[serde(default)]
    pub external_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct BridgeInfo {
    #[serde(default)]
    pub bridgebot: Option<String>,
    #[serde(default)]
    pub creator: Option<String>,
    #[serde(default)]
    pub protocol: BridgeSection,
    #[serde(default)]
    pub network: Option<BridgeSection>,
    #[serde(default)]
    pub channel: Option<BridgeSection>,
    #[serde(default, rename = "com.beeper.room_type.v2")]
    pub room_type_v2: Option<String>,
    #[serde(default, rename = "com.beeper.room_type")]
    pub room_type: Option<String>,
}

impl BridgeInfo {
    /// Protocol ID, falling back to the legacy room_type string.
    pub fn protocol_id(&self) -> Option<&str> {
        self.protocol.id.as_deref().filter(|s| !s.is_empty())
    }

    pub fn room_type_v2(&self) -> Option<&str> {
        self.room_type_v2
            .as_deref()
            .or(self.room_type.as_deref())
            .filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MemberFacts {
    pub user_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub is_self: bool,
    /// Joined members only; invites/leaves are filtered out before this point.
    #[serde(default)]
    pub membership: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RoomFacts {
    pub room_id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Content of `m.bridge` (or `uk.half-shot.bridge`).
    #[serde(default)]
    pub bridge: Option<BridgeInfo>,
    /// True if the bridge came from the legacy `uk.half-shot.bridge` event.
    #[serde(default)]
    pub bridge_legacy: bool,
    #[serde(default)]
    pub is_space: bool,
    /// `m.room.create.type`, e.g. `m.space`.
    #[serde(default)]
    pub create_type: Option<String>,
    /// Room is listed in the `m.direct` global account data.
    #[serde(default)]
    pub direct_from_account_data: bool,
    #[serde(default)]
    pub joined_members: u64,
    #[serde(default)]
    pub members: Vec<MemberFacts>,
    #[serde(default)]
    pub tag_event: Option<TagEventContent>,
    #[serde(default)]
    pub inbox_done: Option<InboxDoneContent>,
    #[serde(default)]
    pub marked_unread: Option<MarkedUnreadContent>,
    #[serde(default)]
    pub mute: Option<MuteContent>,
    #[serde(default)]
    pub exclude_from_timeline: bool,
    #[serde(default)]
    pub unread_messages: u64,
    #[serde(default)]
    pub highlights: u64,
    #[serde(default)]
    pub is_invite: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatType {
    Dm,
    GroupDm,
    Group,
    Space,
    Unknown,
}

impl ChatType {
    pub fn is_direct(self) -> bool {
        self == ChatType::Dm
    }
    pub fn is_group(self) -> bool {
        matches!(self, ChatType::Dm | ChatType::GroupDm | ChatType::Group)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            ChatType::Dm => "dm",
            ChatType::GroupDm => "group_dm",
            ChatType::Group => "group",
            ChatType::Space => "space",
            ChatType::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HiddenReason {
    /// Matrix space or a bridge personal-filtering space.
    Space,
    /// The bridge's management room (a DM whose only other member is a bot).
    BridgeBotDm,
    /// Explicitly excluded from timelines via `com.beeper.exclude_from_timeline`.
    ExcludedFromTimeline,
    /// A leftover single-member room with no name ("Empty Room").
    EmptyRoom,
}

impl HiddenReason {
    pub fn as_str(self) -> &'static str {
        match self {
            HiddenReason::Space => "space",
            HiddenReason::BridgeBotDm => "bridge_bot_dm",
            HiddenReason::ExcludedFromTimeline => "excluded_from_timeline",
            HiddenReason::EmptyRoom => "empty_room",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomClassification {
    /// Normalised network id (`whatsapp`, `signal`, …), if known.
    pub network: Option<String>,
    pub network_display: Option<String>,
    /// Raw bridge protocol ID, kept for debugging.
    pub bridge_id: Option<String>,
    pub chat_type: ChatType,
    pub is_dm: bool,
    pub hidden: bool,
    pub hidden_reason: Option<HiddenReason>,
    pub inbox: InboxState,
}

impl RoomClassification {
    /// Should this room appear in Beeper's unified inbox?
    pub fn in_inbox(&self) -> bool {
        !self.hidden && !self.inbox.in_archive_view
    }
}

pub fn classify(facts: &RoomFacts, known_bridges: &[String], now_ms: i64) -> RoomClassification {
    let (bridge_id, network) = detect_network(facts, known_bridges);
    let network_display = network.as_deref().map(network_display_name);

    let room_type_v2 = facts.bridge.as_ref().and_then(BridgeInfo::room_type_v2);
    let personal_filtering_space = room_type_v2 == Some("personal_filtering_space")
        || facts
            .bridge
            .as_ref()
            .and_then(|b| b.channel.as_ref())
            .and_then(|c| c.id.as_deref())
            == Some("__personal_filtering_space__");

    let chat_type = if personal_filtering_space {
        ChatType::Space
    } else {
        match room_type_v2 {
            Some("dm") => ChatType::Dm,
            Some("group_dm") => ChatType::GroupDm,
            _ if facts.is_space || facts.create_type.as_deref() == Some("m.space") => {
                ChatType::Space
            }
            _ if facts.direct_from_account_data => ChatType::Dm,
            // Some bridges omit com.beeper.room_type.v2. A bridged room with a
            // single human counterpart (plus the bridge bot and self) is a DM.
            _ if plausible_dm(facts) => ChatType::Dm,
            _ if !facts.room_id.is_empty() => ChatType::Group,
            _ => ChatType::Unknown,
        }
    };

    let hidden_reason = if chat_type == ChatType::Space {
        Some(HiddenReason::Space)
    } else if facts.exclude_from_timeline {
        Some(HiddenReason::ExcludedFromTimeline)
    } else if is_bridge_bot_room(facts) {
        Some(HiddenReason::BridgeBotDm)
    } else if is_empty_room(facts) {
        Some(HiddenReason::EmptyRoom)
    } else {
        None
    };

    let tags = facts
        .tag_event
        .as_ref()
        .map(TagsFacts::from_content)
        .unwrap_or_default();
    let inbox = compute(
        facts.inbox_done.as_ref(),
        facts.marked_unread.as_ref(),
        &tags,
        facts.mute.as_ref(),
        facts.unread_messages,
        facts.highlights,
        now_ms,
    );

    RoomClassification {
        network,
        network_display,
        bridge_id,
        chat_type,
        is_dm: chat_type.is_direct(),
        hidden: hidden_reason.is_some(),
        hidden_reason,
        inbox,
    }
}

/// A management room is a DM whose only non-self members are bridge/service bots.
fn is_bridge_bot_room(facts: &RoomFacts) -> bool {
    let bridge_bot = facts.bridge.as_ref().and_then(|b| b.bridgebot.as_deref());
    let others: Vec<&MemberFacts> = facts.members.iter().filter(|m| !m.is_self).collect();
    if others.is_empty() {
        return false;
    }
    let all_service = others
        .iter()
        .all(|m| Some(m.user_id.as_str()) == bridge_bot || looks_like_service_user(&m.user_id));
    if !all_service {
        return false;
    }
    // Beeper's own system rooms have no bridge. A bridged room backed only by the
    // bridge bot can still be a real chat (e.g. a WhatsApp channel), so only hide
    // it when the bridge did not publish a remote chat name.
    let has_bridge_channel_name = facts
        .bridge
        .as_ref()
        .and_then(|b| b.channel.as_ref())
        .and_then(|c| c.displayname.as_deref())
        .is_some_and(|n| !n.trim().is_empty());
    facts.bridge.is_none() || !has_bridge_channel_name
}

fn plausible_dm(facts: &RoomFacts) -> bool {
    if facts.bridge.is_none() || facts.joined_members > 3 {
        return false;
    }
    let humans = facts
        .members
        .iter()
        .filter(|m| !m.is_self && !looks_like_service_user(&m.user_id))
        .count();
    humans == 1
}

/// A leftover shell room: explicitly named "Empty Room" (Beeper creates these
/// for aborted DM portals) or a nameless room with only the user in it.
fn is_empty_room(facts: &RoomFacts) -> bool {
    if facts.name.as_deref() == Some("Empty Room") {
        return true;
    }
    facts.name.is_none() && facts.joined_members <= 1 && facts.members.iter().all(|m| m.is_self)
}

/// Resolve the network from (in order): `m.bridge.protocol.id`, ghost user IDs,
/// then the bridge bot's user ID. Returns `(raw bridge id, normalised network)`.
pub fn detect_network(
    facts: &RoomFacts,
    known_bridges: &[String],
) -> (Option<String>, Option<String>) {
    if let Some(id) = facts.bridge.as_ref().and_then(BridgeInfo::protocol_id) {
        let net = normalize_network_id(id);
        if !net.is_empty() {
            return (Some(id.to_owned()), Some(net));
        }
    }

    if let Some((raw, net)) = ghost_network(facts, known_bridges) {
        return (Some(raw), Some(net));
    }

    if let Some(bot) = facts.bridge.as_ref().and_then(|b| b.bridgebot.as_deref()) {
        let lp = localpart(bot).to_ascii_lowercase();
        if let Some(stripped) = lp.strip_suffix("bot")
            && !stripped.is_empty()
        {
            let net = normalize_network_id(stripped);
            if is_known_network(&net, known_bridges) {
                return (Some(stripped.to_owned()), Some(net));
            }
        }
    }

    (None, None)
}

fn ghost_network(facts: &RoomFacts, known_bridges: &[String]) -> Option<(String, String)> {
    // Longest prefix wins, so `gmessages` beats `gvoice`-style accidents.
    let mut best: Option<(usize, String, String)> = None;
    for member in facts.members.iter().filter(|m| !m.is_self) {
        let lp = localpart(&member.user_id).to_ascii_lowercase();
        let Some((prefix, _rest)) = lp.split_once('_') else {
            continue;
        };
        for candidate in network_candidates(known_bridges) {
            if prefix == candidate.raw {
                let score = candidate.raw.len();
                if best.as_ref().is_none_or(|(s, _, _)| score > *s) {
                    best = Some((score, candidate.raw.to_owned(), candidate.net.clone()));
                }
            }
        }
    }
    best.map(|(_, raw, net)| (raw, net))
}

struct NetworkCandidate {
    raw: String,
    net: String,
}

fn network_candidates(known_bridges: &[String]) -> Vec<NetworkCandidate> {
    let mut out: Vec<NetworkCandidate> = Vec::new();
    let mut push = |raw: &str| {
        let raw_lower = raw.trim().to_ascii_lowercase();
        let raw_base = raw_lower
            .strip_prefix("local-")
            .unwrap_or(&raw_lower)
            .split('.')
            .next()
            .unwrap_or(&raw_lower)
            .to_owned();
        if raw_base.is_empty() {
            return;
        }
        let net = normalize_network_id(&raw_base);
        if !out.iter().any(|c| c.raw == raw_base) {
            out.push(NetworkCandidate { raw: raw_base, net });
        }
    };
    for id in KNOWN_BRIDGE_IDS {
        push(id);
    }
    for id in known_bridges {
        push(id);
    }
    out
}

fn is_known_network(net: &str, known_bridges: &[String]) -> bool {
    network_candidates(known_bridges)
        .iter()
        .any(|c| c.net == net)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts(v: serde_json::Value) -> RoomFacts {
        serde_json::from_value(v).expect("valid RoomFacts fixture")
    }

    const NOW: i64 = 1_800_000_000_000;

    fn known() -> Vec<String> {
        vec![
            "whatsapp".into(),
            "telegram".into(),
            "signal".into(),
            "imessagego".into(),
        ]
    }

    #[test]
    fn bridge_protocol_gives_network_and_dm_type() {
        let f = facts(json!({
            "room_id": "!a:beeper.local",
            "name": "Jane",
            "bridge": {
                "bridgebot": "@whatsappbot:beeper.com",
                "protocol": {"id": "whatsapp", "displayname": "WhatsApp"},
                "channel": {"id": "15551234567"},
                "com.beeper.room_type.v2": "dm"
            },
            "members": [
                {"user_id": "@me:beeper.com", "is_self": true, "membership": "join"},
                {"user_id": "@whatsapp_15551234567:beeper.com", "membership": "join"}
            ],
            "unread_messages": 3
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.network.as_deref(), Some("whatsapp"));
        assert_eq!(c.network_display.as_deref(), Some("WhatsApp"));
        assert_eq!(c.chat_type, ChatType::Dm);
        assert!(c.is_dm);
        assert!(!c.hidden);
        assert!(c.inbox.is_unread);
        assert!(c.in_inbox());
    }

    #[test]
    fn ghost_prefix_detects_network_without_room_state() {
        let f = facts(json!({
            "room_id": "!b:beeper.local",
            "members": [
                {"user_id": "@me:beeper.com", "is_self": true},
                {"user_id": "@signal_abcdef:beeper.com", "membership": "join"},
                {"user_id": "@signal_xyz:beeper.com", "membership": "join"}
            ],
            "direct_from_account_data": true
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.network.as_deref(), Some("signal"));
        assert_eq!(c.chat_type, ChatType::Dm);
    }

    #[test]
    fn imessage_implementation_id_normalises() {
        let f = facts(json!({
            "room_id": "!c:beeper.local",
            "bridge": {
                "protocol": {"id": "imessagego"},
                "com.beeper.room_type.v2": "group_dm"
            }
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.network.as_deref(), Some("imessage"));
        assert_eq!(c.chat_type, ChatType::GroupDm);
        assert!(!c.is_dm);
    }

    #[test]
    fn space_is_hidden() {
        let f = facts(json!({
            "room_id": "!space:beeper.com",
            "is_space": true,
            "bridge": {
                "protocol": {"id": "telegram"},
                "channel": {"id": "__personal_filtering_space__"},
                "com.beeper.room_type.v2": "personal_filtering_space"
            }
        }));
        let c = classify(&f, &known(), NOW);
        assert!(c.hidden);
        assert_eq!(c.hidden_reason, Some(HiddenReason::Space));
        assert_eq!(c.chat_type, ChatType::Space);
        assert!(!c.in_inbox());
    }

    #[test]
    fn bridge_bot_management_room_is_hidden() {
        let f = facts(json!({
            "room_id": "!mgmt:beeper.local",
            "name": "Telegram bridge bot",
            "bridge": {"bridgebot": "@telegrambot:beeper.com", "protocol": {"id": "telegram"}},
            "members": [
                {"user_id": "@me:beeper.com", "is_self": true},
                {"user_id": "@telegrambot:beeper.com", "membership": "join"}
            ]
        }));
        let c = classify(&f, &known(), NOW);
        assert!(c.hidden);
        assert_eq!(c.hidden_reason, Some(HiddenReason::BridgeBotDm));
    }

    #[test]
    fn bot_only_channel_with_remote_name_is_not_hidden() {
        let f = facts(json!({
            "room_id": "!nyt:beeper.local",
            "bridge": {
                "bridgebot": "@whatsappbot:beeper.local",
                "protocol": {"id": "whatsapp"},
                "channel": {"displayname": "News Digest"}
            },
            "members": [
                {"user_id": "@me:beeper.com", "is_self": true},
                {"user_id": "@whatsappbot:beeper.local"}
            ]
        }));
        let c = classify(&f, &known(), NOW);
        assert!(!c.hidden);
        assert_eq!(c.network.as_deref(), Some("whatsapp"));
    }

    #[test]
    fn normal_dm_with_ghost_is_not_hidden() {
        let f = facts(json!({
            "room_id": "!d:beeper.local",
            "bridge": {"bridgebot": "@telegrambot:beeper.com", "protocol": {"id": "telegram"},
                       "com.beeper.room_type.v2": "dm"},
            "members": [
                {"user_id": "@me:beeper.com", "is_self": true},
                {"user_id": "@telegram_42:beeper.com", "membership": "join"}
            ]
        }));
        let c = classify(&f, &known(), NOW);
        assert!(!c.hidden);
        assert!(c.is_dm);
    }

    #[test]
    fn excluded_from_timeline_is_hidden() {
        let f = facts(json!({
            "room_id": "!e:beeper.com",
            "exclude_from_timeline": true,
            "bridge": {"protocol": {"id": "slackgo"}, "com.beeper.room_type.v2": "group"}
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.hidden_reason, Some(HiddenReason::ExcludedFromTimeline));
        assert_eq!(c.network.as_deref(), Some("slack"));
    }

    #[test]
    fn m_direct_makes_a_plain_room_a_dm() {
        let f = facts(json!({
            "room_id": "!f:beeper.com",
            "direct_from_account_data": true
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.chat_type, ChatType::Dm);
        assert!(c.network.is_none());
    }

    #[test]
    fn archived_and_pinned_read_from_fixture_events() {
        let f = facts(json!({
            "room_id": "!g:beeper.local",
            "bridge": {"protocol": {"id": "whatsapp"}, "com.beeper.room_type.v2": "dm"},
            "tag_event": {"tags": {"m.favourite": {"order": 0.5}}},
            "inbox_done": {"updated_ts": 1000, "at_order": 4},
            "marked_unread": {"unread": true, "ts": 2000},
            "mute": {"muted_until": -1},
            "unread_messages": 7
        }));
        let c = classify(&f, &known(), NOW);
        assert!(c.inbox.pinned);
        assert!(!c.inbox.archived); // marked unread after archive
        assert!(c.inbox.muted);
        assert_eq!(c.inbox.unread_messages, 7);
    }

    #[test]
    fn unknown_network_display_falls_back_to_capitalised_id() {
        assert_eq!(network_display_name("zulip"), "Zulip");
    }

    #[test]
    fn beeper_service_rooms_are_hidden() {
        // Beeper system rooms are DMs with the hungryserv bot (`@:beeper.local`).
        let f = facts(json!({
            "room_id": "!reminders:beeper.local",
            "name": "Reminders",
            "members": [
                {"user_id": "@jonmast:beeper.com", "is_self": true},
                {"user_id": "@:beeper.local", "display_name": "Hungry bot"}
            ],
            "joined_members": 2
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.hidden_reason, Some(HiddenReason::BridgeBotDm));
    }

    #[test]
    fn empty_shell_rooms_are_hidden_but_note_to_self_is_not() {
        let empty = facts(json!({
            "room_id": "!shell:beeper.com",
            "name": "Empty Room",
            "joined_members": 1,
            "members": [{"user_id": "@me:beeper.com", "is_self": true}]
        }));
        assert_eq!(
            classify(&empty, &known(), NOW).hidden_reason,
            Some(HiddenReason::EmptyRoom)
        );

        let note = facts(json!({
            "room_id": "!note:beeper.com",
            "name": "Note to self",
            "joined_members": 1,
            "members": [{"user_id": "@me:beeper.com", "is_self": true}]
        }));
        assert!(!classify(&note, &known(), NOW).hidden);
    }

    #[test]
    fn bridged_one_to_one_without_room_type_is_a_dm() {
        let f = facts(json!({
            "room_id": "!li:beeper.local",
            "bridge": {"protocol": {"id": "linkedin"}, "channel": {"displayname": "Alex Doe"}},
            "joined_members": 3,
            "members": [
                {"user_id": "@me:beeper.com", "is_self": true},
                {"user_id": "@linkedinbot:beeper.local"},
                {"user_id": "@linkedin_14084:beeper.local", "display_name": "Alex Doe"}
            ]
        }));
        let c = classify(&f, &known(), NOW);
        assert_eq!(c.chat_type, ChatType::Dm);
        assert_eq!(c.network.as_deref(), Some("linkedin"));
    }
}
