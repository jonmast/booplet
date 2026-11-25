//! The backend event channel and room-list application for `AppState`
//! (booplet-wz9).
//!
//! Everything that arrives from a `Backend` — chats, timeline changes, media,
//! saves, search batches, notifications — is applied here. The mock stream's
//! simulated arrival is the one non-backend event in this module.

use super::*;

impl AppState {
    /// The mock stream's one simulated incoming message. Mock-only: a live
    /// window's arrivals are backend events.
    #[cfg(not(feature = "live"))]
    pub(crate) fn stream_tick(&mut self) {
        if self.chats.is_empty() {
            return;
        }
        self.stream_seq += 1;
        let now = crate::util::now_secs();
        let n = self.chats.len().clamp(1, 40);
        let index = ((self.stream_seq as usize) * 13 + 3) % n;
        let chat = self.chats[index].clone();
        let msg = mock::incoming(&chat, self.stream_seq, now);
        let preview = crate::util::one_line(
            &preview_line(
                &msg.body,
                Some(msg.sender.as_str()),
                msg.mine,
                chat.chat_type(),
            ),
            120,
        );
        // Policy first (it only reads the row's muted flag and the open chat), then
        // the row: the toast and the badge tell the same story in one frame.
        let mention = chat.id != self.selected && self.stream_seq % 9 == 0;
        self.notify_message(&chat.id, &msg, mention);
        if chat.id == self.selected {
            self.timeline.push(msg);
        } else if let Some(row) = self.chats.iter_mut().find(|c| c.id == chat.id) {
            row.unread = (row.unread + 1).min(99);
            if self.stream_seq % 9 == 0 {
                row.mention = true;
            }
        }
        if let Some(row) = self.chats.iter_mut().find(|c| c.id == chat.id) {
            row.preview = preview;
            row.ts = now;
        }
        self.chats.sort_by(inbox_order);
        self.now = now;
    }

