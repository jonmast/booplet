//! Bridge inventory from `com.beeper.bridge_state` (and the /whoami fallback).
//!
//! Rules copied from Beeper's own clients: only bridges whose bridgeState is
//! RUNNING are shown, and logins in DELETED/LOGGED_OUT are skipped.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const BRIDGE_STATE_EVENT: &str = "com.beeper.bridge_state";

/// Bridge IDs/prefixes we can recognise in ghost user IDs even before bridge
/// state has been parsed.
pub const KNOWN_BRIDGE_IDS: &[&str] = &[
    "whatsapp",
    "whatsappgo",
    "telegram",
    "telegramgo",
    "signal",
    "imessage",
    "imessagego",
    "imessagecloud",
    "gmessages",
    "gvoice",
    "discord",
    "discordgo",
    "slack",
    "slackgo",
    "facebook",
    "facebookgo",
    "instagram",
    "instagramgo",
    "twitter",
    "linkedin",
    "googlechat",
    "meta",
    "hungryserv",
    "beeper",
];

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BridgeStateContent {
    #[serde(default)]
    pub bridges: BTreeMap<String, BridgeEntry>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BridgeEntry {
    #[serde(default, rename = "bridgeState")]
    pub bridge_state: BridgeRunState,
    #[serde(default, rename = "remoteState")]
    pub remote_state: BTreeMap<String, BridgeRemoteState>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BridgeRunState {
    #[serde(default, rename = "stateEvent")]
    pub state_event: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default, rename = "bridgeType")]
    pub bridge_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BridgeRemoteState {
    #[serde(default, rename = "state_event")]
    pub state_event: String,
    #[serde(default, rename = "remote_profile")]
    pub remote_profile: Option<RemoteProfile>,
    #[serde(default, rename = "user_action")]
    pub user_action: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct RemoteProfile {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "display_name")]
    pub display_name: Option<String>,
    #[serde(default, rename = "displayName")]
    pub display_name_camel: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default, rename = "avatar_url")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BridgeSummary {
    pub bridge_id: String,
    pub network: String,
    pub network_display: String,
    pub state: String,
    pub login_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BridgeAccount {
    pub bridge_id: String,
    pub network: String,
    pub network_display: String,
    pub login_id: String,
    pub state: String,
    pub display_name: Option<String>,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
    pub user_action: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BridgeInventory {
    /// The Beeper Matrix account itself (`hungryserv`).
    pub matrix: Option<BridgeSummary>,
    pub bridges: Vec<BridgeSummary>,
    pub accounts: Vec<BridgeAccount>,
    pub source: BridgeStateSource,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BridgeStateSource {
    AccountData,
    Whoami,
    #[default]
    None,
}

impl std::fmt::Display for BridgeStateSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeStateSource::AccountData => write!(f, "account_data"),
            BridgeStateSource::Whoami => write!(f, "whoami"),
            BridgeStateSource::None => write!(f, "none"),
        }
    }
}

impl BridgeInventory {
    pub fn from_content(content: &BridgeStateContent, source: BridgeStateSource) -> Self {
        let mut inv = Self {
            source,
            ..Default::default()
        };
        for (bridge_id, entry) in &content.bridges {
            let state = entry.bridge_state.state_event.to_ascii_uppercase();
            let network = normalize_network_id(bridge_id);
            let summary = BridgeSummary {
                bridge_id: bridge_id.clone(),
                network: network.clone(),
                network_display: network_display_name(&network),
                state: if state.is_empty() {
                    "UNKNOWN".into()
                } else {
                    state.clone()
                },
                login_count: 0,
            };

            if state != "RUNNING" {
                // Keep the summary so a disconnected network is still visible in
                // an accounts screen, but expose no logins.
                if bridge_id == "hungryserv" {
                    inv.matrix = Some(summary);
                } else {
                    inv.bridges.push(summary);
                }
                continue;
            }

            if bridge_id == "hungryserv" {
                inv.matrix = Some(summary);
                continue;
            }

            let mut summary = summary;
            for (login_id, remote) in &entry.remote_state {
                let remote_state = remote.state_event.to_ascii_uppercase();
                if remote_state == "DELETED" || remote_state == "LOGGED_OUT" {
                    continue;
                }
                let profile = remote.remote_profile.as_ref();
                let display_name = profile.and_then(profile_display_name);
                let avatar_url =
                    profile.and_then(|p| p.avatar_url.clone().or_else(|| p.avatar.clone()));
                let username = profile.and_then(|p| p.username.clone());
                summary.login_count += 1;
                inv.accounts.push(BridgeAccount {
                    bridge_id: bridge_id.clone(),
                    network: network.clone(),
                    network_display: network_display_name(&network),
                    login_id: login_id.clone(),
                    state: if remote_state.is_empty() {
                        "UNKNOWN".into()
                    } else {
                        remote_state
                    },
                    display_name,
                    username,
                    avatar_url,
                    user_action: remote.user_action.clone(),
                    message: remote.message.clone(),
                });
            }
            inv.bridges.push(summary);
        }
        inv.bridges.sort_by(|a, b| a.network.cmp(&b.network));
        inv.accounts.sort_by(|a, b| {
            a.network
                .cmp(&b.network)
                .then_with(|| a.login_id.cmp(&b.login_id))
        });
        inv
    }

