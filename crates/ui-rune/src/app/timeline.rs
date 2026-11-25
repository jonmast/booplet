//! Opening and paging a room's timeline, and the unread divider (booplet-wz9).
//!
//! Open/visit bookkeeping, the local read floor and divider, back/forward
//! pagination, history reload and the return from a context window. The live
//! adapter does the requests; this module owns the state they move.

use super::*;

impl AppState {
    pub(crate) fn open_timeline(&mut self, id: &str) -> Vec<Msg> {
        let mut rows = if self.backend.is_live() {
            // The live adapter answers with TimelineReset; keep the old rows
            // on screen meanwhile.
            self.backend.request_chat(id);
            Vec::new()
        } else {
            self.backend.open_chat(id)
        };
        if let Some(local) = self.sent.get(id) {
            rows.extend(local.iter().cloned());
            rows.sort_by_key(|m| m.ts);
        }
        rows
    }

    // -- the "New messages" divider -----------------------------------------

    /// Start a fresh visit to the selected chat.
    ///
    /// Membership is decided now and kept for the visit: live rows arrive in
    /// `TimelineReset` and compute it there; the mock's page is already in
    /// `self.timeline`. Either way, rows arriving afterwards never join the
    /// new set.
    pub(crate) fn begin_visit(&mut self) {
        self.divider = None;
        self.divider_chat = None;
        self.load_read_through = None;
        if self.selected.is_empty() || self.backend.is_live() {
            // The live page comes later, with its read position.
            return;
        }
        let read_through = self
            .chat(&self.selected)
            .and_then(|chat| crate::unread_divider::mock_read_through(&self.timeline, chat.unread));
        self.start_divider(self.selected.clone(), read_through);
        self.place_divider();
    }

    /// Freeze the divider's anchor for this visit from the loaded page, the
    /// server's read position and the local floor.
    pub(crate) fn start_divider(&mut self, chat_id: String, read_through: Option<String>) {
        let floor = self.read_floors.get(&chat_id);
        let anchor = crate::unread_divider::anchor(&self.timeline, read_through.as_deref(), floor);
        self.divider = anchor.map(crate::unread_divider::Divider::new);
        self.divider_chat = Some(chat_id);
    }

    /// Put the divider row directly above its anchored event. Removing any old
    /// marker first keeps the model's change indices marker-free.
    pub(crate) fn place_divider(&mut self) {
        let Some(divider) = self.divider.clone() else {
            self.strip_divider();
            return;
        };
        if divider.is_cleared() {
            self.strip_divider();
            return;
        }
        let anchor_id = divider.anchor().to_owned();
        let marker = self
            .timeline
            .iter()
            .position(|msg| msg.id == crate::unread_divider::MARKER_ID);
        let Some(anchor) = self.timeline.iter().position(|msg| msg.id == anchor_id) else {
            self.strip_divider();
            return;
        };
        if marker.is_some_and(|marker| marker + 1 == anchor) {
            return;
        }
        self.strip_divider();
        let at = self
            .timeline
            .iter()
            .position(|msg| msg.id == anchor_id)
            .unwrap_or(anchor);
        self.timeline.insert(
            at.min(self.timeline.len()),
            crate::unread_divider::marker_row(),
        );
    }

    pub(crate) fn strip_divider(&mut self) {
        if let Some(at) = self
            .timeline
            .iter()
            .position(|msg| msg.id == crate::unread_divider::MARKER_ID)
        {
            self.timeline.remove(at);
        }
    }

    /// Sending clears the divider for the rest of the visit; later arrivals
    /// must not bring it back.
    pub(crate) fn clear_divider(&mut self) {
        if let Some(divider) = &mut self.divider {
            divider.clear();
        }
        self.strip_divider();
    }

