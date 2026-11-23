//! The forward picker (booplet-njt): choose a chat and send a copy of a
//! message there.
//!
//! The content is shaped by `booplet_ui_model::forward` (relations and the
//! reply fallback removed; media keeps the source `url`/`file`, so nothing is
//! re-uploaded). This module is the picker state and the pure target list: the
//! recent chats first, a case-insensitive name filter, and the target room's
//! `com.beeper.room_features` reason when the content type is not accepted.
//!
//! One [`ForwardPicker`] value groups the open sheet's state, so a chat switch,
//! Escape and a missing source message close it through one function, matching
//! [`crate::timeline_menu::Menus`].

use booplet_ui_model::forward::ForwardContent;
use booplet_ui_model::model::{Chat, Media, Msg, Network, Tick};
use rune::{TextEdit, Tx};

use crate::app::AppState;
use crate::keys::ForwardInputKey;

/// How many targets the sheet draws. The field filters a 1,000-chat account;
/// a scrolling list is not needed for the recent-first window.
pub const MAX_ROWS: usize = 12;

/// The forward picker's messages. Every change goes through `AppMsg::Forward`.
#[derive(Debug, Clone)]
pub enum ForwardMsg {
    /// Open for one message id (the menu item's action).
    Open(String),
    Close,
    /// The filter field changed: reset the highlight.
    Changed,
    /// ↑/↓ over the visible targets.
    Move(i32),
    /// Click a target row by its visible index.
    Pick(usize),
    /// Enter: forward to the highlighted target.
    Accept,
}

/// One row the picker can draw and Enter can act on.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub chat_id: String,
    pub name: String,
    pub network: Network,
    /// Why this target cannot take the content, or `None` when it can.
    pub reason: Option<&'static str>,
}

impl Target {
    pub fn enabled(&self) -> bool {
        self.reason.is_none()
    }
}

/// The picker's state. `Default` is closed and empty.
pub struct ForwardPicker {
    pub open: bool,
    /// The source message's id, for the toast and for pruning.
    pub msg_id: Option<String>,
    /// The already-shaped content. Kept here rather than re-read from the
    /// timeline on every frame: a live diff can replace the row while the
    /// sheet is open, and the picker must still forward what the user chose.
    pub content: Option<ForwardContent>,
    pub query: TextEdit,
    pub active: usize,
}

impl Default for ForwardPicker {
    fn default() -> Self {
        Self {
            open: false,
            msg_id: None,
            content: None,
            query: TextEdit::new(""),
            active: 0,
        }
    }
}

impl ForwardPicker {
    pub fn begin(&mut self, msg_id: impl Into<String>, content: ForwardContent) {
        self.open = true;
        self.msg_id = Some(msg_id.into());
        self.content = Some(content);
        self.query = TextEdit::new("");
        self.query.focused = true;
        self.active = 0;
    }

    pub fn close(&mut self) {
        *self = ForwardPicker::default();
    }

    /// The visible targets, recent chats first, then inbox order.
    ///
    /// A recent chat keeps its MRU position even when it is pinned or archived
    /// in the inbox list; the rest follow the inbox's own order. The query is a
    /// case-insensitive substring of the chat name (the same rule the switcher
    /// uses for its rows), so a person's name is enough to find a group.
    pub fn rows(&self, chats: &[Chat], recent: &[String]) -> Vec<Target> {
        let needle = self.query.text.trim().to_lowercase();
        let rank = |id: &str| recent.iter().position(|recent_id| recent_id == id);
        let mut order: Vec<(usize, usize, &Chat)> = chats
            .iter()
            .enumerate()
            .filter(|(_, chat)| needle.is_empty() || chat.name.to_lowercase().contains(&needle))
            .map(|(index, chat)| {
                let key = rank(&chat.id).unwrap_or(usize::MAX / 2 + index);
                (key, index, chat)
            })
            .collect();
        order.sort_by_key(|(key, index, _)| (*key, *index));
        let content = self.content.as_ref();
        order
            .into_iter()
            .take(MAX_ROWS)
            .map(|(_, _, chat)| Target {
                chat_id: chat.id.clone(),
                name: chat.name.clone(),
                network: chat.network,
                reason: content.and_then(|content| content.block(&chat.caps)),
            })
            .collect()
    }

