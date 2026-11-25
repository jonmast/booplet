//! The composer and attachment path for `AppState` (booplet-wz9).
//!
//! Draft, reply/edit mode, the picker and completion popups, submitting, and
//! staging a dropped, pasted or picked attachment before the one upload path
//! hands a row to the backend.

use super::*;

impl AppState {
    /// A printable key typed while the inbox list has focus goes to the
    /// composer, as the GTK pane's list did. The caret and the draft follow, so
    /// the keystroke is not swallowed.
    pub fn type_into_composer(&mut self, text: &str, tx: &mut Tx) {
        if text.is_empty() {
            return;
        }
        let at = self.composer.focus.min(self.composer.text.len());
        self.composer.text.insert_str(at, text);
        self.composer.focus = at + text.len();
        self.composer.anchor = self.composer.focus;
        self.composer.focused = true;
        tx.focus(ComposerKey::raw().as_str(), false);
        self.update(AppMsg::DraftChanged, tx);
    }

    pub(crate) fn send(&mut self, tx: &mut Tx) {
        self.send_with_reply(None, tx);
    }

    /// The composer's send path: text, optionally with a reply quote.
    ///
    /// On a live-write build the Matrix timeline owns the local echo (P12), so
    /// the UI only hands the text over and updates the inbox row; the row's
    /// bubble arrives through the timeline's own diffs as `Sending → Sent →
    /// Failed`. The mock has no timeline thread, so it appends the echo here and
    /// walks the same tick states on its frame clock.
    pub(crate) fn send_with_reply(&mut self, reply: Option<ReplyRef>, tx: &mut Tx) {
        let reply_to = reply.as_ref().and_then(|r| r.event_id.clone());
        let outgoing = self.outgoing(reply_to);
        let body = outgoing.body.clone();
        if body.is_empty() {
            return;
        }
        if !self.can_compose() {
            self.toast("This build cannot send".into());
            return;
        }
        let chat_id = self.selected.clone();
        let Some(chat) = self.selected_chat() else {
            return;
        };
        let chat_type = chat.chat_type();
        let (can_text, can_reply) = (chat.caps.text, chat.caps.reply);
        if !can_text {
            self.toast("This chat does not accept text messages".into());
            return;
        }
        if reply.is_some() && !can_reply {
            self.toast("Replies are not supported in this chat".into());
            return;
        }
        // Sending means the user was in the chat and saw what was there: the
        // visit's "new messages" divider is cleared for good.
        self.clear_divider();
        self.note_typing(false);
        if self.backend.is_live() {
            self.write_live(chat_id, outgoing, chat_type, tx);
            return;
        }
        let now = crate::util::now_secs();
        let seq = self.sent.get(&chat_id).map(|v| v.len()).unwrap_or(0);
        let mut msg = Msg::new(
            format!("{chat_id}-local-{seq}"),
            "You",
            body.clone(),
            true,
            now,
        );
        msg.fresh = true;
        msg.tick = Tick::Sending;
        msg.reply = reply;
        // The mock demonstrates Beeper's swipe-to-reply on a plain send; the live
        // path never invents a relation (a plain live send carries none).
        if msg.reply.is_none()
            && let Some(last) = self.timeline.iter().rev().find(|m| !m.notice && !m.mine)
        {
            msg.reply = Some(ReplyRef {
                sender: last.sender.clone(),
                excerpt: crate::util::one_line(&last.body, 60),
                event_id: Some(last.id.clone()),
            });
        }
        let id = msg.id.clone();
        self.sent
            .entry(chat_id.clone())
            .or_default()
            .push(msg.clone());
        self.timeline.push(msg);
        self.tick = Some((id, -1.0));
        self.now = now;

        let preview = crate::util::one_line(&preview_line(&body, None, true, chat_type), 120);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.preview = preview;
            chat.ts = now;
            chat.unread = 0;
            chat.draft = false;
            chat.tick = Tick::Sending;
        }
        // `write_live` is the only live caller; this branch is the mock, which
        // accepts synchronously and keeps its own echo.
        let _ = self.backend.send(&chat_id, &body);
        self.composer.clear();
        self.clear_draft(&chat_id);
        self.composer.focused = true;
        self.toasts.retain(|t| !t.text.is_empty());
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
    }

    /// Forget the stored draft for `chat_id` once its text has gone out.
    ///
    /// The composer and the per-chat draft map are two copies of the same text:
    /// clearing only the live composer left the map's value behind, so leaving
    /// and re-entering the chat repopulated the composer with the sent message
    /// (booplet-5gs). Both send paths and the attachment caption path call this
    /// after a successful hand-off; a refused send keeps the draft.
    pub(crate) fn clear_draft(&mut self, chat_id: &str) {
        self.drafts.remove(chat_id);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.draft = false;
        }
    }

    /// The live half of [`Self::send_with_reply`]: the SDK makes the echo, so
    /// there is nothing to append. The call site is compiled out unless the
    /// off-by-default `live-write` feature is on (see [`crate::write_live`]).
    pub(crate) fn write_live(
        &mut self,
        chat_id: String,
        outgoing: booplet_ui_model::Outgoing,
        chat_type: booplet_core::classify::ChatType,
        tx: &mut Tx,
    ) {
        let body = outgoing.body.clone();
        if !crate::write_live::submit_outgoing(&*self.backend, &chat_id, &outgoing) {
            self.toast("This build cannot send".into());
            return;
        }
        let now = crate::util::now_secs();
        let preview = crate::util::one_line(&preview_line(&body, None, true, chat_type), 120);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.preview = preview;
            chat.ts = now;
            chat.unread = 0;
            chat.draft = false;
            chat.tick = Tick::Sending;
        }
        self.now = now;
        self.composer.clear();
        self.clear_draft(&chat_id);
        self.composer.focused = true;
        self.toasts.retain(|t| !t.text.is_empty());
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
    }
    pub(crate) fn toggle_picker(&mut self, tx: &mut Tx) {
        if self.picker.open {
            self.close_picker(tx);
            return;
        }
        self.attach_menu = false;
        self.picker.open = true;
        self.picker.active = 0;
        self.picker.query.clear();
        self.completion.close();
        self.mention.close();
        self.focus_composer(tx);
    }

    pub(crate) fn close_picker(&mut self, tx: &mut Tx) {
        self.picker.open = false;
        self.picker.query.clear();
        self.picker.active = 0;
        self.focus_composer(tx);
    }

    /// The composer owns the keyboard whether the picker was opened by a click (which moves
    /// focus to the button) or by a key. Typing must keep filtering the picker.
    pub(crate) fn focus_composer(&mut self, tx: &mut Tx) {
        self.composer.focused = true;
        tx.focus(crate::keys::ComposerKey::raw().as_str(), false);
    }

    /// After the grid changes (filter, category, tone), keep the ring on a cell and in view.
    pub(crate) fn picker_active_changed(&mut self, tx: &mut Tx) {
        self.picker.clamp();
        let key = crate::keys::PickerCellKey::new(self.picker.active.to_string());
        tx.scroll_into_view(key.as_str());
    }

    /// Insert the highlighted cell at the caret. The picker stays open for a second pick;
    /// the query clears so the full grid comes back.
    pub(crate) fn accept_picker(&mut self, tx: &mut Tx) {
        let Some(emoji) = self.picker.active_emoji() else {
            return;
        };
        let glyph = self.picker.glyph(emoji).to_string();
        self.picker.remember(emoji);
        self.composer.insert(&glyph);
        self.picker.query.clear();
        self.picker.active = 0;
        self.picker.group = None;
        self.focus_composer(tx);
    }

    pub(crate) fn compose_changed(&mut self, tx: &mut Tx) {
        // One draft path: the inbox's `Draft:` preview and per-chat drafts stay in step with
        // the emoji work below.
        self.update(AppMsg::DraftChanged, tx);
        if self.picker.open {
            // Typing went to the picker's query, not the draft; nothing to complete.
            self.mention.close();
            return;
        }
        let (start, end) = self.composer.range();
        if start == end
            && let Some((open, close, name)) =
                booplet_core::emoji::complete_token(&self.composer.text, end)
            && let Some(emoji) = booplet_core::emoji::lookup(name)
        {
            // The closing colon completes the token: `:joy:` becomes the glyph plus a space.
            let glyph = self.picker.glyph(emoji).to_string();
            self.picker.remember(emoji);
            let next = self.composer.text[close..].chars().next();
            let text = crate::emoji::insertion(&glyph, next);
            self.composer.set_selection(open, close);
            self.composer.insert(&text);
            self.completion.close();
            self.mention.close();
            return;
        }
        let cursor = end;
        let recents = self.picker.recents.clone();
        self.completion.sync(&self.composer.text, cursor, &recents);
        if self.completion.open {
            // One caret popup at a time; `:` wins while it has a hit.
            self.mention.close();
        } else {
            self.mention
                .sync(&self.composer.text, cursor, &self.members);
        }
    }

    /// Insert the highlighted member as one pill at the caret. The id travels
    /// in the pill, so the send path never re-parses a display name.
    pub(crate) fn accept_mention(&mut self, tx: &mut Tx) {
        let Some(member) = self.mention.current().cloned() else {
            return;
        };
        let (_, cursor) = self.composer.range();
        let Some(trigger) = crate::mention::active_query(&self.composer.text, cursor) else {
            self.mention.close();
            return;
        };
        let next = self.composer.text[cursor..].chars().next();
        self.composer.replace_with_pill(
            trigger.start..cursor,
            member.user_id.clone(),
            &member.name,
        );
        // One space so the next word is not glued to the pill, unless the caret
        // already has whitespace after it. It is outside the pill, so a second
        // Backspace deletes it before the token.
        if next.is_none_or(|c| !c.is_whitespace()) {
            self.composer.insert(" ");
        }
        self.mention.close();
        self.focus_composer(tx);
    }

    /// The composer's draft as one outgoing message, mention pills included.
    ///
    /// `body` is trimmed, so every pill range moves by the trimmed prefix; a
    /// range the body can no longer hold (a bug, or a pill at a trimmed edge)
    /// is dropped rather than sent as a broken anchor.
    pub(crate) fn outgoing(&self, reply_to: Option<String>) -> booplet_ui_model::Outgoing {
        let text = &self.composer.text;
        let body = text.trim().to_string();
        let lead = text.len() - text.trim_start().len();
        let mut pills = Vec::new();
        for (range, user_id) in self.composer.pills() {
            if !user_id.starts_with('@') {
                continue;
            }
            let start = range.start.saturating_sub(lead);
            let end = range.end.saturating_sub(lead).min(body.len());
            if let Some(pill) = booplet_core::mentions::pill_at(&body, start..end, user_id) {
                pills.push(pill);
            }
        }
        booplet_ui_model::Outgoing::with_mentions(
            body,
            booplet_core::mentions::sorted(pills),
            reply_to,
        )
    }

    pub(crate) fn accept_completion(&mut self, tx: &mut Tx) {
        let Some(emoji) = self.completion.current() else {
            return;
        };
        let glyph = self.picker.glyph(emoji).to_string();
        self.picker.remember(emoji);
        let (_, cursor) = self.composer.range();
        // Recompute the token at accept time: the caret may have moved since the popup
        // synced, and a stale range would replace the wrong text.
        if let Some(trigger) = booplet_core::emoji::active_query(&self.composer.text, cursor) {
            let next = self.composer.text[cursor..].chars().next();
            let text = crate::emoji::insertion(&glyph, next);
            self.composer.set_selection(trigger.start, cursor);
            self.composer.insert(&text);
        } else {
            self.composer.insert(&glyph);
        }
        self.completion.close();
        self.focus_composer(tx);
    }

    pub(crate) fn start_reply(&mut self, sender: String, excerpt: String, msg_id: Option<String>) {
        if let Some(reason) = self.reply_block() {
            self.toast(reason.into());
            return;
        }
        self.mode = Some(crate::compose_mode::Mode::reply(sender, excerpt, msg_id));
        self.completion.close();
        self.mention.close();
        self.picker.open = false;
        self.composer.focused = true;
    }

    pub(crate) fn start_edit(&mut self, id: &str) {
        if !self.can_compose() {
            self.toast("This build cannot edit".into());
            return;
        }
        let Some(msg) = self.timeline.iter().find(|m| m.id == id) else {
            return;
        };
        // The network half first: an unsupported edit or an older-than-the-
        // bridge's-limit message never reaches the composer. An edit also needs
        // text to put there: a voice note or an image has none here (a caption
        // edit is P2's timeline work), and a redacted row is not editable.
        if let Some(reason) = self.edit_block(msg) {
            self.toast(reason.into());
            return;
        }
        let mode = crate::compose_mode::Mode::edit(msg, self.composer.text.clone());
        let body = msg.body.clone();
        let mentions = msg.mentions.clone();
        self.mode = Some(mode);
        self.composer.replace_text(body);
        // Re-seed the row's mention pills: an edit that leaves them alone must
        // keep the rich mention instead of sending the bare display name. The
        // label is the text already in the body, so this only restores the mark.
        for mention in mentions.iter().rev() {
            let label = self
                .composer
                .text
                .get(mention.start..mention.end)
                .unwrap_or_default()
                .to_owned();
            if !mention.user_id.starts_with('@') || label.is_empty() {
                continue;
            }
            self.composer.replace_with_pill(
                mention.start..mention.end,
                mention.user_id.clone(),
                &label,
            );
        }
        self.composer.set_caret(self.composer.text.len());
        self.composer.focused = true;
        self.completion.close();
        self.mention.close();
        self.picker.open = false;
    }

    pub(crate) fn cancel_mode(&mut self) {
        if let Some(restored) = self.mode.take() {
            if let Some(draft) = restored.restored_draft() {
                let draft = draft.to_string();
                self.composer.replace_text(draft);
                self.composer.set_caret(self.composer.text.len());
            }
        }
        self.composer.focused = true;
    }

    /// The composer's Enter: an edit saves in place, a reply sends with its quote, anything
    /// else is a plain send. A refused or empty submit keeps the mode so nothing is lost.
    pub(crate) fn submit(&mut self, tx: &mut Tx) {
        let body = self.composer.text.trim().to_string();
        if crate::compose_mode::count(&body) > crate::compose_mode::MAX_CHARS {
            self.toast(format!(
                "Message too long — {} characters, the limit is {}",
                crate::compose_mode::count(&body),
                crate::compose_mode::MAX_CHARS
            ));
            return;
        }
        let Some(mode) = self.mode.take() else {
            if self.staged.is_some() {
                self.queue_staged(None, tx);
            } else {
                self.send(tx);
            }
            return;
        };
        if !self.can_compose()
            || (body.is_empty() && self.staged.is_none() && self.staged_more.is_empty())
        {
            // Put the mode back; the bar stays and the draft is untouched.
            self.mode = Some(mode);
            if !self.can_compose() {
                self.toast("This build cannot send".into());
            }
            return;
        }
        if mode.is_edit() {
            let Some(msg_id) = (match &mode {
                crate::compose_mode::Mode::Edit { msg_id, .. } => Some(msg_id.clone()),
                _ => None,
            }) else {
                self.mode = Some(mode);
                return;
            };
            if self.backend.is_live() {
                let chat_id = self.selected.clone();
                let outgoing = self.outgoing(None);
                if !crate::write_live::submit_edit(&*self.backend, &chat_id, &msg_id, &outgoing) {
                    self.mode = Some(mode);
                    self.toast("Could not edit this message — try again".into());
                    return;
                }
                self.composer.clear();
                self.composer.focused = true;
                self.toast("Message edited".into());
                return;
            }
            if crate::compose_mode::apply_edit(&mut self.timeline, &msg_id, &body) {
                self.composer.clear();
                self.composer.focused = true;
                self.toast("Message edited".into());
            } else {
                // The row is gone (a redaction or a chat switch): never edit a neighbour.
                self.mode = Some(mode);
            }
            return;
        }
        let reply = mode.reply_ref();
        if self.staged.is_some() {
            self.queue_staged(reply, tx);
            return;
        }
        self.send_with_reply(reply, tx);
    }

    // -- attachments: the picker seam, staging and the one upload path --------

    /// Open the picker for `kind`, then stage its answer.
    ///
    /// Staging is a local act: it works on a read-only account too (the row and
    /// its caption prepare locally, Send refuses with the existing toast). Only
    /// the picker is allowed to touch the desktop, and it is the injected seam.
    pub(crate) fn stage_attach(&mut self, kind: AttachKind, tx: &mut Tx) {
        self.attach_menu = false;
        if let Some(reason) = self.attach_block(kind) {
            self.toast(reason.into());
            return;
        }
        if self.mode.is_some() {
            self.toast("Finish the edit or reply first".into());
            return;
        }
        let Some(picked) = self.file_picker.pick(kind.pick_kind()) else {
            // A cancel (or a system with no dialog installed) stages nothing.
            self.focus_composer(tx);
            return;
        };
        if !kind.pick_kind().accepts(&picked.path) {
            self.toast(kind.label().to_string() + " needs a matching file type");
            return;
        }
        self.stage_picked(picked, kind, tx);
    }

    /// A dropped file (or the first of several).
    ///
    /// Called from the composer's `on_drop_files`; a drop is the OS's own file
    /// handle, so there is no picker and no portal at all.
    pub fn stage_dropped(&mut self, paths: &[std::path::PathBuf], tx: &mut Tx) {
        if paths.is_empty() {
            return;
        }
        if self.mode.is_some() {
            self.toast("Finish the edit or reply first".into());
            return;
        }
        // A drop carries every file the user dragged: stage them all, and the
        // next Send queues one media event per file with the caption on the
        // first (the multi-attachment half of the write build).
        for path in paths {
            let kind = AttachKind::for_path(path);
            if let Some(reason) = self.attach_block(kind) {
                self.toast(reason.into());
                continue;
            }
            match PickedFile::at(path.clone()) {
                Some(picked) => self.stage_picked(picked, kind, tx),
                None => self.toast(attachment::picker::Refusal::Unreadable.toast()),
            }
        }
    }

    /// A pasted image, as the clipboard's PNG bytes.
    ///
    /// Called from the composer field's `on_input_paste`, which returns `true`
    /// so the PNG is never typed into the draft as text.
    pub fn stage_pasted(&mut self, bytes: std::sync::Arc<[u8]>, tx: &mut Tx) {
        if let Some(reason) = self.attach_block(AttachKind::Photo) {
            self.toast(reason.into());
            return;
        }
        if self.mode.is_some() {
            self.toast("Finish the edit or reply first".into());
            return;
        }
        let size = bytes.len() as u64;
        if let Err(refusal) = attachment::picker::check_size(size, self.max_upload_size()) {
            self.toast(refusal.toast());
            return;
        }
        self.attach_seq += 1;
        let staged = Staged::from_pasted(format!("pasted-image-{}.png", self.attach_seq), bytes);
        #[cfg(not(feature = "live"))]
        let mut staged = staged;
        #[cfg(not(feature = "live"))]
        {
            staged.photo = Some((self.attach_seq + 2) % self.photos.len().max(1));
        }
        self.stage_slot(staged);
        self.focus_composer(tx);
    }

    /// Put one prepared attachment in the first free staging slot. A second and
    /// further file joins the same send instead of replacing the first.
    pub(crate) fn stage_slot(&mut self, staged: Staged) {
        if self.staged.is_none() {
            self.staged = Some(staged);
        } else {
            self.staged_more.push(staged);
        }
    }

    /// The one gate every staging path shares: the size budget, the staged row
    /// and its thumbnail. Nothing is read from the file here beyond metadata.
    pub(crate) fn stage_picked(&mut self, picked: PickedFile, kind: AttachKind, tx: &mut Tx) {
        if let Err(refusal) = attachment::picker::check_size(picked.size, self.max_upload_size()) {
            self.toast(refusal.toast());
            return;
        }
        self.attach_seq += 1;
        let mut staged = Staged::from_picked(&picked, kind);
        if kind == AttachKind::Photo {
            // The mock scenes and unit tests keep a deterministic thumbnail; a
            // real window decodes the picked file on Rune's image worker.
            #[cfg(not(feature = "live"))]
            {
                staged.photo = Some((self.attach_seq + 2) % self.photos.len().max(1));
            }
            if let Some(decoder) = &self.attach_decoder {
                staged.preview = Some(decoder.file(&picked.path, 44.0, 2.0));
            }
        }
        self.stage_slot(staged);
        self.attach_menu = false;
        self.drop_hover = false;
        self.focus_composer(tx);
    }

    /// The server's mocked upload budget, which the staged row is checked
    /// against before a byte leaves the process.
    pub fn max_upload_size(&self) -> u64 {
        let limit = self.backend.max_upload_size();
        if limit == 0 {
            DEFAULT_MAX_UPLOAD
        } else {
            limit
        }
    }

    /// The staged attachment's upload fraction, for the sending row's ring.
    pub fn upload_fraction(&self, txn: &str) -> Option<f32> {
        let (id, started) = self.upload.as_ref()?;
        if id != txn || *started < 0.0 {
            return None;
        }
        let elapsed = (self.last_frame - started).max(0.0);
        // Fast at first, then easing out; the ring is a "working" signal, not a
        // byte counter (the SDK does not expose per-byte progress here).
        Some((elapsed / 1.1).clamp(0.06, 0.97) as f32)
    }

    /// Queue every staged attachment: the first carries the composer's caption
    /// and clears the draft, the rest follow as their own media events. One Send
    /// with several files is the multi-attachment half of the write build.
    pub(crate) fn queue_staged(&mut self, reply: Option<ReplyRef>, tx: &mut Tx) {
        let Some(first) = self.staged.take() else {
            self.send_with_reply(reply, tx);
            return;
        };
        let more = std::mem::take(&mut self.staged_more);
        let mut rest = more.into_iter();
        if !self.queue_attachment(first, reply.clone(), tx, true) {
            self.staged_more.extend(rest);
            return;
        }
        while let Some(extra) = rest.next() {
            if !self.can_compose() {
                self.staged_more.push(extra);
                self.staged_more.extend(rest);
                break;
            }
            self.queue_attachment(extra, reply.clone(), tx, false);
        }
    }

    /// Queue one staged attachment. `primary` is the first file of the send: it
    /// owns the caption, the composer clear and the upload ring.
    ///
    /// Mock: a local media row with the same delivery tick a text send gets.
    /// Live-write: one `live_write::send_attachment` through the backend, whose
    /// timeline makes the local echo; a default build has no call site and
    /// refuses with the read-only toast.
    pub(crate) fn queue_attachment(
        &mut self,
        staged: Staged,
        reply: Option<ReplyRef>,
        tx: &mut Tx,
        primary: bool,
    ) -> bool {
        if !self.can_compose() {
            if primary {
                self.staged = Some(staged);
            } else {
                self.staged_more.push(staged);
            }
            self.toast("This build cannot send".into());
            return false;
        }
        if primary {
            self.note_typing(false);
        }
        // The caption is the composer's draft as an `Outgoing`: an `@` mention
        // in it keeps its pill ranges, so the media event (or the split text
        // event) carries `formatted_body`/`m.mentions` exactly as a send does.
        let caption = if primary {
            self.outgoing(None)
        } else {
            booplet_ui_model::Outgoing::plain(String::new(), None)
        };
        let Some(chat) = self.selected_chat() else {
            if primary {
                self.staged = Some(staged);
            } else {
                self.staged_more.push(staged);
            }
            return false;
        };
        let chat_type = chat.chat_type();
        let chat_id = self.selected.clone();
        let now = crate::util::now_secs();
        self.attach_seq += 1;
        let txn = format!("{chat_id}-attach-{}-{}", now, self.attach_seq);

        if crate::write_live::echo_from_timeline(&*self.backend) {
            // The live adapter owns the echo; the ring walks from the submit
            // until the echo reports Sent (or Failed, where retry is offered).
            let reply_to = reply.as_ref().and_then(|r| r.event_id.clone());
            if !crate::write_live::submit_attachment(
                &*self.backend,
                &chat_id,
                &staged,
                (!caption.body.is_empty()).then_some(&caption),
                reply_to.as_deref(),
                &txn,
            ) {
                if primary {
                    self.staged = Some(staged);
                } else {
                    self.staged_more.push(staged);
                }
                self.toast("Could not start the upload — the attachment is still staged".into());
                return false;
            }
            if primary {
                self.upload = Some((txn.clone(), -1.0));
            }
            self.pending_attach = Some((txn, staged.clone()));
            // The upload is accepted: this visit's divider is cleared for good.
            self.clear_divider();
            self.now = now;
            if primary {
                self.composer.clear();
                self.clear_draft(&chat_id);
                self.focus_composer(tx);
            }
            tx.scroll_to_bottom(TimelineKey::raw().as_str());
            return true;
        }

        #[cfg(not(feature = "live"))]
        let seq = self.sent.get(&chat_id).map(|v| v.len()).unwrap_or(0);
        let mut msg = Msg::new(
            txn.clone(),
            "You",
            if caption.body.is_empty() {
                staged.name.clone()
            } else {
                caption.body.clone()
            },
            true,
            now,
        );
        msg.fresh = true;
        msg.tick = Tick::Sending;
        msg.media = staged.kind.media();
        #[cfg(not(feature = "live"))]
        {
            msg.photo = staged.photo.or_else(|| {
                (staged.kind == AttachKind::Photo).then(|| (seq + 2) % self.photos.len().max(1))
            });
        }
        #[cfg(feature = "live")]
        {
            msg.photo = None;
        }
        msg.reply = reply;
        self.clear_divider();
        self.sent
            .entry(chat_id.clone())
            .or_default()
            .push(msg.clone());
        self.timeline.push(msg);
        if primary {
            self.tick = Some((txn.clone(), -1.0));
            self.upload = Some((txn, -1.0));
        }
        self.now = now;
        let described = if caption.body.is_empty() {
            format!("{} (attachment)", staged.kind.label())
        } else {
            caption.body.clone()
        };
        let preview = crate::util::one_line(&preview_line(&described, None, true, chat_type), 120);
        if let Some(row) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            row.preview = preview;
            row.ts = now;
            row.unread = 0;
            row.draft = false;
            row.tick = Tick::Sending;
        }
        if primary {
            self.composer.clear();
            self.clear_draft(&chat_id);
            self.focus_composer(tx);
        }
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
        true
    }
}