    /// Bridge IDs usable for ghost-prefix detection.
    pub fn bridge_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.accounts.iter().map(|a| a.bridge_id.clone()).collect();
        ids.extend(self.bridges.iter().map(|b| b.bridge_id.clone()));
        ids.sort();
        ids.dedup();
        ids
    }
}

fn profile_display_name(p: &RemoteProfile) -> Option<String> {
    p.name
        .clone()
        .or_else(|| p.display_name.clone())
        .or_else(|| p.display_name_camel.clone())
        .filter(|s| !s.trim().is_empty())
}

/// Parse the raw content of `com.beeper.bridge_state`.
pub fn parse_bridge_state(value: &serde_json::Value) -> Option<BridgeStateContent> {
    serde_json::from_value(value.clone()).ok()
}

/// Normalise a bridge ID: strip local- prefix and slack-style `.team` suffix,
/// lower-case, and map bridge implementation names onto network names.
pub fn normalize_network_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let lower = lower.strip_prefix("local-").unwrap_or(&lower);
    let base = lower.split('.').next().unwrap_or(lower);
    match base {
        "whatsappgo" => "whatsapp",
        "telegramgo" => "telegram",
        "discordgo" => "discord",
        "slackgo" => "slack",
        "facebookgo" => "facebook",
        "instagramgo" => "instagram",
        "imessagego" | "imessagecloud" => "imessage",
        // Google Messages exposes separate SMS and RCS bridge instances.
        "gmessages-sms" | "gmessages-rcs" => "gmessages",
        "hungryserv" => "beeper",
        "twittergo" => "twitter",
        other => other,
    }
    .to_owned()
}

pub fn network_display_name(network: &str) -> String {
    match network {
        "beeper" => "Beeper",
        "whatsapp" => "WhatsApp",
        "telegram" => "Telegram",
        "signal" => "Signal",
        "imessage" => "iMessage",
        "gmessages" => "Google Messages",
        "gvoice" => "Google Voice",
        "discord" => "Discord",
        "slack" => "Slack",
        "facebook" => "Facebook",
        "instagram" => "Instagram",
        "twitter" => "Twitter/X",
        "linkedin" => "LinkedIn",
        "googlechat" => "Google Chat",
        "meta" => "Meta",
        "" => "Unknown",
        other => {
            // Capitalise the first ASCII letter, leave the rest alone.
            let mut chars = other.chars();
            return match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Unknown".to_owned(),
            };
        }
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> serde_json::Value {
        json!({
          "bridges": {
            "hungryserv": {
              "bridgeState": { "stateEvent": "RUNNING" },
              "remoteState": {}
            },
            "whatsapp": {
              "bridgeState": { "stateEvent": "RUNNING" },
              "remoteState": {
                "1": {
                  "state_event": "CONNECTED",
                  "remote_profile": {
                    "name": "Jane Doe",
                    "avatar": "mxc://beeper.com/abc",
                    "username": "janedoe"
                  }
                },
                "2": {
                  "state_event": "BAD_CREDENTIALS",
                  "remote_profile": { "name": "Old Phone" },
                  "user_action": "RELOGIN",
                  "message": "Please reconnect"
                },
                "3": { "state_event": "LOGGED_OUT" }
              }
            },
            "signal": {
              "bridgeState": { "stateEvent": "BRIDGE_UNREACHABLE" },
              "remoteState": {
                "x": { "state_event": "CONNECTED" }
              }
            },
            "slackgo.TEAM-USER": {
              "bridgeState": { "stateEvent": "RUNNING" },
              "remoteState": {
                "T1": {
                  "state_event": "CONNECTED",
                  "remote_profile": { "display_name": "Work Slack" }
                }
              }
            },
            "telegram": {
              "bridgeState": { "stateEvent": "RUNNING" },
              "remoteState": { "9": { "state_event": "DELETED" } }
            }
          }
        })
    }

    #[test]
    fn parses_running_bridges_and_skips_dead_logins() {
        let content = parse_bridge_state(&fixture()).expect("valid fixture");
        let inv = BridgeInventory::from_content(&content, BridgeStateSource::AccountData);
        assert_eq!(
            inv.matrix.as_ref().map(|m| m.bridge_id.as_str()),
            Some("hungryserv")
        );
        assert!(inv.accounts.iter().any(|a| a.login_id == "1"));
        assert!(inv.accounts.iter().any(|a| a.login_id == "2"));
        assert!(!inv.accounts.iter().any(|a| a.login_id == "3"));
        assert!(!inv.accounts.iter().any(|a| a.bridge_id == "telegram"));
        // Non-running bridge still appears as a summary, without logins.
        let signal = inv
            .bridges
            .iter()
            .find(|b| b.bridge_id == "signal")
            .unwrap();
        assert_eq!(signal.state, "BRIDGE_UNREACHABLE");
        assert_eq!(signal.login_count, 0);
        // Slack-style multi-workspace bridge ID normalises to Slack.
        assert!(inv.accounts.iter().any(|a| a.network == "slack"
            && a.login_id == "T1"
            && a.display_name.as_deref() == Some("Work Slack")));
    }

    #[test]
    fn network_normalisation() {
        assert_eq!(normalize_network_id("imessagego"), "imessage");
        assert_eq!(normalize_network_id("local-whatsapp"), "whatsapp");
        assert_eq!(normalize_network_id("slackgo.TEAM-USER"), "slack");
        assert_eq!(normalize_network_id("gmessages"), "gmessages");
        assert_eq!(network_display_name("gmessages"), "Google Messages");
    }
}
