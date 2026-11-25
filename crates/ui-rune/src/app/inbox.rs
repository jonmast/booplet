//! Inbox navigation and row actions for `AppState` (booplet-wz9).
//!
//! Recent-chat walking, unread jumps, cursor movement, and the per-chat archive,
//! pin, mute, mark-unread and leave handlers. The live paths hand off through
//! `write_live`; this module only decides what to ask for.

use super::*;

impl AppState {
    /// ⌃⇥ / ⌃⇧⇥: step through the chats actually visited, newest first. A chat that
    /// has since left the inbox (archived, filtered out) is skipped rather than
    /// opened behind the current filter.
    pub(crate) fn cycle_recent(&mut self, step: i32, tx: &mut Tx) {
        let live: Vec<String> = self
            .recent
            .iter()
            .filter(|id| self.chats.iter().any(|c| &c.id == *id))
            .cloned()
            .collect();
        if live.len() < 2 {
            return;
        }
        let n = live.len() as i32;
        let next = (self.recent_at as i32 + step).rem_euclid(n) as usize;
        let Some(id) = live.get(next).cloned() else {
            return;
        };
        self.recent_at = next;
        self.select_inner(&id, tx);
    }

    /// ⌥↑ / ⌥↓: the next/previous chat with unread messages, in inbox order. From a
    /// read chat the first press lands on the newest unread; from an unread chat it
    /// steps on, and wraps. With nothing unread the key says so instead of doing
    /// nothing (GTK's silent no-op).
    pub(crate) fn cycle_unread(&mut self, step: i32, tx: &mut Tx) {
        let unread: Vec<String> = self
            .visible_ids()
            .into_iter()
            .filter(|id| {
                self.chats
                    .iter()
                    .any(|c| &c.id == id && c.unread > 0 && !c.archived)
            })
            .collect();
        if unread.is_empty() {
            self.toast("No unread chats".into());
            return;
        }
        let at = unread.iter().position(|id| *id == self.selected);
        let next = match at {
            Some(i) => ((i as i32 + step).rem_euclid(unread.len() as i32)) as usize,
            None if step > 0 => 0,
            None => unread.len() - 1,
        };
        if let Some(id) = unread.get(next).cloned() {
            self.select(&id, tx);
        }
    }

    /// Ctrl+U: open the newest unread chat of the current filter (Beeper's
    /// "jump to unread"). Inbox order is pinned-first then newest, and an unread
    /// row is what the reader means. With nothing unread the key says so.
    pub(crate) fn jump_unread(&mut self, tx: &mut Tx) {
        let id = self.visible_ids().into_iter().find(|id| {
            self.chats
                .iter()
                .any(|c| &c.id == id && c.unread > 0 && !c.archived)
        });
        match id {
            Some(id) => self.select(&id, tx),
            None => self.toast("No unread chats".into()),
        }
    }

    /// Ctrl+Shift+E: archive every read chat in the Inbox (ux-spec §10's broom),
    /// through the one inbox gate. Pinned chats stay: a pin is a deliberate
    /// keep. The open chat stays selected if it survived; otherwise the list
    /// moves to the next visible row.
    pub(crate) fn archive_all_read(&mut self, tx: &mut Tx) {
        if !self.inbox_writable() {
            return;
        }
        let ids: std::collections::HashSet<String> = self
            .chats
            .iter()
            .filter(|c| !c.archived && !c.pinned && c.unread == 0)
            .map(|c| c.id.clone())
            .collect();
        if ids.is_empty() {
            self.toast("No read chats to archive".into());
            return;
        }
        let mut archived = 0usize;
        for chat in &mut self.chats {
            if !ids.contains(&chat.id) {
                continue;
            }
            if self.backend.is_live()
                && !crate::write_live::submit_archive(&*self.backend, &chat.id, true)
            {
                continue;
            }
            chat.archived = true;
            chat.draft = false;
            self.drafts.remove(&chat.id);
            archived += 1;
        }
        if archived == 0 {
            self.toast("Could not update these chats — try again".into());
            return;
        }
        if ids.contains(&self.selected) {
            self.composer.clear();
        }
        self.chats.sort_by(inbox_order);
        // The open chat may have just left the filter.
        self.ensure_visible(tx);
        self.toast(format!("Archived {archived} read chats"));
    }

    /// Open or close the keyboard shortcut sheet. Focus follows the layer: the
    /// sheet's close button while it is up, the composer (or the switcher's field,
    /// if that is still open underneath) when it goes away.
    pub(crate) fn set_help(&mut self, open: bool, tx: &mut Tx) {
        if self.help == open {
            return;
        }
        self.help = open;
        if open {
            self.composer.focused = false;
            tx.focus(crate::keys::HelpCloseKey::raw().as_str(), false);
        } else if self.switcher_open {
            tx.focus(crate::keys::SwitcherInputKey::raw().as_str(), false);
        } else {
            self.composer.focused = true;
            tx.focus(ComposerKey::raw().as_str(), false);
        }
    }

    pub(crate) fn cycle(&mut self, step: i32, tx: &mut Tx) {
        let visible = self.filtered();
        if visible.is_empty() {
            return;
        }
        let at = visible
            .iter()
            .position(|&i| self.chats[i].id == self.selected)
            .unwrap_or(0) as i32;
        let n = visible.len() as i32;
        let next = (at + step).rem_euclid(n) as usize;
        let id = self.chats[visible[next]].id.clone();
        self.select(&id, tx);
    }

