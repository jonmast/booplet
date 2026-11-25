//! Message actions for `AppState` (booplet-wz9).
//!
//! Reactions and their local toggle, keyboard selection and its copy/save/open
//! chords, a search hit's context jump and flash, local delete and retry.

use super::*;

impl AppState {
    pub(crate) fn react(&mut self, chat_id: &str, msg_id: &str, emoji: &str) {
        if !self.can_write() {
            self.toast("Read-only account — reactions are disabled".into());
            return;
        }
        if !self.caps().react {
            self.toast("Reactions are not supported in this chat".into());
            return;
        }
        if chat_id != self.selected {
            return;
        }
        let removing = self.reaction_is_mine(msg_id, emoji);
        // Optimistic: a live-write build shows the toggle immediately; the SDK's
        // aggregation replaces this row when the annotation/redaction lands.
        self.apply_reaction_local(msg_id, emoji);
        if self.backend.is_live() {
            if !crate::write_live::submit_reaction(&*self.backend, chat_id, msg_id, emoji) {
                self.apply_reaction_local(msg_id, emoji);
                self.toast(reaction_failure(removing));
            }
            return;
        }
        // The mock's local toggle is the whole write; it only records that the
        // action happened.
        let _ = self.backend.react(chat_id, msg_id, emoji);
    }

    /// Whether this account already has `emoji` on `msg_id` in the local page.
    pub(crate) fn reaction_is_mine(&self, msg_id: &str, emoji: &str) -> bool {
        self.timeline
            .iter()
            .find(|m| m.id == msg_id)
            .and_then(|m| m.reactions.iter().find(|r| r.emoji == emoji))
            .is_some_and(|r| r.mine)
    }

