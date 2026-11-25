//! The read policy and typing notices (booplet-9yd) for `AppState` (booplet-wz9).
//!
//! When a chat counts as read (focus, visibility and scroll agree, then a
//! debounce), the monotonic per-chat marker, and the one typing notice a live
//! write build sends while the draft is non-empty.

use super::*;

impl AppState {
    /// Tell the room the user is typing, or that they stopped.
    ///
    /// A live-write build sends at most one notice per [`TYPING_REFRESH_SECS`]
    /// while the draft is non-empty, and one stop notice when it empties, the
    /// chat changes or a message is sent. The privacy switch gates it exactly
    /// like the settings surface promises. Read-only and mock builds do nothing:
    /// the row under the timeline is a received list only.
    pub(crate) fn note_typing(&mut self, typing: bool) {
        if !self.backend.is_live()
            || !self.can_write()
            || !self.settings.privacy.typing
            || !self.caps().typing
        {
            return;
        }
        let now = crate::util::now_secs().max(0) as f64;
        match (typing, &self.typing_sent) {
            (true, Some((chat, at))) => {
                if chat == &self.selected && now - at < TYPING_REFRESH_SECS {
                    return;
                }
                if chat != &self.selected {
                    // A leftover notice for the chat we just left: stop it.
                    let old = chat.clone();
                    crate::write_live::set_typing(&*self.backend, &old, false);
                }
            }
            (false, None) => return,
            _ => {}
        }
        if self.selected.is_empty() {
            return;
        }
        let chat = self.selected.clone();
        if crate::write_live::set_typing(&*self.backend, &chat, typing) {
            self.typing_sent = typing.then_some((chat, now));
        }
    }

    /// The read policy's facts about the window and the open chat right now.
    pub(crate) fn read_conditions(&self) -> crate::read_policy::Conditions {
        crate::read_policy::Conditions {
            focused: self.window_focused,
            visible: self.window_visible,
            // The narrow layout can be showing the inbox *over* the chat; a
            // receipt is for the page the reader is on.
            showing_chat: self.wide() || self.compact_showing_chat(),
            at_bottom: self.at_bottom,
            context: self.context_hit.is_some(),
        }
    }

    /// The newest event the reader has seen: the last visible row, or the
    /// newest row while the pinned viewport is at the end.
    pub(crate) fn read_target(&self) -> Option<usize> {
        crate::read_policy::target(&self.timeline, self.read_visible_end, self.at_bottom)
    }

    /// Start the debounced read marker for the open chat, if the reader is at
    /// its newest event. `tx` schedules the wake that fires it; a pending
    /// marker is kept as-is, because the deadline belongs to the latest event
    /// the reader is looking at.
    pub(crate) fn note_read(&mut self, tx: &mut Tx) {
        if self.read_due.is_some() {
            return;
        }
        if !self.backend.is_live() || !self.can_write() || !self.read_conditions().eligible() {
            return;
        }
        let Some(index) = self.read_target() else {
            return;
        };
        if !self
            .read_sent
            .advances(&self.selected, &self.timeline, index)
        {
            return;
        }
        // The debounce runs on the frame clock (`last_frame`, this frame's `t`
        // while poll runs); the wake is the same clock from the runtime's side.
        let due = self.last_frame + crate::read_policy::DEBOUNCE_SECS;
        self.read_due = Some(due);
        tx.wake_at(due);
    }

    /// Send the read marker for the newest event the reader has seen.
    ///
    /// Called from `poll` when the debounce expires. Everything is re-checked
    /// here, because the reader may have scrolled away, lost focus or switched
    /// chats in the meantime. One marker per newest event: the index is compared
    /// against what this chat already reported, so a tick-only batch, a repaired
    /// page or a chat switched away and back cannot repeat it.
    pub(crate) fn send_read(&mut self) {
        if !self.backend.is_live() || !self.can_write() || !self.read_conditions().eligible() {
            return;
        }
        let Some(index) = self.read_target() else {
            return;
        };
        let Some(row) = self.timeline.get(index) else {
            return;
        };
        let (event_id, ts) = (row.id.clone(), row.ts);
        if !self
            .read_sent
            .advances(&self.selected, &self.timeline, index)
        {
            return;
        }
        // The privacy switch chooses `m.read.private`: it still syncs the
        // position to this account's own devices, but the other side is never
        // told. Default is on, as Beeper ships it.
        let private = !self.settings.privacy.read_receipts;
        if crate::write_live::mark_read(&*self.backend, &self.selected, &event_id, private) {
            self.read_sent.record(&self.selected, &event_id, ts);
            let chat_id = self.selected.clone();
            if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                chat.unread = 0;
                chat.mention = false;
            }
            // Read here: the note that asked for attention is stale (booplet-48e).
            self.desktop.withdraw(&chat_id);
        }
    }

    /// The read policy's clock: one wake while the debounce runs, cancel it the
    /// moment the reader stops looking at the newest event, and fire it when due.
    pub(crate) fn read_tick(&mut self, t: f64, tx: &mut Tx) {
        if self.read_due.is_some() && !self.read_conditions().eligible() {
            self.read_due = None;
        }
        match self.read_due {
            Some(due) if t >= due => {
                self.read_due = None;
                self.send_read();
            }
            Some(due) => tx.wake_at(due),
            None => self.note_read(tx),
        }
    }
}
