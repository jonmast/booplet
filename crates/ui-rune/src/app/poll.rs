//! The frame poll, the switcher and the toast queue for `AppState` (booplet-wz9).
//!
//! `poll` is the one place a frame advances time-driven state (animation
//! deadlines, toasts, the read debounce, the mock stream); the switcher and
//! toasts are its small pieces of chrome.

use super::*;

impl AppState {
    pub(crate) fn open_switcher(&mut self) {
        self.switcher_open = true;
        self.switcher = TextEdit::new("");
        self.switcher.focused = true;
        self.switcher_active = 0;
        self.composer.focused = false;
    }

    pub(crate) fn close_switcher(&mut self) {
        self.switcher_open = false;
        self.switcher = TextEdit::new("");
        self.switcher_active = 0;
        self.composer.focused = true;
    }

    pub fn toast(&mut self, text: String) {
        let until = self.last_frame + 4.0;
        self.toasts.push(Toast {
            text,
            until,
            progress: false,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    /// A progress line: replace the last toast when it is one, so a download
    /// that reports every 256 KB does not fill the toast stack with percentages
    /// (booplet-nhu). The deadline is refreshed, so the line stays while the
    /// bytes keep landing.
    pub fn toast_progress(&mut self, text: String) {
        let until = self.last_frame + 4.0;
        if let Some(last) = self.toasts.last_mut().filter(|t| t.progress) {
            last.text = text;
            last.until = until;
            return;
        }
        self.toasts.push(Toast {
            text,
            until,
            progress: true,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    /// Apply a message from a place that has no `Tx` (a modal's dismiss
    /// callback). The request only mutates state, so a fresh `Tx` is honest.
    pub fn quiet(&mut self, msg: AppMsg) {
        let mut tx = Tx::default();
        self.update(msg, &mut tx);
    }

    /// The frame clock, in seconds since the window opened. The view reads it for
    /// anything that moves between frames (a voice note's position); it is the same
    /// clock `poll` is given, so the two never disagree.
    pub fn clock(&self) -> f64 {
        self.last_frame
    }

    // -- frame poll ---------------------------------------------------------

    /// Called once per frame. Returns true when visible state changed.
    pub fn poll(&mut self, t: f64, tx: &mut Tx) -> bool {
        let dt = (t - self.last_frame).clamp(0.0, 0.25);
        self.last_frame = t;
        self.now = crate::util::now_secs();
        let mut changed = false;

        // A notification click is an input from outside this window: open the
        // chat it names, then show/raise the window (with the portal's
        // activation token on Wayland) so it can take focus. Selecting first
        // means the window opens on the right room. A click changes nothing to
        // write to the account: read markers still need `can_write`.
        let clicks = self.desktop.take_clicks();
        if !clicks.is_empty() {
            for click in clicks {
                self.update(AppMsg::Select(click.chat_id), tx);
                match (self.handle.as_ref(), click.token.as_deref()) {
                    (Some(handle), Some(token)) if !token.is_empty() => handle.activate(token),
                    (Some(handle), _) => handle.open(),
                    (None, _) => {}
                }
            }
            changed = true;
        }

        // A tray click is the same input from outside: Show brings the window
        // back (with the host's activation token where Wayland needs one), Hide
        // leaves the process polling, and Quit ends it. This runs while the
        // window is hidden, which is exactly when the tray is the only input.
        let tray = self.tray.take_events();
        if !tray.is_empty() {
            for action in tray {
                match action {
                    crate::tray::TrayAction::Show { token } => {
                        match (self.handle.as_ref(), token.as_deref()) {
                            (Some(handle), Some(token)) if !token.is_empty() => {
                                handle.activate(token);
                            }
                            (Some(handle), _) => handle.open(),
                            (None, _) => {}
                        }
                    }
                    crate::tray::TrayAction::Hide => {
                        if let Some(handle) = self.handle.as_ref() {
                            handle.hide();
                        }
                    }
                    crate::tray::TrayAction::Quit => {
                        if let Some(handle) = self.handle.as_ref() {
                            handle.quit();
                        }
                    }
                }
            }
            changed = true;
        }
        // A new message changes the unread row; a hide or show changes the
        // first row. Both are cheap and only reach the tray thread on a change.
        self.push_tray_menu();

        // A decoded picture reports its real pixel size only after Rune's worker
        // finishes. Re-weigh it against the media budget here, on the frame the
        // worker wakes, so a server-returned original cannot hide behind the
        // requested-thumbnail estimate.
        if self.media.settle_weights() {
            changed = true;
        }

        // A voice note plays on the frame clock: each frame it moves the played
        // portion on and asks for the next one, and at the end (or paused) it asks
        // for nothing. A note whose message left the timeline cannot keep playing.
        if let Some(id) = self.voice.id.clone() {
            if self.timeline.iter().all(|m| m.id != id) {
                self.voice.stop();
                self.audio.stop();
                changed = true;
            } else if self.voice.tick(t, tx) {
                changed = true;
                if self.voice.is_playing() {
                    // The frame clock drives the waveform; pushing it into the
                    // sink corrects any drift in the audio callback.
                    self.audio.tick(self.voice.position_ms(t).max(0.0) as u64);
                } else if self.voice.ended {
                    self.audio.end();
                }
            }
        }
        // A reply jump's ring fades out on its own.
        if self.flash.is_some() && t > self.flash_until {
            self.flash = None;
            changed = true;
        }
        // An action bar belongs to a message; one that is no longer in the
        // timeline cannot keep it.
        if let Some(id) = self.actions_msg.clone()
            && self.timeline.iter().all(|m| m.id != id)
        {
            self.actions_msg = None;
            changed = true;
        }
        // Message popovers are about one row: a redaction or a replaced page
        // closes them instead of leaving a menu over a stranger.
        if self.menus.prune(&self.timeline) {
            changed = true;
        }
        // Typing is transient. While it is up, wake once when it is due; a
        // cleared row asks for no frames at all, so the window rests.
        if self.typing.poll(t) {
            changed = true;
        }
        if let Some(due) = self.typing.wake_at() {
            tx.wake_at(due);
        }
        // P11: the root's drawn width, one frame behind. The breakpoint decision
        // for chat info reads this (not the immediate viewport), so the *next*
        // commit carries the panel between dock and sheet on Rune's layout spring
        // instead of the resize frame, which Rune lays out instantly.
        let drawn_w = self.drawn_width;
        let drawn_h = self.drawn_height;
        if drawn_h > 0.0 && (drawn_h - self.height).abs() > 0.5 {
            self.height = drawn_h;
            changed = true;
        }
        if drawn_w > 0.0 && (drawn_w - self.width).abs() > 0.5 {
            let knew = self.frame_known;
            self.width = drawn_w;
            self.frame_known = true;
            changed = true;
            if knew {
                // An input did not cause this commit, so say the motion is meant:
                // without it the breakpoint would land at once like a poll's.
                tx.animated();
            }
        }
        // The find bar's hit list follows the timeline (a page prepended above it,
        // a message arriving below, a chat switch) without every mutation site
        // knowing search exists. Hits are held by id, so this updates the count,
        // never the reader's place.
        if self.search_tick() {
            changed = true;
        }
        // The Chat Info panel's shared-media pass: the mock is pumped one page a
        // frame, and a live grid plans its thumbnails. Paint-only for live, so a
        // scroll or a delivery does not ask for an extra view pass.
        if self.info_media_tick() {
            changed = true;
        }

        // A live backend delivers events on a channel. It also holds the window's
        // waker (`Backend::set_waker`), so every queued event wakes this poll:
        // there is no periodic drain. A resting window asks for no frames at all
        // (the idle-CPU rule); the sync thread's first event asks for one.
        if self.events.is_some() {
            let mut arrived = false;
            for _ in 0..32 {
                let event = self.events.as_ref().and_then(|rx| rx.try_recv().ok());
                let Some(event) = event else { break };
                match event {
                    // Media decodes on Rune's image worker and paints through its
                    // own handle; the delivery still goes through the one media
                    // hook P2's view reads.
                    BackendEvent::Media { key, bytes } => {
                        self.update(AppMsg::MediaLoaded { key, bytes }, tx)
                    }
                    BackendEvent::MediaFailed { key } => {
                        self.update(AppMsg::MediaFailed { key }, tx)
                    }
                    event => self.backend_event(event, tx),
                }
                changed = true;
                arrived = true;
            }
            if arrived {
                // A message the server brought still animates: its row slides
                // to its new place and the unread badge pops. Rune would land an
                // uncaused commit instantly, which is the "nothing jumps" rule
                // this package is asked to keep.
                tx.animated();
            }
        }

        // The delivery tick walks ◷ → ✓ → ✓✓ → blue ✓✓ over ~1.4 s, each stage a
        // new keyed glyph that springs in (P12 added the pending clock, which the
        // live timeline also reports for an unacknowledged echo).
        if let Some((id, started)) = self.tick.clone() {
            if started < 0.0 {
                self.tick = Some((id.clone(), t));
            } else {
                let elapsed = t - started;
                let want = if elapsed > 1.35 {
                    Tick::Read
                } else if elapsed > 0.75 {
                    Tick::Delivered
                } else if elapsed > 0.30 {
                    Tick::Sent
                } else {
                    Tick::Sending
                };
                if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == id) {
                    if msg.tick.stage() < want.stage() {
                        msg.tick = want;
                        changed = true;
                    }
                }
                if elapsed > 2.6 {
                    self.tick = None;
                }
            }
        }

        // The attachment upload's ring walks while its row is sending. The
        // fraction is a working signal on the frame clock (the SDK does not
        // expose per-byte progress through the queued attachment path); when the
        // row leaves Sending the ring unmounts, and the sent tick takes over.
        if let Some((id, started)) = self.upload.clone() {
            if started < 0.0 {
                self.upload = Some((id, t));
                tx.wake_after(std::time::Duration::from_millis(16));
            } else if self
                .timeline
                .iter()
                .find(|m| m.id == id)
                .is_some_and(|m| m.tick == Tick::Sending)
            {
                tx.wake_after(std::time::Duration::from_millis(16));
            } else {
                self.upload = None;
                changed = true;
            }
        }
        // A live attachment has an echo once the timeline carries its row: the
        // pre-echo restore no longer applies.
        if let Some((txn, _)) = &self.pending_attach
            && self.timeline.iter().any(|m| &m.id == txn)
        {
            self.pending_attach = None;
        }

        // Mock stream: one incoming message every ~3 s while enabled. A live
        // build has no stream field and its messages arrive from the backend.
        #[cfg(not(feature = "live"))]
        if self.stream && !self.backend.is_live() {
            tx.wake_after(std::time::Duration::from_millis(500));
            if t - self.stream_at > 3.0 {
                self.stream_at = t;
                self.stream_tick();
                changed = true;
                tx.animated();
            }
        }

        // Scroll bookkeeping, published live by the viewport (no commit/frame).
        let [offset, max] = self.scroll_at.get();
        let show_latest = max > 0.0 && max - offset > 220.0;
        if show_latest != self.show_latest {
            self.show_latest = show_latest;
            changed = true;
        }
        let at_top = max > 60.0 && offset < 24.0;
        if at_top != self.at_top {
            self.at_top = at_top;
            changed = true;
        }
        // The read policy's half of the same numbers (booplet-9yd): a receipt is
        // for a reader who is at the newest event, and this is where that is
        // decided. The tick also schedules its own wake, so an idle chat still
        // sends the marker once.
        self.at_bottom = crate::read_policy::at_bottom([offset, max]);
        self.read_tick(t, tx);
        // Back-pagination: reaching the top loads one page. The viewport's
        // `scroll_anchor()` keeps the reader's row in place across the prepend.
        if at_top && !self.loading_older && self.pages < MAX_PAGES && t - self.last_prepend > 1.5 {
            self.last_prepend = t;
            self.load_older();
            changed = true;
        }

        // The wizard's mock scan: one poll per second while a QR or code step
        // waits, and no timer at all otherwise. A complete step asks for
        // nothing, so the window goes back to zero idle frames. Mock-only.
        #[cfg(not(feature = "live"))]
        if let Some(due) = self.wizard.wake_at(t) {
            tx.wake_at(due);
            if self.wizard.tick(t) {
                changed = true;
                tx.animated();
            }
        }

        // The self-updater: worker events, and the next scheduled check.
        if self.update_tick(t, tx) {
            changed = true;
        }

        if !self.toasts.is_empty() {
            let now = self.last_frame;
            let before = self.toasts.len();
            self.toasts.retain(|toast| toast.until > now);
            if self.toasts.len() != before {
                changed = true;
            }
            tx.wake_after(std::time::Duration::from_millis(500));
        }
        let _ = dt;
        changed
    }
}