    pub(crate) fn ensure_visible(&mut self, tx: &mut Tx) {
        let visible = self.filtered();
        if visible.is_empty() {
            return;
        }
        if !visible.iter().any(|&i| self.chats[i].id == self.selected) {
            let id = self.chats[visible[0]].id.clone();
            self.select(&id, tx);
        }
    }

    // -- inbox actions -------------------------------------------------------

    /// The one gate for inbox mutations. A `live` build without the `live-write`
    /// feature refuses loudly; a live-write build hands the change to the
    /// backend and updates the row optimistically (the next sync confirms it).
    pub(crate) fn inbox_writable(&mut self) -> bool {
        if self.backend.is_live() && !self.can_write() {
            self.toast("Read-only account — this action is disabled".into());
            return false;
        }
        true
    }

    pub(crate) fn archive_chat(&mut self, id: &str, tx: &mut Tx, keep_open: bool) {
        if !self.inbox_writable() {
            return;
        }
        let Some(pos) = self.chats.iter().position(|c| c.id == id) else {
            return;
        };
        let archived = !self.chats[pos].archived;
        if self.backend.is_live()
            && !crate::write_live::submit_archive(&*self.backend, id, archived)
        {
            self.toast("Could not update this chat — try again".into());
            return;
        }
        self.chats[pos].archived = archived;
        let name = self.chats[pos].name.clone();
        if archived {
            // Beeper clears the draft when a chat is archived (§3.5).
            self.chats[pos].draft = false;
            self.drafts.remove(id);
            if id == self.selected {
                self.composer.clear();
            }
        } else {
            // Back in the Inbox, no longer nagging with a stale badge.
            self.chats[pos].unread = 0;
            self.chats[pos].mention = false;
        }
        self.chats.sort_by(inbox_order);
        if !keep_open {
            self.ensure_visible(tx);
        }
        self.toast(if archived {
            format!("Archived {name}")
        } else {
            format!("Moved {name} to Inbox")
        });
    }

    pub(crate) fn pin_chat(&mut self, id: &str) {
        if !self.inbox_writable() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let pinned = !chat.pinned;
        if self.backend.is_live() && !crate::write_live::submit_pin(&*self.backend, id, pinned) {
            self.toast("Could not update the pin — try again".into());
            return;
        }
        chat.pinned = pinned;
        // A pin starts without an order and sorts after the ordered strip; an
        // unpin drops the old order so a later pin cannot resurrect it.
        chat.favourite_order = None;
        let name = chat.name.clone();
        // Pins sort first, so the row must move immediately.
        self.chats.sort_by(inbox_order);
        self.toast(if pinned {
            format!("Pinned {name}")
        } else {
            format!("Unpinned {name}")
        });
    }

    pub(crate) fn mute_chat(&mut self, id: &str) {
        if !self.inbox_writable() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        let muted = !chat.muted;
        if self.backend.is_live() && !crate::write_live::submit_mute(&*self.backend, id, muted) {
            self.toast("Could not update the mute — try again".into());
            return;
        }
        chat.muted = muted;
        let name = chat.name.clone();
        self.toast(if muted {
            format!("Muted {name}")
        } else {
            format!("Unmuted {name}")
        });
    }

    pub(crate) fn mark_unread(&mut self, id: &str) {
        if !self.inbox_writable() {
            return;
        }
        let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) else {
            return;
        };
        if self.backend.is_live()
            && !crate::write_live::submit_mark_unread(&*self.backend, id, true)
        {
            self.toast("Could not mark the chat unread — try again".into());
            return;
        }
        chat.unread = chat.unread.max(1);
    }

    /// Leave the room: the server starts the leave and the next sync removes the
    /// row. A live-write build hands it to the backend; the mock drops the chat
    /// locally.
    pub(crate) fn leave_chat(&mut self, id: &str, tx: &mut Tx) {
        if self.backend.is_live() && !self.can_write() {
            self.toast("Read-only account — leaving is disabled".into());
            return;
        }
        if self.backend.is_live() && !crate::write_live::submit_leave(&*self.backend, id) {
            self.toast("Could not leave this chat — try again".into());
            return;
        }
        let name = self
            .chat(id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "the chat".into());
        self.chats.retain(|c| c.id != id);
        if self.selected == id {
            self.selected.clear();
            self.timeline.clear();
            self.ensure_visible(tx);
        }
        self.toast(format!("Left {name}"));
    }

    pub(crate) fn cursor_step(&mut self, step: i32, tx: &mut Tx) {
        let ids = self.visible_ids();
        if ids.is_empty() {
            self.cursor = None;
            return;
        }
        let at = self
            .cursor
            .as_deref()
            .and_then(|id| ids.iter().position(|v| v == id))
            .or_else(|| ids.iter().position(|v| *v == self.selected));
        let next = match at {
            Some(i) => (i as i32 + step).clamp(0, ids.len() as i32 - 1) as usize,
            None if step < 0 => ids.len() - 1,
            None => 0,
        };
        self.cursor = ids.get(next).cloned();
        if let Some(id) = self.cursor.clone() {
            tx.scroll_into_view(ChatRowKey::new(&id).as_str());
        }
    }
}
