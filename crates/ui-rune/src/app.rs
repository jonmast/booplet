//! One owner for the whole UI: `AppState`.
//!
//! There is no widget tree, no callback into a widget and no interior
//! mutability: handlers and `poll` receive `&mut AppState`, mutate it, and the
//! view is a pure function of it. That is what makes the GTK crash classes
//! (re-entrant signal handlers, property lookups, double attach) unrepresentable
//! here. `RefCell` is not used anywhere in this crate outside tests.
//!
//! Messages are the Rune idiom: a typed `AppMsg` enum applied by one `update`
//! function, so every state change is explicit and greppable.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use beeper_lite_ui_model::backend::{Backend, BackendEvent, ChatDiff};
use beeper_lite_ui_model::fuzzy::fuzzy;
use beeper_lite_ui_model::live_diff::TimelineChange;
use beeper_lite_ui_model::mock::{self, MockBackend};
use beeper_lite_ui_model::model::{
    Account, Chat, InboxFilter, Msg, ReplyRef, Tick, inbox_order,
};
use rune::{Live, Pixels, TextEdit, Tx};

use crate::keys::TimelineKey;
use crate::photos;

/// The icon rail. It is always mounted (it is the compact navigation), so it is
/// part of the inbox column's minimum width.
pub const RAIL_W: f32 = 48.0;
/// The chat sidebar's own width, without the rail.
pub const SIDEBAR_W: f32 = 320.0;
/// The inbox column as the user sees it: rail + sidebar. This is the "sidebar
/// min" in the responsive rule.
pub const SIDEBAR_MIN: f32 = RAIL_W + SIDEBAR_W;
pub const CHAT_MIN: f32 = 380.0;
/// Sidebar whenever `width >= SIDEBAR_MIN + CHAT_MIN`; below that, one chat and
/// Ctrl+K. The GTK app's bug (8fcbd17) was a breakpoint *below* the sum of the
/// fixed widths — 640 against a 340 pt sidebar and a 380 pt chat, with a rail on
/// top — so the composer was clipped. This constant is that sum.
pub const WIDE_AT: f32 = SIDEBAR_MIN + CHAT_MIN;

/// How many messages one back-pagination page loads.
pub const PAGE: usize = 25;
/// The mock account's history depth.
pub const MAX_PAGES: usize = 8;

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub until: f64,
}

/// Every state change the UI can make. Handlers enqueue these; `update` is the
/// only place that mutates `AppState`.
#[derive(Clone, Debug)]
pub enum AppMsg {
    Select(String),
    Cycle(i32),
    Filter(InboxFilter),
    OpenSwitcher,
    CloseSwitcher,
    SwitcherChanged,
    SwitcherMove(i32),
    SwitcherAccept,
    Send,
    DraftChanged,
    LoadOlder,
    OpenLightbox(String),
    CloseLightbox,
    React {
        chat_id: String,
        msg_id: String,
        emoji: String,
    },
    StreamTick,
    Backend(BackendEvent),
    Toast(String),
    ExpireToasts,
    Boot,
}

pub struct AppState {
    pub backend: Rc<dyn Backend>,
    events: Option<Receiver<BackendEvent>>,
    pub chats: Vec<Chat>,
    pub accounts: Vec<Account>,
    pub account_name: String,
    /// The open chat's id (never an index: a list insert must not switch chats).
    pub selected: String,
    pub timeline: Vec<Msg>,
    /// Pages of history prepended above `timeline`.
    pub pages: usize,
    pub loading_older: bool,
    pub composer: TextEdit,
    pub switcher: TextEdit,
    pub switcher_open: bool,
    pub switcher_active: usize,
    pub filter: InboxFilter,
    pub photos: Vec<Pixels>,
    pub lightbox: Option<String>,
    /// Live scroll offset and max, published by the timeline viewport.
    pub scroll_at: Live<[f32; 2]>,
    pub show_latest: bool,
    pub at_top: bool,
    last_prepend: f64,
    pub stream: bool,
    stream_at: f64,
    stream_seq: u64,
    /// The just-sent message whose tick walks ✓ → ✓✓ → blue ✓✓.
    tick: Option<(String, f64)>,
    pub lab: bool,
    pub toasts: Vec<Toast>,
    pub now: i64,
    pub live_error: Option<String>,
    pub width: f32,
    pub height: f32,
    /// Messages sent from this UI, per chat, so switching away and back keeps
    /// the local echo until a real backend supplies it.
    sent: HashMap<String, Vec<Msg>>,
    /// Per-chat composer drafts, kept across switches (not persisted yet).
    drafts: HashMap<String, String>,
    last_frame: f64,
    pub booted: bool,
}