    /// Remember the newest row this chat has shown. Never moves backwards: a
    /// shorter repaired page must not reopen rows already read.
    pub(crate) fn commit_read_floor(&mut self, chat_id: &str) {
        if chat_id.is_empty() {
            return;
        }
        let Some(floor) = crate::unread_divider::ReadFloor::newest(&self.timeline) else {
            return;
        };
        match self.read_floors.get(chat_id) {
            Some(old) if old.ts >= floor.ts => {}
            _ => {
                self.read_floors.insert(chat_id.to_owned(), floor);
            }
        }
    }
    pub(crate) fn load_older(&mut self) {
        if self.pages >= MAX_PAGES || self.loading_older || self.selected.is_empty() {
            return;
        }
        if self.backend.is_live() {
            self.loading_older = true;
            self.backend.request_older(&self.selected, PAGE);
            return;
        }
        let before = self.timeline.first().map(|m| m.ts).unwrap_or(self.now);
        // `older` answers newest-first (the server's `dir=b` order); the timeline
        // is oldest-first, so the page is reversed before it is prepended.
        let mut rows = self.backend.older(&self.selected, before, PAGE);
        if rows.is_empty() {
            self.loading_older = false;
            return;
        }
        rows.reverse();
        self.timeline.splice(0..0, rows);
        self.pages += 1;
    }

    /// Page a live context window toward the newest messages (booplet-38b). The
    /// SDK's event-focused timeline can paginate forwards, so a reader can keep
    /// going past the window's first page without leaving it; the arriving rows
    /// are ordinary appends. Only a context window has a forward page: the live
    /// tail is already the newest, and a mock jump pages the timeline itself.
    pub(crate) fn load_newer(&mut self) {
        if self.context_hit.is_none() || self.loading_newer || self.selected.is_empty() {
            return;
        }
        if self.context_at_end {
            self.toast("Already at the newest messages in this window".into());
            return;
        }
        if !self.backend.is_live() {
            return;
        }
        self.loading_newer = true;
        self.backend.request_newer(&self.selected, PAGE);
    }

    /// Rebuild the open chat's local event cache and reload its newest page
    /// (booplet-wm1). Local-only: the cache is derived from server history, and
    /// nothing is written to the account. The mock has no cache to clear, so it
    /// simply reopens its fixture page.
    pub(crate) fn reload_history(&mut self, chat_id: &str, tx: &mut Tx) {
        if chat_id != self.selected || chat_id.is_empty() {
            return;
        }
        self.context_hit = None;
        self.pending_context = None;
        self.loading_newer = false;
        self.context_at_end = false;
        self.pages = 0;
        self.loading_older = false;
        self.at_top = false;
        self.show_latest = false;
        if self.backend.is_live() {
            self.backend.reload_history(chat_id);
            self.toast("Reloading this chat's history…".to_string());
        } else {
            self.timeline = self.open_timeline(chat_id);
            self.begin_visit();
            self.toast("History reloaded".to_string());
        }
        tx.settle();
    }

    /// Return from a live context window (a search hit from months ago) to the
    /// chat's newest messages. The mock never opens one — its jump pages the
    /// timeline — so this is the live path; a mock call is a no-op reset.
    pub(crate) fn back_to_latest(&mut self, tx: &mut Tx) {
        if self.context_hit.take().is_none() && self.pending_context.take().is_none() {
            return;
        }
        let chat_id = self.selected.clone();
        self.pending_context = None;
        self.loading_newer = false;
        self.context_at_end = false;
        if chat_id.is_empty() {
            return;
        }
        if self.backend.is_live() {
            // The focused timeline ends and the live one is rebuilt from the
            // event cache; the old rows stay on screen until the reset arrives.
            self.pages = 0;
            self.loading_older = false;
            self.begin_visit();
            self.backend.request_chat(&chat_id);
        } else {
            self.timeline = self.open_timeline(&chat_id);
            self.pages = 0;
            self.begin_visit();
        }
        // The window was read-only; returning to the live chat must put the
        // caret back in a writable composer (the booplet-38b acceptance), not
        // leave the keyboard on nothing.
        if self.can_compose() {
            self.focus_composer(tx);
        }
        tx.settle();
    }
}