    /// Apply one reaction toggle to the local page (mock write, live echo).
    pub(crate) fn apply_reaction_local(&mut self, msg_id: &str, emoji: &str) {
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            if let Some(slot) = msg.reactions.iter_mut().find(|r| r.emoji == emoji) {
                if slot.mine {
                    slot.mine = false;
                    slot.count = slot.count.saturating_sub(1);
                    slot.senders.retain(|name| name != "You");
                    if slot.count == 0 {
                        msg.reactions.retain(|r| r.emoji != emoji);
                    }
                } else {
                    slot.mine = true;
                    slot.count += 1;
                    if !slot.senders.iter().any(|name| name == "You") {
                        slot.senders.insert(0, "You".to_string());
                    }
                }
            } else {
                let mut reaction =
                    booplet_ui_model::model::Reaction::new(emoji.to_string(), 1, true);
                reaction.senders.push("You".to_string());
                msg.reactions.push(reaction);
            }
        }
        // The who-reacted list is about one immutable chip: a toggle changes or
        // removes it, so the list closes rather than showing a stale count.
        if self
            .menus
            .reactors
            .as_ref()
            .is_some_and(|r| r.msg_id == msg_id && r.emoji == emoji)
        {
            self.menus.reactors = None;
        }
    }

    /// Copy one message's text, or its first link, to the clipboard. This is a
    /// local read of what is already on screen, so the read-only live account
    /// allows it (GTK's menu did too).
    /// Ctrl+Shift+↑/↓: move the keyboard selection through the loaded timeline.
    /// The pinned action bar (`actions_msg`) is the selection: it shows which
    /// message the chords act on, and the scroll follows it. The composer keeps
    /// focus, so typing a reply after selecting still lands in the draft.
    pub(crate) fn select_message(&mut self, step: i32, tx: &mut Tx) {
        if self.timeline.is_empty() {
            return;
        }
        let at = self
            .actions_msg
            .as_deref()
            .and_then(|id| self.timeline.iter().position(|m| m.id == id));
        let last = self.timeline.len() - 1;
        let next = match at {
            Some(i) => (i as i32 + step).clamp(0, last as i32) as usize,
            // No selection yet: the newest message is the one a reader replies to.
            None => last,
        };
        let Some(msg) = self.timeline.get(next) else {
            return;
        };
        let id = msg.id.clone();
        self.actions_msg = Some(id.clone());
        tx.scroll_into_view(crate::keys::MessageBubbleKey::new(&id).as_str());
    }

    /// The message a keyboard action applies to: the selected one, else the
    /// newest real message.
    pub(crate) fn keyboard_target(&self) -> Option<String> {
        if let Some(id) = self.actions_msg.as_deref()
            && self.timeline.iter().any(|m| m.id == id)
        {
            return Some(id.to_string());
        }
        self.timeline
            .iter()
            .rev()
            .find(|m| !m.notice && !m.redacted)
            .map(|m| m.id.clone())
    }

    /// The selected message's menu (Ctrl+Shift+M): the same menu the Menu key
    /// and a right-click open, anchored to the message, focused on its first
    /// item so arrows and Return walk it.
    pub(crate) fn message_actions(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            return;
        };
        self.actions_msg = Some(id.clone());
        self.update(AppMsg::MessageMenu(Some(id)), tx);
    }

    /// Ctrl+Shift+R: reply to the selected message, else the newest one.
    pub(crate) fn reply_last(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message to reply to".into());
            return;
        };
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        let (sender, excerpt) = (
            if msg.mine {
                "You".to_string()
            } else {
                msg.sender.clone()
            },
            crate::util::one_line(&msg.body, 60),
        );
        self.actions_msg = Some(id.clone());
        self.update(
            AppMsg::ReplyTo {
                sender,
                excerpt,
                msg_id: Some(id),
            },
            tx,
        );
        self.focus_composer(tx);
    }

    /// Ctrl+Shift+C: copy the selected message's text.
    pub(crate) fn copy_selected(&mut self, tx: &mut Tx) {
        match self.keyboard_target() {
            Some(id) => self.copy_message(&id, false, tx),
            None => self.toast("No message selected".into()),
        }
    }

    /// Ctrl+Shift+O: the selected message's picture or clip in the lightbox, or
    /// play/pause its voice note. A message with neither says so.
    pub(crate) fn open_selected_media(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message selected".into());
            return;
        };
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        match msg.media {
            booplet_ui_model::model::Media::Image
            | booplet_ui_model::model::Media::Video
            | booplet_ui_model::model::Media::Sticker => {
                self.update(AppMsg::OpenLightbox(id), tx);
            }
            booplet_ui_model::model::Media::Voice => self.update(
                AppMsg::Media(crate::media_viewer::MediaMsg::VoiceToggle(id)),
                tx,
            ),
            booplet_ui_model::model::Media::File => {
                // The same handler the card and the menu's Save file use, so a
                // keyboard reader reaches the pointer path's outcome exactly.
                crate::file_save::save(self, &id);
            }
            booplet_ui_model::model::Media::None => {
                self.toast("No media on this message".into());
            }
        }
    }

    /// Ctrl+Shift+S: save the selected message's original file (a file
    /// attachment or a voice note's audio) through the one save handler.
    pub(crate) fn save_selected(&mut self) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message selected".into());
            return;
        };
        crate::file_save::save(self, &id);
    }

    /// Ctrl+Shift+H: open the first link the selected message offers.
    pub(crate) fn open_selected_link(&mut self, tx: &mut Tx) {
        let Some(id) = self.keyboard_target() else {
            self.toast("No message selected".into());
            return;
        };
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        match crate::timeline_menu::first_link(msg) {
            Some(url) => {
                let _ = tx.open_url(&url);
            }
            None => self.toast("This message has no link".into()),
        }
    }

    pub(crate) fn copy_message(&mut self, msg_id: &str, link: bool, tx: &mut Tx) {
        let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id) else {
            return;
        };
        let (text, what) = if link {
            match crate::timeline_menu::first_link(msg) {
                Some(url) => (url, "link"),
                None => {
                    self.toast("This message has no link".into());
                    return;
                }
            }
        } else {
            if msg.body.is_empty() {
                self.toast("This message has no text".into());
                return;
            }
            (msg.body.clone(), "text")
        };
        tx.copy(text);
        self.menus.message = None;
        self.toast(format!("Copied {what}"));
    }

    /// Scroll a reply quote's original message into view and ring it. A missing
    /// original (not in the loaded page) is a toast, never a wrong-row action.
    pub(crate) fn jump_to(&mut self, source_id: &str, tx: &mut Tx) {
        let Some(index) = self.timeline.iter().position(|m| m.id == source_id) else {
            return;
        };
        let Some(target) = crate::timeline_rows::jump_target(&self.timeline, index) else {
            self.toast("That message is not in the loaded history".into());
            return;
        };
        let Some(id) = self.timeline.get(target).map(|m| m.id.clone()) else {
            return;
        };
        let key = crate::keys::MessageRowKey::new(&id);
        tx.scroll_center(key.as_str());
        self.flash_message(&id);
    }

    /// Ring `id` for a moment: a reply jump landed on it, and a scene wants the
    /// ring in a still. Public so a scene can show the state a gesture leaves.
    pub fn flash_message(&mut self, id: &str) {
        self.flash = Some(id.to_string());
        self.flash_until = self.last_frame + FLASH_SECS;
    }

    /// Delete a message: the mock marks its row locally (its stand-in for a
    /// redaction); a live-write build sends the redaction and lets the server's
    /// timeline echo clear the row.
    pub(crate) fn delete_locally(&mut self, msg_id: &str) {
        // The network half: a bridge with no redaction capability (gmessages
        // RCS has only `delete_for_me`) refuses before anything is queued.
        if let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id)
            && let Some(reason) = self.delete_block(msg)
        {
            self.toast(reason.into());
            return;
        }
        if self.backend.is_live() {
            if !self.can_write() {
                self.toast("Read-only account — deleting is disabled".into());
                return;
            }
            let chat_id = self.selected.clone();
            if !crate::write_live::submit_delete(&*self.backend, &chat_id, msg_id) {
                self.toast("Could not delete this message — try again".into());
            }
            return;
        }
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            msg.redacted = true;
            msg.body.clear();
            msg.media = booplet_ui_model::model::Media::None;
            msg.photo = None;
            msg.media_spec = None;
            msg.link_preview = None;
            msg.reply = None;
            msg.reactions.clear();
            msg.utd = false;
        }
    }

    /// Retry a failed send: the row walks ◷ → ✓ → ✓✓ → blue ✓✓ again.
    ///
    /// On a live-write build the failed bubble is the SDK's local echo, keyed by
    /// its transaction id; the backend re-queues that exact event (same txn id)
    /// and the timeline reports the new state. The mock restarts its own walk.
    pub(crate) fn retry(&mut self, msg_id: &str) {
        let Some(msg) = self.timeline.iter().find(|m| m.id == msg_id) else {
            return;
        };
        if msg.tick != Tick::Failed {
            return;
        }
        if self.backend.is_live() {
            let chat_id = self.selected.clone();
            let is_media = msg.media != booplet_ui_model::model::Media::None;
            // The row's own content, pills included: the retry's fallback
            // re-queues it, and a mention must keep its rich shape there.
            let outgoing = match self.timeline.iter().find(|m| m.id == msg_id) {
                Some(msg) => {
                    let reply_to = msg.reply.as_ref().and_then(|r| r.event_id.clone());
                    let pills: Vec<booplet_core::mentions::PillRange> = msg
                        .mentions
                        .iter()
                        .filter_map(|mention| {
                            booplet_core::mentions::pill_at(
                                &msg.body,
                                mention.start..mention.end,
                                &mention.user_id,
                            )
                        })
                        .collect();
                    booplet_ui_model::Outgoing::with_mentions(
                        msg.body.clone(),
                        booplet_core::mentions::sorted(pills),
                        reply_to,
                    )
                }
                None => return,
            };
            let accepted = if is_media {
                // The queue holds the attachment's bytes and caption; retrying
                // unwedges that echo, same transaction id, no second upload.
                crate::write_live::retry_attachment(&*self.backend, &chat_id, msg_id)
            } else {
                crate::write_live::retry(&*self.backend, &chat_id, msg_id, &outgoing)
            };
            if !accepted {
                return;
            }
            if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
                msg.tick = Tick::Sending;
            }
            if is_media {
                self.upload = Some((msg_id.to_string(), -1.0));
            }
            self.tick = None;
            return;
        }
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            msg.tick = Tick::Sending;
            self.tick = Some((msg_id.to_string(), -1.0));
        }
    }
}