impl AppState {
    pub fn new() -> AppState {
        Self::with_backend(choose_backend())
    }

    /// The small, instant fixture used by tests and most snapshots.
    pub fn fixture() -> AppState {
        let mut state = Self::with_backend((Rc::new(MockBackend::small()), None));
        state.stream = false;
        state
    }

    fn with_backend((backend, events): (Rc<dyn Backend>, Option<Receiver<BackendEvent>>)) -> AppState {
        let chats = backend.chats();
        let accounts = backend.accounts();
        let account_name = backend.account_name();
        let selected = chats.first().map(|c| c.id.clone()).unwrap_or_default();
        let timeline = if selected.is_empty() {
            Vec::new()
        } else {
            backend.open_chat(&selected)
        };
        let mut composer = TextEdit::new("");
        composer.focused = true;
        let stream = std::env::var_os("BEEPER_STREAM").is_some();
        let now = mock::now_secs();
        AppState {
            backend,
            events,
            chats,
            accounts,
            account_name,
            selected,
            timeline,
            pages: 0,
            loading_older: false,
            composer,
            switcher: TextEdit::new(""),
            switcher_open: false,
            switcher_active: 0,
            filter: InboxFilter::All,
            photos: photos::photos(),
            lightbox: None,
            scroll_at: Live::new([0.0, 0.0]),
            show_latest: false,
            at_top: false,
            last_prepend: 0.0,
            stream,
            stream_at: 0.0,
            stream_seq: 0,
            tick: None,
            lab: false,
            toasts: Vec::new(),
            now,
            live_error: None,
            width: WIDE_AT,
            height: 900.0,
            sent: HashMap::new(),
            drafts: HashMap::new(),
            last_frame: 0.0,
            booted: false,
        }
    }

    // -- derived state ------------------------------------------------------

    pub fn wide(&self) -> bool {
        self.width >= WIDE_AT
    }