    /// The highlighted target, if the list has one.
    pub fn selected<'a>(&self, rows: &'a [Target]) -> Option<&'a Target> {
        rows.get(self.active.min(rows.len().saturating_sub(1)))
    }

    /// Clamp the highlight after the list or the filter changed.
    pub fn clamp(&mut self, len: usize) {
        self.active = self.active.min(len.saturating_sub(1));
    }
}

impl AppState {
    /// The shaped content a row forwards as: the live mapper's copy, or a
    /// body-only stand-in for a mock row. `None` for a row with no message.
    pub fn forward_source(&self, msg: &Msg) -> Option<ForwardContent> {
        msg.forward
            .clone()
            .or_else(|| ForwardContent::from_row(msg))
    }

    /// Why the message menu may not offer Forward, or `None`.
    ///
    /// A read-only build is the only build-wide gate here: the content's
    /// *target* room decides whether this media type is accepted, and that is
    /// the picker's per-row reason. The source room's capabilities do not
    /// apply — the copy is sent somewhere else.
    pub fn forward_block(&self, msg: &Msg) -> Option<&'static str> {
        if !self.can_write() {
            return Some("This build cannot send");
        }
        self.forward_source(msg)
            .is_none()
            .then_some(booplet_ui_model::forward::NO_FORWARD)
    }

    /// The picker's visible targets for the current filter and content.
    pub fn forward_rows(&self) -> Vec<Target> {
        self.forward.rows(&self.chats, &self.recent)
    }

    /// Apply a picker message. Every route (menu item, field, arrows, Return,
    /// Escape) comes through here, so there is one place that opens, filters
    /// and sends.
    pub fn forward_msg(&mut self, msg: ForwardMsg, tx: &mut Tx) {
        use ForwardMsg::*;
        match msg {
            Open(id) => self.open_forward(&id, tx),
            Close => {
                if self.forward.open {
                    self.forward.close();
                    self.composer.focused = true;
                }
            }
            Changed => self.forward.active = 0,
            Move(step) => {
                let n = self.forward_rows().len();
                if n == 0 {
                    self.forward.active = 0;
                    return;
                }
                let next = self.forward.active as i32 + step;
                self.forward.active = next.clamp(0, n as i32 - 1) as usize;
            }
            Pick(index) => {
                self.forward.active = index;
                let rows = self.forward_rows();
                let Some(target) = self.forward.selected(&rows).cloned() else {
                    return;
                };
                self.forward_to(&target, tx);
            }
            Accept => {
                let rows = self.forward_rows();
                let Some(target) = self.forward.selected(&rows).cloned() else {
                    return;
                };
                self.forward_to(&target, tx);
            }
        }
    }

    fn open_forward(&mut self, msg_id: &str, tx: &mut Tx) {
        let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id) else {
            return;
        };
        if let Some(reason) = self.forward_block(msg) {
            self.toast(reason.into());
            return;
        }
        let Some(content) = self.forward_source(msg) else {
            self.toast(booplet_ui_model::forward::NO_FORWARD.into());
            return;
        };
        self.forward.begin(msg_id, content);
        // The menu that opened it is gone; the picker is the only layer.
        self.menus.close();
        self.composer.focused = false;
        tx.focus(ForwardInputKey::raw().as_str(), false);
    }

    /// Send the picked copy: a live `send_raw` request, or the mock's local row.
    fn forward_to(&mut self, target: &Target, tx: &mut Tx) {
        if let Some(reason) = target.reason {
            self.toast(reason.into());
            return;
        }
        if !self.can_write() {
            self.toast("This build cannot send".into());
            return;
        }
        let Some(content) = self.forward.content.clone() else {
            return;
        };
        if self.backend.is_live() {
            if !crate::write_live::submit_forward(&*self.backend, &target.chat_id, &content) {
                self.toast("Could not forward this message — try again".into());
                return;
            }
        } else {
            self.forward_local(&target.chat_id, &content, tx);
        }
        self.toast(format!("Forwarded to {}", target.name));
        self.forward.close();
        self.composer.focused = true;
    }

    /// The mock's forward: a copy of the row sent as this account, appended to
    /// the target's local timeline (and the open one if it is the target).
    fn forward_local(&mut self, target: &str, content: &ForwardContent, tx: &mut Tx) {
        let now = crate::util::now_secs();
        let source_id = self.forward.msg_id.clone();
        let source = source_id
            .as_deref()
            .and_then(|id| self.timeline.iter().find(|m| m.id == id))
            .cloned();
        let mut copy = source.unwrap_or_else(|| {
            Msg::new(
                format!("{target}-forward-{now}"),
                "You",
                content.body().to_owned(),
                true,
                now,
            )
        });
        let seq = self.sent.get(target).map(Vec::len).unwrap_or(0);
        copy.id = format!("{target}-forward-{now}-{seq}");
        copy.sender = "You".to_owned();
        copy.sender_id = None;
        copy.sender_avatar = None;
        copy.body = content.body().to_owned();
        copy.mine = true;
        copy.ts = now;
        copy.day = now.div_euclid(86_400);
        copy.notice = false;
        copy.tick = Tick::Sending;
        copy.fresh = true;
        copy.edited = false;
        copy.redacted = false;
        copy.utd = false;
        copy.reply = None;
        copy.reactions.clear();
        copy.mentions.clear();
        copy.forward = Some(content.clone());
        if !content.is_media() {
            copy.media = Media::None;
            copy.photo = None;
            copy.media_spec = None;
        }
        let id = copy.id.clone();
        let body = content.body().to_owned();
        self.sent
            .entry(target.to_owned())
            .or_default()
            .push(copy.clone());
        self.tick = Some((id, -1.0));
        if target == self.selected {
            self.timeline.push(copy);
            tx.scroll_to_bottom(crate::keys::TimelineKey::raw().as_str());
        }
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == target) {
            let line = booplet_core::roomlist::preview_line(&body, None, true, chat.chat_type());
            chat.preview = crate::util::one_line(&line, 120);
            chat.ts = now;
            chat.unread = 0;
            chat.tick = Tick::Sending;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use booplet_core::features::RoomCapabilities;
    use booplet_ui_model::model::Chat;
    use serde_json::json;

    fn chat(id: &str, name: &str, caps: RoomCapabilities) -> Chat {
        let mut chat = Chat::empty(id, name, Network::Telegram);
        chat.caps = caps;
        chat
    }

    fn picker(content: booplet_ui_model::forward::ForwardContent) -> ForwardPicker {
        let mut picker = ForwardPicker::default();
        picker.begin("m1", content);
        picker
    }

    fn text() -> booplet_ui_model::forward::ForwardContent {
        ForwardContent::from_message(&json!({"msgtype": "m.text", "body": "hello"})).expect("text")
    }

    #[test]
    fn recent_chats_come_first_in_mru_order_then_inbox_order() {
        let chats = vec![
            chat("a", "Ana", RoomCapabilities::default()),
            chat("b", "Ben", RoomCapabilities::default()),
            chat("c", "Cara", RoomCapabilities::default()),
        ];
        let picker = picker(text());
        let rows = picker.rows(&chats, &["c".into(), "a".into()]);
        assert_eq!(
            rows.iter().map(|r| r.chat_id.as_str()).collect::<Vec<_>>(),
            ["c", "a", "b"]
        );
    }

    #[test]
    fn the_filter_is_a_case_insensitive_name_match() {
        let chats = vec![
            chat("a", "Ana Silva", RoomCapabilities::default()),
            chat("b", "Ben Okafor", RoomCapabilities::default()),
        ];
        let mut picker = picker(text());
        picker.query.replace_text("SIL");
        let rows = picker.rows(&chats, &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].chat_id, "a");
        picker.query.replace_text("nobody");
        assert!(picker.rows(&chats, &[]).is_empty());
    }

    #[test]
    fn an_unsupported_media_type_is_greyed_with_its_reason() {
        let video = ForwardContent::from_message(&json!({
            "msgtype": "m.video", "body": "clip.mp4", "url": "mxc://x/clip",
        }))
        .expect("video");
        let chats = vec![
            chat(
                "a",
                "Ana",
                RoomCapabilities::from_features(&json!({
                    "file": {"m.image": {"caption": 2}},
                })),
            ),
            chat("b", "Ben", RoomCapabilities::default()),
        ];
        let picker = picker(video);
        let rows = picker.rows(&chats, &[]);
        assert_eq!(rows[0].reason, Some(booplet_ui_model::forward::NO_VIDEO));
        assert!(!rows[0].enabled());
        assert_eq!(rows[1].reason, None);
        assert!(rows[1].enabled());
    }

    #[test]
    fn the_highlight_clamps_to_the_list() {
        let mut picker = picker(text());
        picker.active = 9;
        picker.clamp(1);
        assert_eq!(picker.active, 0);
        picker.active = 0;
        picker.clamp(0);
        assert_eq!(picker.active, 0);
    }
}