    pub(crate) fn backend_event(&mut self, event: BackendEvent, tx: &mut Tx) {
        match event {
            BackendEvent::ChatsReset(rows) => self.set_chats(rows),
            BackendEvent::ChatDiffs(diffs) => {
                let mut arrived = false;
                for diff in diffs {
                    match diff {
                        ChatDiff::Reset(rows) => {
                            // Which rows counted as unread before the reset: one
                            // that comes back read was read elsewhere (another
                            // client, or the phone), so its note is stale.
                            let was_unread: Vec<(String, u32)> = self
                                .chats
                                .iter()
                                .filter(|c| c.unread > 0)
                                .map(|c| (c.id.clone(), c.unread))
                                .collect();
                            self.set_chats(rows);
                            for (id, unread) in was_unread {
                                self.withdraw_if_went_read(&id, unread);
                            }
                        }
                        // A chat arriving while the window is open enters at the list's
                        // edge with presence (its row reads `fresh_rows`); a chat that was
                        // already here only changed, so its row must not replay the entrance.
                        ChatDiff::Added(chat) => {
                            if let Some(slot) = self.chats.iter_mut().find(|c| c.id == chat.id) {
                                *slot = chat;
                            } else {
                                self.fresh_rows.insert(chat.id.clone());
                                self.chats.push(chat);
                                arrived = true;
                            }
                            self.chats.sort_by(inbox_order);
                        }
                        ChatDiff::Set(chat) => {
                            let before = self
                                .chats
                                .iter()
                                .find(|c| c.id == chat.id)
                                .map_or(0, |c| c.unread);
                            let id = chat.id.clone();
                            if let Some(slot) = self.chats.iter_mut().find(|c| c.id == chat.id) {
                                *slot = chat;
                            } else {
                                self.chats.push(chat);
                            }
                            self.chats.sort_by(inbox_order);
                            self.withdraw_if_went_read(&id, before);
                        }
                        ChatDiff::Remove(id) => self.chats.retain(|c| c.id != id),
                    }
                }
                // A backend event is not input-caused, so it would land at once
                // (rune's "motion has a cause" rule). An arrival is worth its entrance.
                if arrived {
                    tx.animated();
                }
                self.ensure_visible(tx);
                // A room-list update can be the moment the open chat's avatar
                // URI first becomes known; plan the header photo again.
                self.plan_header_avatar();
            }
            BackendEvent::Accounts(accounts) => self.accounts = accounts,
            BackendEvent::NewChat(event) => {
                self.new_chat_msg(NewChatMsg::Event(event), tx);
            }
            // Genuinely new live messages (booplet-184). The batch's diffs
            // arrived first, so each row is already up to date; the arrival
            // carries everything the policy needs either way.
            BackendEvent::Arrived(arrivals) => {
                for arrival in &arrivals {
                    self.notify_arrival(arrival);
                }
            }
            BackendEvent::SessionReady { account_name } => {
                self.account_name = account_name;
                self.live_error = None;
            }
            BackendEvent::TimelineReadPosition {
                chat_id,
                read_through,
            } => {
                if chat_id == self.selected {
                    self.load_read_through = read_through;
                }
            }
            BackendEvent::TimelineReset { chat_id, rows } => {
                if chat_id != self.selected {
                    return;
                }
                // A live tail replaces whatever view was there (including a
                // context window): the banner and any pending jump are over.
                self.context_hit = None;
                self.pending_context = None;
                self.loading_newer = false;
                self.context_at_end = false;
                let mut rows = rows;
                let page_empty = rows.is_empty();
                if let Some(local) = self.sent.get(&chat_id) {
                    rows.extend(local.iter().cloned());
                    rows.sort_by_key(|m| m.ts);
                }
                self.timeline = rows;
                // The first page of a visit decides which rows are new; a later
                // reset in the same visit is a cache repair and keeps the
                // divider anchored where the load put it.
                //
                // An *empty* first page is a placeholder the live adapter sends
                // at once while a slow history page loads (booplet-wm1). It must
                // not freeze an empty divider membership: the first page that
                // actually lands starts the visit's divider (the `TimelineChanges`
                // arm below).
                let first_page = self.divider_chat.as_deref() != Some(chat_id.as_str());
                let empty_first = first_page && page_empty;
                let read_through = if empty_first {
                    None
                } else {
                    self.load_read_through.take()
                };
                if first_page && !empty_first {
                    self.start_divider(chat_id.clone(), read_through);
                }
                self.place_divider();
                // A whole page arriving is not "new messages": nothing in it
                // animates in.
                self.fresh_after = crate::util::now_secs();
                self.loading_older = false;
                // This page was already there when the chat opened. Rune gives
                // rows new to an existing growth stack a track starting at zero,
                // so without landing them the page unfolds over ~0.4 s: the
                // viewport begins at the top of a short stack, the rows grow,
                // the content overflows, and the pinned end then scrolls down —
                // the upward jitter of booplet-8g2. Settling keeps the mount
                // transitions (nothing snaps or fades) and lands every height,
                // so the pinned viewport is at the newest row on this frame.
                tx.settle();
                self.note_read(tx);
            }
            BackendEvent::TimelineChanges { chat_id, changes } => {
                if chat_id != self.selected {
                    return;
                }
                // The model's change indices are marker-free; take the divider
                // row out, apply, then put it back above its anchored event.
                // A tick-only batch moves no index, so it need not churn the row.
                let positional = changes
                    .iter()
                    .any(|change| !matches!(change, TimelineChange::Tick { .. }));
                if positional {
                    self.strip_divider();
                }
                let mut loaded = false;
                // A replacement is a page, not an arrival: it lands whole for
                // the same reason a TimelineReset does (the cache-repair path
                // sends one, and a timeline restart can too).
                let mut page = false;
                // The live adapter publishes an empty placeholder page while a
                // slow history fetch runs (booplet-wm1); the first real page then
                // arrives as a prepend. That page, not the placeholder, is what
                // decides the visit's unread membership.
                let empty_before = self.timeline.is_empty();
                let mut first_page_landed = false;
                for change in changes {
                    match change {
                        TimelineChange::Replace(rows) => {
                            let non_empty = !rows.is_empty();
                            let mut rows = rows;
                            if let Some(local) = self.sent.get(&chat_id) {
                                rows.extend(local.iter().cloned());
                                rows.sort_by_key(|m| m.ts);
                            }
                            self.timeline = rows;
                            loaded = true;
                            page = true;
                            first_page_landed |= non_empty;
                        }
                        TimelineChange::Insert { at, rows } => {
                            let at = at.min(self.timeline.len());
                            if at == 0 {
                                loaded = true;
                                first_page_landed |= !rows.is_empty();
                            }
                            self.timeline.splice(at..at, rows);
                        }
                        TimelineChange::Remove { at, len } => {
                            let end = (at + len).min(self.timeline.len());
                            if at < end {
                                self.timeline.drain(at..end);
                            }
                        }
                        TimelineChange::Update { at, msg } => {
                            if let Some(slot) = self.timeline.get_mut(at) {
                                *slot = msg;
                            }
                        }
                        TimelineChange::Tick { event_id, tick } => {
                            if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == event_id) {
                                msg.tick = tick;
                            }
                        }
                    }
                }
                if positional {
                    if self.divider_chat.as_deref() != Some(chat_id.as_str())
                        && empty_before
                        && first_page_landed
                    {
                        let read_through = self.load_read_through.take();
                        self.start_divider(chat_id.clone(), read_through);
                    }
                    self.place_divider();
                    // Any page landing in a context window answers the forward
                    // request (the only one such a window makes); the edge event
                    // says when there is nothing newer left.
                    if self.context_hit.is_some() {
                        self.loading_newer = false;
                    }
                }
                if loaded {
                    self.loading_older = false;
                }
                if page {
                    tx.settle();
                }
                self.note_read(tx);
            }
            BackendEvent::Members { chat_id, members } => {
                if chat_id == self.selected {
                    self.members = members;
                    self.plan_member_avatars();
                    // The list may arrive *after* the user typed `@` (the live
                    // fetch is async). Re-sync on the token still before the
                    // caret, not only when a popup was already open.
                    let (_, cursor) = self.composer.range();
                    if crate::mention::active_query(&self.composer.text, cursor).is_some() {
                        self.mention
                            .sync(&self.composer.text, cursor, &self.members);
                        if self.mention.open {
                            self.completion.close();
                        }
                    }
                }
            }
            BackendEvent::Typing { chat_id, names } => {
                if chat_id == self.selected {
                    self.typing.show(names, self.last_frame);
                }
            }
            BackendEvent::TimelineAppend { chat_id, msg } => {
                if chat_id == self.selected {
                    self.timeline.push(msg.clone());
                }
                let chat_type = self
                    .chat(&chat_id)
                    .map(|c| c.chat_type())
                    .unwrap_or(booplet_core::classify::ChatType::Dm);
                let preview = crate::util::one_line(
                    &preview_line(&msg.body, Some(msg.sender.as_str()), msg.mine, chat_type),
                    120,
                );
                if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                    chat.preview = preview;
                    chat.ts = msg.ts;
                    if chat_id != self.selected {
                        chat.unread = (chat.unread + 1).min(99);
                    }
                }
                self.chats.sort_by(inbox_order);
                // The notification policy (P11) runs after the row is updated, so
                // a toast and the badge tell the same story.
                self.notify_message(&chat_id, &msg, false);
                self.note_read(tx);
            }
            BackendEvent::TimelinePrepend { chat_id, rows } => {
                if chat_id == self.selected {
                    self.timeline.splice(0..0, rows);
                    // Older pages are not new: the divider stays on its event.
                    self.place_divider();
                }
                self.loading_older = false;
            }
            BackendEvent::TimelineContext {
                chat_id,
                target,
                rows,
            } => {
                if chat_id != self.selected {
                    return;
                }
                if rows.is_empty() {
                    // The SDK could not fetch a window (the event is gone, the
                    // room is not readable, the build failed): do not strand the
                    // reader in a read-only view with no rows.
                    self.pending_context = None;
                    self.toast("Could not open that message".into());
                    return;
                }
                // A context window is not a visit: the unread divider belongs to
                // the live tail, not to rows from months ago.
                self.divider = None;
                self.divider_chat = Some(chat_id.clone());
                self.context_hit = Some(target.clone());
                self.pending_context = None;
                self.loading_newer = false;
                self.context_at_end = false;
                self.timeline = rows;
                self.loading_older = false;
                self.fresh_after = crate::util::now_secs();
                tx.settle();
                tx.scroll_center(crate::keys::MessageRowKey::new(&target).as_str());
                self.flash_message(&target);
            }
            BackendEvent::TimelineEnd { chat_id, at_end } => {
                if chat_id != self.selected {
                    return;
                }
                self.loading_newer = false;
                // Only a context window has a forward edge to report; a live
                // tail that somehow answers must not retire the banner.
                if self.context_hit.is_some() {
                    self.context_at_end = at_end;
                }
            }
            BackendEvent::HistoryBatch(batch) => {
                if self.apply_history_batch(batch) {
                    tx.settle();
                }
            }
            BackendEvent::MediaBatch(batch) => {
                if self.apply_media_batch(batch) {
                    tx.settle();
                }
            }
            BackendEvent::MessageSearch(batch) => {
                if self.apply_global_batch(batch) {
                    tx.settle();
                }
            }
            BackendEvent::Media { key, bytes } => {
                self.update(AppMsg::MediaLoaded { key, bytes }, tx);
            }
            BackendEvent::MediaFailed { key } => {
                self.update(AppMsg::MediaFailed { key }, tx);
            }
            BackendEvent::SaveProgress {
                key,
                received,
                total,
            } => crate::file_save::progress(self, &key, received, total),
            BackendEvent::SaveFinished { key } => {
                crate::file_save::finished(self, &key);
            }
            BackendEvent::SaveFailed { key, why } => {
                crate::file_save::failed_why(self, &key, &why);
            }
            BackendEvent::Notice(text) => self.toast(text),
            BackendEvent::SendRejected { chat_id, body } => {
                // The send never became an echo: put the text back so a refused
                // live send cannot silently eat the draft (P12).
                if chat_id == self.selected {
                    if self.composer.text.trim().is_empty() {
                        self.composer.replace_text(body);
                        self.composer.focused = true;
                    }
                    // The send had already cleared the stored draft; resync it
                    // with the composer so leaving the chat cannot lose it.
                    self.update(AppMsg::DraftChanged, tx);
                } else {
                    // The user switched away before the refusal: keep the text
                    // as that chat's draft instead of dropping it.
                    self.drafts.insert(chat_id.clone(), body);
                    if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                        chat.draft = true;
                    }
                }
                self.toast("Could not send — your message is back in the composer".into());
            }
            BackendEvent::AttachmentRejected { chat_id, txn } => {
                // The upload refused before any echo: restore the staged row so
                // the file is not lost, and say why in the same fixed sentence
                // the other refusals use.
                if chat_id == self.selected
                    && let Some((pending, staged)) = self.pending_attach.take()
                    && pending == txn
                {
                    self.staged = Some(staged);
                    self.composer.focused = true;
                }
                self.upload = None;
                self.toast("Could not upload — the attachment is still staged".into());
            }
            BackendEvent::ReactionRejected {
                chat_id,
                msg_id,
                emoji,
            } => {
                // The optimistic pill is already on screen: undo exactly that
                // toggle and say it did not go out. A chat switch before the
                // failure has no visible row to correct.
                if chat_id != self.selected {
                    return;
                }
                // The local row still holds the optimistic state: `mine` means
                // the attempt was to add, so the rollback undoes an add.
                let removing = !self.reaction_is_mine(&msg_id, &emoji);
                self.apply_reaction_local(&msg_id, &emoji);
                self.toast(reaction_failure(removing));
            }
            BackendEvent::NeedsLogin(detail) => {
                if self.backend.is_live() {
                    // Live was chosen: no mock behind the sheet. The empty
                    // inbox plus the sign-in step is the whole fallback.
                    self.require_sign_in(Some(
                        detail.unwrap_or_else(|| "Sign in to Beeper".into()),
                    ));
                    return;
                }
                #[cfg(not(feature = "live"))]
                {
                    self.live_error = Some(detail.unwrap_or_else(|| "Sign in to Beeper".into()));
                    self.toast("Live session unavailable — using the mock".into());
                }
            }
            BackendEvent::Auth(event) => {
                self.wizard.live = self.backend.is_live();
                if matches!(event, AuthEvent::NeedsRecovery { .. }) {
                    // Sign-in succeeded but the session starts on the recovery
                    // step: nothing from the previous account may show behind it.
                    self.chats.clear();
                    self.timeline.clear();
                    self.selected.clear();
                    self.account_name.clear();
                    self.live_error = None;
                }
                let effect = self.wizard.auth_event(event);
                self.apply_wizard_effect(effect);
            }
        }
    }

    pub(crate) fn set_chats(&mut self, mut rows: Vec<Chat>) {
        rows.sort_by(inbox_order);
        self.chats = rows;
        if self.selected.is_empty() && !self.chats.is_empty() {
            // A live launch has no rows at construction: pick the chat this
            // store remembers when it is still in the inbox, else the first row
            // (the pinned one).
            let id = self
                .last_chat
                .clone()
                .filter(|id| self.chats.iter().any(|c| &c.id == id))
                .or_else(|| self.chats.first().map(|c| c.id.clone()))
                .unwrap_or_default();
            self.selected = id.clone();
            self.timeline = self.open_timeline(&id);
            self.begin_visit();
            // The launch's own chat is a probe open too: time its first picture.
            self.media_since = Some(std::time::Instant::now());
            self.media_first_painted = false;
        }
        // The room list also carries newly known avatar URIs: re-plan the open
        // chat's header photo even when the selection did not change.
        self.plan_header_avatar();
    }

    /// A row a backend update brought from unread to read was read somewhere
    /// else (Beeper syncs read state across clients): the note asking for
    /// attention is stale (booplet-48e). Reading here is covered by `send_read`
    /// and by opening the chat.
    pub(crate) fn withdraw_if_went_read(&mut self, id: &str, before: u32) {
        if before == 0 {
            return;
        }
        if self.chats.iter().any(|c| c.id == id && c.unread == 0) {
            self.desktop.withdraw(id);
        }
    }
}