    pub fn selected_chat(&self) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == self.selected)
    }

    pub fn chat(&self, id: &str) -> Option<&Chat> {
        self.chats.iter().find(|c| c.id == id)
    }

    /// Inbox indices that pass the current filter, in inbox order.
    pub fn filtered(&self) -> Vec<usize> {
        self.chats
            .iter()
            .enumerate()
            .filter(|(_, c)| self.filter.matches(c))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn unread_elsewhere(&self) -> u32 {
        self.chats
            .iter()
            .filter(|c| c.id != self.selected && c.unread > 0 && !c.archived)
            .count() as u32
    }

    /// Ctrl+K results, best first. Empty query = the recent chats.
    pub fn matches(&self) -> Vec<usize> {
        let q = self.switcher.text.trim().to_lowercase();
        if q.is_empty() {
            return self
                .chats
                .iter()
                .enumerate()
                .filter(|(_, c)| !c.archived)
                .take(7)
                .map(|(i, _)| i)
                .collect();
        }
        let mut scored: Vec<(i32, usize)> = self
            .chats
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let name = fuzzy(&q, &c.name);
                let preview = fuzzy(&q, &c.preview).map(|s| s - 20);
                let net = fuzzy(&q, c.network.label()).map(|s| s - 10);
                let best = [name, preview, net].into_iter().flatten().max();
                best.map(|s| (s, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().take(7).map(|(_, i)| i).collect()
    }

    /// The composer may send. The live account is read-only unless the
    /// `live-send` feature is compiled in *and* the backend has an outgoing
    /// path; the mock is always writable. This is the same gate as the GTK app.
    pub fn can_compose(&self) -> bool {
        if self.backend.is_live() {
            cfg!(feature = "live-send") && self.backend.can_send()
        } else {
            self.backend.can_send()
        }
    }

    // -- update -------------------------------------------------------------

    pub fn update(&mut self, msg: AppMsg, tx: &mut Tx) {
        match msg {
            AppMsg::Boot => self.booted = true,
            AppMsg::Select(id) => self.select(&id, tx),
            AppMsg::Cycle(step) => self.cycle(step, tx),
            AppMsg::Filter(filter) => {
                self.filter = filter;
                self.ensure_visible(tx);
            }
            AppMsg::OpenSwitcher => self.open_switcher(),
            AppMsg::CloseSwitcher => self.close_switcher(),
            AppMsg::SwitcherChanged => self.switcher_active = 0,
            AppMsg::SwitcherMove(step) => {
                let n = self.matches().len();
                if n > 0 {
                    let next = self.switcher_active as i32 + step;
                    self.switcher_active = next.clamp(0, n as i32 - 1) as usize;
                }
            }
            AppMsg::SwitcherAccept => {
                if let Some(&i) = self.matches().get(self.switcher_active) {
                    let id = self.chats[i].id.clone();
                    self.select(&id, tx);
                }
            }
            AppMsg::Send => self.send(tx),
            AppMsg::DraftChanged => {
                let draft = !self.composer.text.trim().is_empty();
                let id = self.selected.clone();
                if let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) {
                    chat.draft = draft;
                }
            }
            AppMsg::LoadOlder => self.load_older(),
            AppMsg::OpenLightbox(id) => self.lightbox = Some(id),
            AppMsg::CloseLightbox => self.lightbox = None,
            AppMsg::React {
                chat_id,
                msg_id,
                emoji,
            } => self.react(&chat_id, &msg_id, &emoji),
            AppMsg::StreamTick => self.stream_tick(),
            AppMsg::Backend(event) => self.backend_event(event, tx),
            AppMsg::Toast(text) => self.toast(text),
            AppMsg::ExpireToasts => {
                let now = self.last_frame;
                self.toasts.retain(|t| t.until > now);
            }
        }
    }

    fn select(&mut self, id: &str, tx: &mut Tx) {
        if self.chats.iter().all(|c| c.id != id) {
            self.close_switcher();
            return;
        }
        if self.selected != id {
            // Keep the outgoing draft.
            let old = std::mem::take(&mut self.composer.text);
            if !old.trim().is_empty() {
                self.drafts.insert(self.selected.clone(), old);
            }
            self.selected = id.to_string();
            self.pages = 0;
            self.loading_older = false;
            self.lightbox = None;
            self.at_top = false;
            self.show_latest = false;
            self.timeline = self.open_timeline(id);
            let draft = self.drafts.get(id).cloned().unwrap_or_default();
            self.composer = TextEdit::new(draft);
            self.composer.focused = true;
            self.composer.focus = self.composer.text.len();
            self.composer.anchor = self.composer.focus;
            if let Some(chat) = self.chats.iter_mut().find(|c| c.id == id) {
                chat.unread = 0;
                chat.mention = false;
            }
            self.now = mock::now_secs();
            // A fresh chat starts at its end; one viewport per chat means no
            // programmatic scroll that could cancel a held press.
            let _ = tx;
        }
        self.close_switcher();
    }

    fn cycle(&mut self, step: i32, tx: &mut Tx) {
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

    fn ensure_visible(&mut self, tx: &mut Tx) {
        let visible = self.filtered();
        if visible.is_empty() {
            return;
        }
        if !visible.iter().any(|&i| self.chats[i].id == self.selected) {
            let id = self.chats[visible[0]].id.clone();
            self.select(&id, tx);
        }
    }

    fn open_timeline(&mut self, id: &str) -> Vec<Msg> {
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

    fn send(&mut self, tx: &mut Tx) {
        let body = self.composer.text.trim().to_string();
        if body.is_empty() {
            return;
        }
        if !self.can_compose() {
            self.toast("This build cannot send".into());
            return;
        }
        let chat_id = self.selected.clone();
        let Some(chat_name) = self.selected_chat().map(|c| c.name.clone()) else {
            return;
        };
        let now = mock::now_secs();
        let seq = self.sent.get(&chat_id).map(|v| v.len()).unwrap_or(0);
        let mut msg = Msg::new(
            format!("{chat_id}-local-{seq}"),
            "You",
            body.clone(),
            true,
            now,
        );
        msg.fresh = true;
        msg.tick = Tick::Sent;
        // Reply to the last received message, as Beeper's swipe-to-reply would.
        if let Some(last) = self
            .timeline
            .iter()
            .rev()
            .find(|m| !m.notice && !m.mine)
        {
            msg.reply = Some(ReplyRef {
                sender: last.sender.clone(),
                excerpt: crate::util::one_line(&last.body, 60),
                event_id: Some(last.id.clone()),
            });
        }
        let id = msg.id.clone();
        self.sent.entry(chat_id.clone()).or_default().push(msg.clone());
        self.timeline.push(msg);
        self.tick = Some((id, -1.0));
        self.now = now;

        let preview = crate::util::one_line(&format!("You: {body}"), 120);
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            chat.preview = preview;
            chat.ts = now;
            chat.unread = 0;
            chat.draft = false;
            chat.tick = Tick::Sent;
        }
        // The mock memory already has the echo; live-send is not implemented
        // in the port yet (package P12), and the live backend's `send` is false.
        let _ = self.backend.send(&chat_id, &body);
        let _ = chat_name;
        self.composer.clear();
        self.composer.focused = true;
        self.toasts.retain(|t| !t.text.is_empty());
        tx.scroll_to_bottom(TimelineKey::raw().as_str());
    }

    fn load_older(&mut self) {
        if self.pages >= MAX_PAGES || self.loading_older || self.selected.is_empty() {
            return;
        }
        if self.backend.is_live() {
            self.loading_older = true;
            self.backend.request_older(&self.selected, PAGE);
            return;
        }
        let before = self.timeline.first().map(|m| m.ts).unwrap_or(self.now);
        let rows = self.backend.older(&self.selected, before, PAGE);
        if rows.is_empty() {
            self.loading_older = false;
            return;
        }
        self.timeline.splice(0..0, rows);
        self.pages += 1;
    }

    fn react(&mut self, chat_id: &str, msg_id: &str, emoji: &str) {
        if self.backend.is_live() {
            return; // read-only account
        }
        if chat_id != self.selected {
            return;
        }
        if let Some(msg) = self.timeline.iter_mut().find(|m| m.id == msg_id) {
            if let Some(slot) = msg.reactions.iter_mut().find(|r| r.emoji == emoji) {
                if slot.mine {
                    slot.mine = false;
                    slot.count = slot.count.saturating_sub(1);
                    if slot.count == 0 {
                        msg.reactions.retain(|r| r.emoji != emoji);
                    }
                } else {
                    slot.mine = true;
                    slot.count += 1;
                }
            } else {
                msg.reactions.push(beeper_lite_ui_model::model::Reaction {
                    emoji: emoji.to_string(),
                    count: 1,
                    mine: true,
                });
            }
        }
    }

    fn stream_tick(&mut self) {
        if self.chats.is_empty() {
            return;
        }
        self.stream_seq += 1;
        let now = mock::now_secs();
        let n = self.chats.len().clamp(1, 40);
        let index = ((self.stream_seq as usize) * 13 + 3) % n;
        let chat = self.chats[index].clone();
        let msg = mock::incoming(&chat, self.stream_seq, now);
        let preview = crate::util::one_line(&msg.body, 120);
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

    fn backend_event(&mut self, event: BackendEvent, tx: &mut Tx) {
        match event {
            BackendEvent::ChatsReset(rows) => self.set_chats(rows),
            BackendEvent::ChatDiffs(diffs) => {
                for diff in diffs {
                    match diff {
                        ChatDiff::Reset(rows) => self.set_chats(rows),
                        ChatDiff::Added(chat) | ChatDiff::Set(chat) => {
                            if let Some(slot) = self.chats.iter_mut().find(|c| c.id == chat.id) {
                                *slot = chat;
                            } else {
                                self.chats.push(chat);
                            }
                            self.chats.sort_by(inbox_order);
                        }
                        ChatDiff::Remove(id) => self.chats.retain(|c| c.id != id),
                    }
                }
                self.ensure_visible(tx);
            }
            BackendEvent::Accounts(accounts) => self.accounts = accounts,
            BackendEvent::SessionReady { account_name } => {
                self.account_name = account_name;
                self.live_error = None;
            }
            BackendEvent::TimelineReset { chat_id, rows } => {
                if chat_id != self.selected {
                    return;
                }
                let mut rows = rows;
                if let Some(local) = self.sent.get(&chat_id) {
                    rows.extend(local.iter().cloned());
                    rows.sort_by_key(|m| m.ts);
                }
                self.timeline = rows;
                self.loading_older = false;
            }
            BackendEvent::TimelineChanges { chat_id, changes } => {
                if chat_id != self.selected {
                    return;
                }
                let mut loaded = false;
                for change in changes {
                    match change {
                        TimelineChange::Replace(rows) => {
                            let mut rows = rows;
                            if let Some(local) = self.sent.get(&chat_id) {
                                rows.extend(local.iter().cloned());
                                rows.sort_by_key(|m| m.ts);
                            }
                            self.timeline = rows;
                            loaded = true;
                        }
                        TimelineChange::Insert { at, rows } => {
                            let at = at.min(self.timeline.len());
                            if at == 0 {
                                loaded = true;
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
                            if let Some(msg) =
                                self.timeline.iter_mut().find(|m| m.id == event_id)
                            {
                                msg.tick = tick;
                            }
                        }
                    }
                }
                if loaded {
                    self.loading_older = false;
                }
            }
            BackendEvent::TimelineAppend { chat_id, msg } => {
                if chat_id == self.selected {
                    self.timeline.push(msg.clone());
                }
                let preview = crate::util::one_line(&msg.body, 120);
                if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
                    chat.preview = preview;
                    chat.ts = msg.ts;
                    if chat_id != self.selected {
                        chat.unread = (chat.unread + 1).min(99);
                    }
                }
                self.chats.sort_by(inbox_order);
            }
            BackendEvent::TimelinePrepend { chat_id, rows } => {
                if chat_id == self.selected {
                    self.timeline.splice(0..0, rows);
                }
                self.loading_older = false;
            }
            BackendEvent::Notice(text) => self.toast(text),
            BackendEvent::NeedsLogin(detail) => {
                self.live_error = Some(detail.unwrap_or_else(|| "Sign in to Beeper".into()));
                self.toast("Live session unavailable — using the mock".into());
            }
        }
    }

    fn set_chats(&mut self, mut rows: Vec<Chat>) {
        rows.sort_by(inbox_order);
        self.chats = rows;
        if self.selected.is_empty() && !self.chats.is_empty() {
            let id = self.chats[0].id.clone();
            self.selected = id.clone();
            self.timeline = self.open_timeline(&id);
        }
    }

    // -- switcher / toasts --------------------------------------------------

    fn open_switcher(&mut self) {
        self.switcher_open = true;
        self.switcher = TextEdit::new("");
        self.switcher.focused = true;
        self.switcher_active = 0;
        self.composer.focused = false;
    }

    fn close_switcher(&mut self) {
        self.switcher_open = false;
        self.switcher = TextEdit::new("");
        self.switcher_active = 0;
        self.composer.focused = true;
    }

    pub fn toast(&mut self, text: String) {
        let until = self.last_frame + 4.0;
        self.toasts.push(Toast { text, until });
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

    // -- frame poll ---------------------------------------------------------

    /// Called once per frame. Returns true when visible state changed.
    pub fn poll(&mut self, t: f64, tx: &mut Tx) -> bool {
        let dt = (t - self.last_frame).clamp(0.0, 0.25);
        self.last_frame = t;
        self.now = mock::now_secs();
        let mut changed = false;

        // A live backend delivers events on a channel; a resting window draws
        // nothing, so wake just often enough to drain it (the same 500 ms cost
        // GTK's stream had).
        if self.events.is_some() {
            for _ in 0..32 {
                let event = self.events.as_ref().and_then(|rx| rx.try_recv().ok());
                let Some(event) = event else { break };
                self.backend_event(event, tx);
                changed = true;
            }
            tx.wake_after(std::time::Duration::from_millis(500));
        }

        // The delivery tick walks ✓ → ✓✓ → blue ✓✓ over ~1.4 s, each stage a
        // new keyed glyph that springs in.
        if let Some((id, started)) = self.tick.clone() {
            if started < 0.0 {
                self.tick = Some((id.clone(), t));
            } else {
                let elapsed = t - started;
                let want = if elapsed > 1.35 {
                    Tick::Read
                } else if elapsed > 0.40 {
                    Tick::Delivered
                } else {
                    Tick::Sent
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

        // Mock stream: one incoming message every ~3 s while enabled.
        if self.stream {
            tx.wake_after(std::time::Duration::from_millis(500));
            if t - self.stream_at > 3.0 {
                self.stream_at = t;
                self.stream_tick();
                changed = true;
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
        // Back-pagination: reaching the top loads one page. The viewport's
        // `scroll_anchor()` keeps the reader's row in place across the prepend.
        if at_top && !self.loading_older && self.pages < MAX_PAGES && t - self.last_prepend > 1.5
        {
            self.last_prepend = t;
            self.load_older();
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

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// Pick the backend once at startup. The default is the deterministic mock:
/// snapshots, tests and CI never open a session. `BEEPER_LIVE=1` in a build with
/// the `live` feature opens the stored read-only session instead.
fn choose_backend() -> (Rc<dyn Backend>, Option<Receiver<BackendEvent>>) {
    #[cfg(feature = "live")]
    {
        if std::env::var_os("BEEPER_LIVE").is_some() {
            match beeper_lite_ui_model::live::LiveBackend::start() {
                Ok(backend) => {
                    let events = backend.take_events();
                    return (Rc::new(backend), events);
                }
                Err(e) => eprintln!("beeper-lite-rune: live backend failed: {e:#}"),
            }
        }
    }
    let count = std::env::var("BEEPER_MOCK_CHATS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1000);
    (Rc::new(MockBackend::new(count)), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tx() -> Tx {
        Tx::default()
    }

    #[test]
    fn breakpoint_is_the_sum_of_the_minimums() {
        assert_eq!(SIDEBAR_MIN, 368.0);
        assert_eq!(WIDE_AT, 748.0);
        assert!(WIDE_AT >= SIDEBAR_MIN + CHAT_MIN);
    }

    #[test]
    fn selecting_by_id_keeps_drafts_and_marks_read() {
        let mut state = AppState::fixture();
        let first = state.selected.clone();
        let second = state.chats[1].id.clone();
        state.composer.text = "unsent".into();
        state.update(AppMsg::Select(second.clone()), &mut tx());
        assert_eq!(state.selected, second);
        assert!(state.composer.text.is_empty());
        assert_eq!(state.chat(&second).map(|c| c.unread), Some(0));
        state.update(AppMsg::Select(first), &mut tx());
        assert_eq!(state.composer.text, "unsent");
    }

    #[test]
    fn a_missing_id_does_not_switch_or_panic() {
        let mut state = AppState::fixture();
        let before = state.selected.clone();
        state.update(AppMsg::Select("nope".into()), &mut tx());
        assert_eq!(state.selected, before);
    }

    #[test]
    fn sending_requires_a_body_and_appends_a_local_echo() {
        let mut state = AppState::fixture();
        let before = state.timeline.len();
        state.update(AppMsg::Send, &mut tx());
        assert_eq!(state.timeline.len(), before);
        state.composer.text = "hello".into();
        state.update(AppMsg::Send, &mut tx());
        assert_eq!(state.timeline.len(), before + 1);
        assert!(state.composer.text.is_empty());
        assert_eq!(
            state.timeline.last().map(|m| m.body.as_str()),
            Some("hello")
        );
    }

    #[test]
    fn action_msgs_are_clamped() {
        let mut state = AppState::fixture();
        state.update(AppMsg::SwitcherMove(-5), &mut tx());
        assert_eq!(state.switcher_active, 0);
        let n = state.matches().len();
        state.update(AppMsg::SwitcherMove(99), &mut tx());
        assert!(state.switcher_active < n.max(1));
    }

    #[test]
    fn the_stream_lands_in_the_inbox() {
        let mut state = AppState::fixture();
        state.update(AppMsg::StreamTick, &mut tx());
        state.update(AppMsg::StreamTick, &mut tx());
        assert_eq!(state.stream_seq, 2);
        assert!(state.chats.iter().any(|c| !c.preview.is_empty()));
    }

    #[test]
    fn filtering_switches_to_a_visible_chat() {
        let mut state = AppState::fixture();
        let non_pinned = state
            .chats
            .iter()
            .find(|c| !c.pinned)
            .map(|c| c.id.clone());
        let Some(non_pinned) = non_pinned else { return };
        state.update(AppMsg::Select(non_pinned), &mut tx());
        state.update(AppMsg::Filter(InboxFilter::Pinned), &mut tx());
        assert!(state
            .selected_chat()
            .map(|c| c.pinned)
            .unwrap_or(false));
    }

    #[test]
    fn read_only_live_semantics_default_to_no_sending() {
        struct ReadOnly;
        impl Backend for ReadOnly {
            fn label(&self) -> &str {
                "test"
            }
            fn is_live(&self) -> bool {
                true
            }
            fn chats(&self) -> Vec<Chat> {
                Vec::new()
            }
            fn open_chat(&self, _: &str) -> Vec<Msg> {
                Vec::new()
            }
        }
        let state = AppState::with_backend((Rc::new(ReadOnly), None));
        assert!(!state.can_compose(), "a live backend must not send by default");
        assert!(!cfg!(feature = "live-send"));
    }
}
