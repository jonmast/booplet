//! Compact "side window" mode.
//!
//! The user's primary layout is the app tiled as a narrow, full-height window
//! beside another app: one chat, composer at the bottom, no inbox. This module
//! owns the width breakpoints, the ≤40 px icon strip, the one-line compact
//! header, the inline recent-chat list used when no chat is open, chat cycling,
//! the unread-elsewhere cue, and the small state file that remembers all of it.
//!
//! Width policy (AdwBreakpoint watches the window, not the toolkit default):
//!   < 640 px  compact layout (manual override can force it wider)
//!   < 420 px  icon strip hidden; the three actions move into the header
//!   >= 640 px desktop layout unless the user pinned compact mode
//!
//! Only an explicit user action may pin compact mode, and a pin made while the
//! window was already narrow expires as soon as the window is wide enough for
//! the desktop layout. A pinned window wider than 640 px shows a "Compact
//! pinned" affordance that unpins on click.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::model::{ChatSummary, Network};
use crate::paint::{self, Glyph};
use crate::state::{AppState, Counts};
use crate::switch::{Cycler, next_unread};
use crate::ui::chat::ChatPane;
use crate::ui::quick::{self, PickerModel, QuickSwitcher};

pub const COMPACT_MAX_WIDTH: i32 = 640;
pub const STRIP_HIDE_WIDTH: i32 = 420;
const STATE_FILE: &str = "ui-state.json";

/// Schema version of `ui-state.json`.
///
/// v1 had a width-blind `mode` pin that *any* caller could write, including the
/// screenshot hooks (`BEEPER_PREVIEW=compact*`) and old builds that pinned from
/// a wide window where the resize could not take effect on Wayland. Such a pin
/// could not be told apart from a deliberate user choice, so v1 pins are
/// dropped on load (see [`migrate`]): a stale pin must never be able to make
/// compact the only layout.
const STATE_VERSION: u32 = 2;

// ---------------------------------------------------------------------------
// Persisted UI state (data dir, not a cache)
// ---------------------------------------------------------------------------

/// Layout mode. Only `Compact`/`Wide` are pins; `Auto` follows the width
/// breakpoint. `Compact` is the only mode that may hide the desktop layout, so
/// every path that creates it must be a deliberate user action.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Mode {
    #[default]
    Auto,
    Compact,
    Wide,
}

impl Mode {
    fn parse(s: &str) -> Mode {
        match s {
            "compact" => Mode::Compact,
            "wide" => Mode::Wide,
            _ => Mode::Auto,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Compact => "compact",
            Mode::Wide => "wide",
        }
    }
}

/// Is the compact layout in force?
fn resolve_compact(mode: Mode, bp_compact: bool) -> bool {
    match mode {
        Mode::Compact => true,
        Mode::Wide => false,
        Mode::Auto => bp_compact,
    }
}

/// A pin saved by a build that did not record a schema version cannot be
/// trusted: v1 files were written by preview/screenshot runs as well as by the
/// user, and there is no way to distinguish them. Reset once.
fn migrate(version: u32, mode: Mode) -> Mode {
    if version >= STATE_VERSION {
        mode
    } else {
        Mode::Auto
    }
}

/// Does a compact pin have to be dropped?
///
/// Pinning compact while the window is already narrow (below
/// [`COMPACT_MAX_WIDTH`]) changes nothing at that width: the breakpoint would
/// keep the same layout. Such a pin therefore carries no intent to keep compact
/// when the window grows, and must not latch the layout when a compositor tiles
/// the window wide.
fn pin_expires(pinned_while_narrow: bool, now_narrow: bool) -> bool {
    pinned_while_narrow && !now_narrow
}

#[derive(Clone)]
struct SavedUi {
    /// Schema version read from disk (0 when the file predates versioning).
    version: u32,
    mode: Mode,
    /// `has_last_chat` distinguishes "first run" from "the user closed the chat".
    has_last_chat: bool,
    last_chat: Option<String>,
    mru: Vec<String>,
    width: Option<i32>,
    height: Option<i32>,
    /// The file was written with an older schema and should be rewritten with
    /// the current one.
    migrate: bool,
}

impl Default for SavedUi {
    fn default() -> Self {
        SavedUi {
            version: STATE_VERSION,
            mode: Mode::Auto,
            has_last_chat: false,
            last_chat: None,
            mru: Vec::new(),
            width: None,
            height: None,
            migrate: false,
        }
    }
}

fn data_path() -> Option<PathBuf> {
    let dir = if let Some(dir) = std::env::var_os("BEEPERLITE_DATA_DIR") {
        PathBuf::from(dir)
    } else if let Some(base) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(base).join("beeper-lite")
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".local/share/beeper-lite")
    };
    Some(dir.join(STATE_FILE))
}

fn load_saved() -> SavedUi {
    let Some(path) = data_path() else {
        return SavedUi::default();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return SavedUi::default();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return SavedUi::default();
    };
    let version = v.get("version").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let saved_mode = Mode::parse(v.get("mode").and_then(|m| m.as_str()).unwrap_or("auto"));
    let mut s = SavedUi {
        version: STATE_VERSION,
        mode: migrate(version, saved_mode),
        migrate: version < STATE_VERSION,
        last_chat: v
            .get("last_chat")
            .and_then(|c| c.as_str())
            .map(str::to_owned),
        mru: v
            .get("mru")
            .and_then(|m| m.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        width: v.get("width").and_then(|w| w.as_i64()).map(|w| w as i32),
        height: v.get("height").and_then(|h| h.as_i64()).map(|h| h as i32),
        ..Default::default()
    };
    if let Some(last) = v.get("last_chat") {
        s.has_last_chat = !last.is_null() || last.as_str().is_some();
        // `last_chat: null` is an explicit "no chat open" choice.
        if last.is_null() {
            s.has_last_chat = true;
        }
    }
    s
}

/// Last window size, clamped to something usable on a tiled desktop. Read
/// before the window is created so a side window reopens the same shape.
pub fn saved_window_size() -> Option<(i32, i32)> {
    let s = load_saved();
    let w = s.width?;
    let h = s.height?;
    if w < 260 || h < 400 {
        return None;
    }
    Some((w.clamp(260, 2560), h.clamp(400, 2200)))
}

fn write_saved(s: &SavedUi) {
    let Some(path) = data_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = serde_json::json!({
        "version": s.version,
        "mode": s.mode.as_str(),
        "last_chat": s.last_chat,
        "mru": s.mru,
        "width": s.width,
        "height": s.height,
    });
    let _ = std::fs::write(&path, format!("{body}\n"));
}

// ---------------------------------------------------------------------------
// Compact shell
// ---------------------------------------------------------------------------

pub struct CompactShell {
    state: std::rc::Weak<AppState>,
    /// Self-reference set right after construction; lets timers call back into
    /// the shell without holding it alive.
    me: RefCell<std::rc::Weak<CompactShell>>,
    window: adw::ApplicationWindow,
    app_header: adw::HeaderBar,
    rail: gtk::Revealer,
    inbox: gtk::Box,
    chat_stack: gtk::Stack,
    chat: Rc<ChatPane>,
    quick: Rc<QuickSwitcher>,

    /// One-line chat header (wrapped in a window handle so it drags).
    pub header_wrap: gtk::WindowHandle,
    header_list: gtk::Button,
    header_avatar: gtk::DrawingArea,
    header_badge: gtk::DrawingArea,
    header_name: gtk::Label,
    header_net: gtk::Label,
    header_unread: gtk::Button,
    header_search: gtk::Button,
    header_menu: gtk::Button,
    header_info: gtk::Button,
    /// "Compact pinned" affordance, only visible when a pin keeps compact mode
    /// on a window that is wide enough for the desktop layout.
    header_pin: gtk::Button,

    /// Thin icon strip shown when there is enough width for it.
    pub strip: gtk::Box,
    strip_unread: gtk::Button,
    strip_search: gtk::Button,
    strip_settings: gtk::Button,

    recent: RecentPane,

    bp_compact: Cell<bool>,
    bp_narrow: Cell<bool>,
    /// Persisted (pinning) mode. `Auto` follows the breakpoints.
    mode: Cell<Mode>,
    /// The current compact pin was made while the breakpoint already forced the
    /// compact layout; it must not survive a resize past the breakpoint.
    pin_narrow: Cell<bool>,
    effective: Cell<bool>,

    last_elsewhere: Cell<u32>,
    pulse_gen: Rc<Cell<u64>>,

    mru: RefCell<Vec<String>>,
    cycle: RefCell<Option<(Cycler, Instant)>>,
    suppress_mru: Cell<bool>,

    saved: RefCell<SavedUi>,
    save_gen: Rc<Cell<u64>>,
    pending_restore: Cell<bool>,
    list_viewed: Cell<bool>,
    /// Desktop size to come back to when leaving a manually pinned compact mode.
    prev_size: RefCell<Option<(i32, i32)>>,
}

impl CompactShell {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        state: &Rc<AppState>,
        window: &gtk::ApplicationWindow,
        app_header: &adw::HeaderBar,
        rail: &gtk::Revealer,
        inbox: &gtk::Box,
        chat_stack: &gtk::Stack,
        chat: &Rc<ChatPane>,
        quick: &Rc<QuickSwitcher>,
    ) -> Rc<CompactShell> {
        let saved = load_saved();

        // ---- one-line header ---------------------------------------------
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("bp-compacthead");
        header.set_hexpand(true);

        let header_list = paint::icon_button(Glyph::Menu, 15, "All chats  ·  Ctrl K");
        header_list.add_css_class("bp-compactbtn");

        let header_avatar = paint::chat_avatar(String::new(), 0, true, false, Vec::new(), 30, true);
        let header_badge = paint::network_badge(Network::Sms, 12, Some(paint::surface()));
        let badge_overlay = gtk::Overlay::new();
        badge_overlay.set_child(Some(&header_avatar));
        badge_overlay.add_overlay(&header_badge);
        badge_overlay.set_valign(gtk::Align::Center);
        header_badge.set_halign(gtk::Align::End);
        header_badge.set_valign(gtk::Align::End);

        let header_name = gtk::Label::new(None);
        header_name.add_css_class("bp-compactname");
        header_name.set_xalign(0.0);
        header_name.set_hexpand(true);
        header_name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        header_name.set_single_line_mode(true);
        // Network/subtitle line: the compact header keeps one text line, so the
        // network name sits next to the title (and the full account/participant
        // detail is in the tooltip).
        let header_net = gtk::Label::new(None);
        header_net.add_css_class("bp-compactnet");
        header_net.set_xalign(0.0);
        header_net.set_visible(false);

        let header_unread = unread_button(false);
        let header_search = paint::icon_button(Glyph::Search, 16, "Search chats  ·  Ctrl K");
        header_search.add_css_class("bp-compactbtn");
        let header_menu = paint::icon_button(Glyph::Sliders, 16, "Settings & appearance");
        header_menu.add_css_class("bp-compactbtn");
        let header_info = paint::icon_button(Glyph::Info, 16, "Chat info");
        header_info.add_css_class("bp-compactbtn");
        let header_pin = pin_button();

        header.append(&header_list);
        header.append(&badge_overlay);
        header.append(&header_name);
        header.append(&header_net);
        header.append(&header_pin);
        header.append(&header_unread);
        header.append(&header_search);
        header.append(&header_menu);
        header.append(&header_info);

        let header_wrap = gtk::WindowHandle::new();
        header_wrap.add_css_class("bp-compactheadwrap");
        header_wrap.set_child(Some(&header));

        // ---- thin icon strip ---------------------------------------------
        let strip = gtk::Box::new(gtk::Orientation::Vertical, 6);
        strip.add_css_class("bp-strip");
        strip.set_width_request(40);
        strip.set_halign(gtk::Align::Start);
        strip.set_valign(gtk::Align::Fill);

        let strip_search = paint::icon_button(Glyph::Search, 16, "Search chats  ·  Ctrl K");
        strip_search.add_css_class("bp-stripbtn");
        let strip_unread = unread_button(true);
        let strip_spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        strip_spacer.set_vexpand(true);
        let strip_settings = paint::icon_button(Glyph::Sliders, 16, "Settings & appearance");
        strip_settings.add_css_class("bp-stripbtn");
        strip.append(&strip_search);
        strip.append(&strip_unread);
        strip.append(&strip_spacer);
        strip.append(&strip_settings);

        let recent = RecentPane::new(state);
        chat_stack.add_named(&recent.root, Some("recent"));

        let shell = Rc::new(CompactShell {
            state: Rc::downgrade(state),
            me: RefCell::new(std::rc::Weak::new()),
            window: window
                .clone()
                .downcast::<adw::ApplicationWindow>()
                .expect("Adw window"),
            app_header: app_header.clone(),
            rail: rail.clone(),
            inbox: inbox.clone(),
            chat_stack: chat_stack.clone(),
            chat: chat.clone(),
            quick: quick.clone(),
            header_wrap,
            header_list,
            header_avatar,
            header_badge,
            header_name,
            header_net,
            header_unread,
            header_search,
            header_menu,
            header_info,
            header_pin,
            strip: strip.clone(),
            strip_unread,
            strip_search,
            strip_settings,
            recent,
            bp_compact: Cell::new(false),
            bp_narrow: Cell::new(false),
            mode: Cell::new(saved.mode),
            pin_narrow: Cell::new(false),
            effective: Cell::new(false),
            last_elsewhere: Cell::new(0),
            pulse_gen: Rc::new(Cell::new(0)),
            mru: RefCell::new(saved.mru.clone()),
            cycle: RefCell::new(None),
            suppress_mru: Cell::new(false),
            saved: RefCell::new(saved),
            save_gen: Rc::new(Cell::new(0)),
            pending_restore: Cell::new(true),
            list_viewed: Cell::new(false),
            prev_size: RefCell::new(None),
        });

        shell.wire();
        shell.install_breakpoints();
        *shell.me.borrow_mut() = Rc::downgrade(&shell);
        shell.apply();
        // Rewrite a v1 file once so a pin from the buggy schema cannot come
        // back after a restart.
        if shell.saved.borrow().migrate {
            shell.save_now();
        }
        shell
    }

    fn wire(self: &Rc<Self>) {
        {
            let weak = Rc::downgrade(self);
            self.header_list.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.show_recent();
                }
            });
        }
        // Search / menu buttons in both the strip and the narrow header.
        for button in [&self.strip_search, &self.header_search] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.quick.show();
                }
            });
        }
        for button in [&self.strip_unread, &self.header_unread] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.jump_unread(true);
                }
            });
        }
        for button in [&self.strip_settings, &self.header_menu] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |btn| {
                if let Some(shell) = weak.upgrade() {
                    shell.popup_menu(btn.clone());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.header_info.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade()
                    && let Some(state) = shell.state.upgrade()
                {
                    if let Some(split) = &*state.info_split.borrow() {
                        let show = !split.shows_sidebar();
                        split.set_show_sidebar(show);
                        if show
                            && let Some(chat) = state.current_chat.borrow().clone()
                            && let Some(pane) = &*state.chat.borrow()
                        {
                            pane.info.refresh(&chat);
                        }
                    }
                }
            });
        }
        {
            let pin = self.header_pin.clone();
            let recent_pin = self.recent.pin_btn.clone();
            for button in [pin, recent_pin] {
                let weak = Rc::downgrade(self);
                button.connect_clicked(move |_| {
                    if let Some(shell) = weak.upgrade() {
                        shell.set_override(Mode::Auto);
                    }
                });
            }
        }
        {
            let weak = Rc::downgrade(self);
            // A remap (workspace move, output hotplug, hide/show) can arrive with
            // a different width and without a breakpoint transition; re-resolve
            // the mode instead of trusting the last allocation. The width at map
            // time is still 0, so wait for the first allocation.
            self.window.connect_map(move |_| {
                let weak = weak.clone();
                glib::timeout_add_local_once(Duration::from_millis(60), move || {
                    if let Some(shell) = weak.upgrade() {
                        shell.apply();
                    }
                });
            });
        }
        {
            let weak = Rc::downgrade(self);
            let window = self.window.clone();
            self.window.connect_close_request(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.snapshot_size();
                    shell.save_now();
                }
                let _ = &window;
                glib::Propagation::Proceed
            });
        }
        // Recent list opens chats through the app state.
        self.recent.wire();
        {
            let weak = Rc::downgrade(self);
            *self.recent.on_back.borrow_mut() = Some(Box::new(move || {
                if let Some(shell) = weak.upgrade() {
                    shell.back_to_chat();
                }
            }));
        }
        {
            let weak = Rc::downgrade(self);
            self.recent.menu_btn.connect_clicked(move |btn| {
                if let Some(shell) = weak.upgrade() {
                    shell.popup_menu(btn.clone());
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.recent.unread_btn.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.jump_unread(true);
                }
            });
        }
        if std::env::var_os("BEEPER_LAYOUT_TRACE").is_some() {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(1200), move || {
                if let Some(shell) = weak.upgrade() {
                    eprintln!(
                        "LAYOUT window={} strip={} head={} inbox={} stack={} chat={} scroller={} list={} mins: header={} composer={} timeline={}",
                        shell.window.width(),
                        shell.strip.width(),
                        shell.header_wrap.width(),
                        shell.inbox.width(),
                        shell.chat_stack.width(),
                        shell.chat.root.width(),
                        shell.chat.scroller().width(),
                        shell.chat.list().width(),
                        shell
                            .chat
                            .header
                            .measure(gtk::Orientation::Horizontal, -1)
                            .0,
                        shell
                            .chat
                            .composer
                            .root
                            .measure(gtk::Orientation::Horizontal, -1)
                            .0,
                        shell
                            .chat
                            .scroller()
                            .measure(gtk::Orientation::Horizontal, -1)
                            .0,
                    );
                }
            });
        }
    }

    fn install_breakpoints(self: &Rc<Self>) {
        let compact = adw::Breakpoint::new(
            adw::BreakpointCondition::parse(&format!("max-width: {}px", COMPACT_MAX_WIDTH - 1))
                .expect("valid breakpoint"),
        );
        {
            let weak = Rc::downgrade(self);
            compact.connect_apply(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.bp_compact.set(true);
                    shell.apply();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            compact.connect_unapply(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.bp_compact.set(false);
                    shell.apply();
                }
            });
        }
        self.window.add_breakpoint(compact);

        // AdwWindow keeps a single *current* breakpoint (the last matching
        // one), so a second breakpoint for < 420 px would unapply the compact
        // one at exactly the widths the side window uses (400 px): the desktop
        // layout stayed in place and the window clipped. Track the narrow
        // sub-state from the real width instead, and use its transition to
        // re-run `apply`.
        let weak = Rc::downgrade(self);
        self.window
            .connect_notify_local(Some("width"), move |window, _| {
                if let Some(shell) = weak.upgrade() {
                    let width = window.width();
                    let narrow = width > 0 && width < STRIP_HIDE_WIDTH;
                    if shell.bp_narrow.get() != narrow {
                        shell.apply();
                    }
                }
            });
    }

    // -- mode --------------------------------------------------------------

    pub fn is_compact(&self) -> bool {
        self.effective.get()
    }

    fn apply(&self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        // A pin made while the window was already narrow does not mean "keep
        // compact when this window grows": it changed nothing when it was made.
        // Drop it the moment the window crosses the breakpoint so a resize to a
        // wide workspace always brings the desktop layout back.
        if pin_expires(self.pin_narrow.get(), self.bp_compact.get()) {
            self.mode.set(Mode::Auto);
            self.pin_narrow.set(false);
            self.saved.borrow_mut().mode = Mode::Auto;
            self.save_soon();
        }
        let mode = self.mode.get();
        // `AdwWindow` keeps one current breakpoint, so the < 420 px sub-state
        // comes from the real allocation rather than a second breakpoint.
        let width = self.window.width();
        let bp_narrow = width > 0 && width < STRIP_HIDE_WIDTH;
        self.bp_narrow.set(bp_narrow);
        let compact = resolve_compact(mode, self.bp_compact.get());
        let narrow = compact && bp_narrow;
        if self.effective.replace(compact) != compact {
            state.compact_mode.set(compact);
            self.chat.set_compact(compact);
            self.quick.set_compact(compact);
        } else {
            state.compact_mode.set(compact);
        }

        // Layout swap: compact hides the rail and the inbox split (including
        // its drag handle); the app title bar is replaced by the chat's own
        // one-line header.
        self.rail.set_visible(!compact);
        self.inbox.set_visible(!compact);
        self.app_header.set_visible(!compact);
        self.strip.set_visible(compact && !narrow);
        // A pin that keeps compact mode on a window wide enough for the desktop
        // layout must say so; otherwise it is indistinguishable from the bug it
        // used to cause.
        let pinned = compact && !self.bp_compact.get();
        self.header_pin.set_visible(pinned);
        self.recent.pin_btn.set_visible(pinned);
        // Below 420 px the strip is hidden and its three actions live in the
        // header instead.
        self.header_search.set_visible(narrow);
        self.header_menu.set_visible(narrow);
        self.recent.set_actions(narrow);

        if std::env::var_os("BEEPER_LAYOUT_TRACE").is_some() {
            // One line per transition: the headless layout test (and bug
            // reports) need to see the mode resolution, not a screenshot.
            eprintln!(
                "LAYOUT apply width={} bp_compact={} bp_narrow={} mode={} pin_narrow={} compact={} pinned={}",
                self.window.width(),
                self.bp_compact.get(),
                self.bp_narrow.get(),
                mode.as_str(),
                self.pin_narrow.get(),
                compact,
                pinned
            );
        }

        self.sync_content();
        self.sync_header();
        self.update_unread(true);
        self.window.queue_resize();
        self.window.queue_draw();
    }

    fn sync_content(&self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let has_chat = state.current_chat.borrow().is_some();
        if self.effective.get() {
            let show_list = !has_chat || self.list_viewed.get();
            if show_list {
                self.chat_stack.set_visible_child_name("recent");
                self.recent.refresh();
                if !has_chat {
                    self.recent.focus_entry();
                }
            } else {
                self.chat_stack.set_visible_child_name("chat");
            }
            self.header_wrap.set_visible(has_chat && !show_list);
        } else {
            self.chat_stack.set_visible_child_name("chat");
            self.header_wrap.set_visible(false);
        }
        // Mode/child swaps can otherwise leave a stale surface allocation
        // until the next user resize (seen once in headless QA).
        self.chat_stack.queue_resize();
        self.window.queue_resize();
        self.window.queue_draw();
    }

    pub fn show_recent(&self) {
        if !self.effective.get() {
            return;
        }
        self.list_viewed.set(true);
        self.sync_content();
    }

    /// Return from the recent list to the chat that stayed open underneath.
    pub fn back_to_chat(&self) {
        self.list_viewed.set(false);
        self.sync_content();
    }

    pub fn is_showing_list(&self) -> bool {
        self.effective.get() && self.list_viewed.get()
    }

    fn sync_header(&self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let Some(chat) = state.current_chat.borrow().clone() else {
            self.header_name.set_label("Chats");
            self.header_net.set_visible(false);
            return;
        };
        let (name, network, label, seed, is_dm, phone, members, avatar_url) = {
            let d = chat.data();
            (
                d.name.clone(),
                d.network,
                d.avatar_label.clone(),
                d.avatar_seed,
                d.is_dm,
                d.avatar_phone,
                d.member_names.clone(),
                d.avatar_url.clone(),
            )
        };
        self.header_name.set_label(&name);
        self.header_net.set_label(network.label());
        self.header_net.set_visible(true);
        let detail = if is_dm {
            format!("{name} · {} · direct message", network.label())
        } else {
            format!(
                "{name} · {} · {} people",
                network.label(),
                members.len().max(1)
            )
        };
        self.header_name.set_tooltip_text(Some(&detail));
        self.header_net.set_tooltip_text(Some(&detail));
        if let Some(mxc) = &avatar_url {
            state.ensure_avatar(mxc, 30);
        }
        let avatar_key = avatar_url.map(|m| format!("avatar:{m}@60"));
        let textures = state.textures.clone();
        self.header_avatar.set_draw_func(move |_a, cr, w, h| {
            let s = w.min(h) as f64;
            if let Some(key) = &avatar_key
                && let Some(texture) = textures.borrow_mut().get(key)
            {
                paint::draw_texture_cover(cr, 0.0, 0.0, s, s, texture, s / 2.0);
                return;
            }
            paint::draw_chat_avatar(cr, s, &label, seed, is_dm, phone, &members, true);
        });
        self.header_badge.set_draw_func(move |_a, cr, w, h| {
            paint::draw_network_badge(cr, w.min(h) as f64, network, Some(paint::surface()), false);
        });
    }

    // -- unread elsewhere --------------------------------------------------

    fn unread_ids(&self) -> Vec<String> {
        let Some(state) = self.state.upgrade() else {
            return Vec::new();
        };
        let current = state
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| c.data().id.clone());
        let mut rows: Vec<(i64, String)> = Vec::new();
        for i in 0..state.store.n_items() {
            let Some(chat) = state
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
            else {
                continue;
            };
            let d = chat.data();
            if d.hidden || d.archived || d.low_priority || d.unread == 0 {
                continue;
            }
            if current.as_deref() == Some(d.id.as_str()) {
                continue;
            }
            rows.push((d.ts, d.id.clone()));
        }
        rows.sort_by_key(|(ts, _)| -ts);
        rows.into_iter().map(|(_, id)| id).collect()
    }

    fn update_unread(&self, allow_pulse: bool) {
        let ids = self.unread_ids();
        let count = ids.len() as u32;
        let label_text = if count > 99 {
            "99+".to_string()
        } else {
            count.to_string()
        };
        if count > 0 {
            if let Some(label) = self
                .strip_unread
                .child()
                .and_then(|c| c.downcast::<gtk::Label>().ok())
            {
                label.set_label(&label_text);
            }
            self.strip_unread.set_tooltip_text(Some(&format!(
                "{count} unread chat{} elsewhere · Alt ↓ to jump",
                if count == 1 { "" } else { "s" }
            )));
            self.strip_unread.set_visible(true);
        } else {
            self.strip_unread.set_visible(false);
        }
        // The header carries the indicator only when the strip is not there.
        if let Some(label) = self
            .header_unread
            .child()
            .and_then(|c| c.downcast::<gtk::Label>().ok())
        {
            label.set_label(&label_text);
        }
        self.header_unread
            .set_visible(count > 0 && self.bp_narrow.get());
        self.header_unread.set_tooltip_text(Some(&format!(
            "{count} unread chat{} elsewhere · Alt ↓ to jump",
            if count == 1 { "" } else { "s" }
        )));
        // The recent list only needs its own jump/settings affordances when
        // the strip is hidden (below 420 px).
        if let Some(label) = self
            .recent
            .unread_btn
            .child()
            .and_then(|c| c.downcast::<gtk::Label>().ok())
        {
            label.set_label(&label_text);
        }
        self.recent
            .unread_btn
            .set_visible(count > 0 && self.effective.get() && self.bp_narrow.get());
        if allow_pulse
            && self.effective.get()
            && count > self.last_elsewhere.get()
            && self
                .state
                .upgrade()
                .is_some_and(|s| s.current_chat.borrow().is_some())
        {
            self.pulse();
        }
        self.last_elsewhere.set(count);
    }

    fn pulse(&self) {
        let generation = self.pulse_gen.get() + 1;
        self.pulse_gen.set(generation);
        let pulse_gen = self.pulse_gen.clone();
        let buttons = [self.strip_unread.clone(), self.header_unread.clone()];
        for b in &buttons {
            b.remove_css_class("pulse");
        }
        glib::idle_add_local_once(move || {
            for b in &buttons {
                b.add_css_class("pulse");
            }
        });
        let buttons = [self.strip_unread.clone(), self.header_unread.clone()];
        glib::timeout_add_local_once(Duration::from_millis(1100), move || {
            if pulse_gen.get() == generation {
                for b in &buttons {
                    b.remove_css_class("pulse");
                }
            }
        });
    }

    // -- jumping / cycling -------------------------------------------------

    pub fn jump_unread(&self, forward: bool) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut ids = self.unread_ids();
        let current = state
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| c.data().id.clone());
        if ids.is_empty() {
            state.flash_toast("No unread chats");
            return;
        }
        if let Some(current) = &current {
            // Keep the current chat in the ordering so Alt ↑/↓ can step in
            // both directions, but skip it as a destination.
            let mut all = ids.clone();
            if !all.contains(current) {
                all.push(current.clone());
                all.sort_by_key(|id| state.chat_by_id(id).map(|c| -c.data().ts).unwrap_or(0));
            }
            if let Some(next) = next_unread(&all, Some(current), forward)
                && &next != current
            {
                ids = vec![next];
            } else {
                state.flash_toast("No other unread chats");
                return;
            }
        }
        ids.sort_by_key(|id| state.chat_by_id(id).map(|c| -c.data().ts).unwrap_or(0));
        if let Some(next) = ids.first()
            && let Some(chat) = state.chat_by_id(next)
        {
            self.suppress_mru.set(true);
            state.open_chat(&chat);
            self.suppress_mru.set(false);
            if let Some(pane) = &*state.chat.borrow() {
                pane.focus_composer();
            }
        }
    }

    pub fn cycle_recent(&self, forward: bool) {
        let now = Instant::now();
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let current = state
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| c.data().id.clone());
        let mut slot = self.cycle.borrow_mut();
        let fresh = slot
            .as_ref()
            .map(|(_, t)| now.duration_since(*t) < Duration::from_secs(4))
            .unwrap_or(false);
        if !fresh {
            let order = self.cycle_order(&state);
            *slot = Some((Cycler::new(order, current.as_deref()), now));
        }
        let Some((cycler, last)) = slot.as_mut() else {
            return;
        };
        *last = now;
        let next = cycler.step(forward);
        drop(slot);
        let Some(next) = next else {
            state.flash_toast("No recent chats");
            return;
        };
        if Some(&next) == current.as_ref() {
            return;
        }
        if let Some(chat) = state.chat_by_id(&next) {
            self.suppress_mru.set(true);
            state.open_chat(&chat);
            self.suppress_mru.set(false);
            if let Some(pane) = &*state.chat.borrow() {
                pane.focus_composer();
            }
        }
    }

    /// MRU first, then remaining chats by recency, so Ctrl+Tab is useful even
    /// before several chats have been opened in this run.
    fn cycle_order(&self, state: &AppState) -> Vec<String> {
        let mut order: Vec<String> = self
            .mru
            .borrow()
            .iter()
            .filter(|id| state.chat_by_id(id).is_some())
            .cloned()
            .collect();
        let mut rest: Vec<(i64, String)> = Vec::new();
        for i in 0..state.store.n_items() {
            if let Some(chat) = state
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
            {
                let d = chat.data();
                if d.hidden || order.iter().any(|id| id == &d.id) {
                    continue;
                }
                rest.push((d.ts, d.id.clone()));
            }
        }
        rest.sort_by_key(|(ts, _)| -ts);
        order.extend(rest.into_iter().take(30).map(|(_, id)| id));
        order
    }

    // -- state hooks -------------------------------------------------------

    pub fn on_chat_opened(&self, chat: &ChatSummary) {
        if !self.suppress_mru.get() {
            let id = chat.data().id.clone();
            let mut mru = self.mru.borrow_mut();
            mru.retain(|x| x != &id);
            mru.insert(0, id);
            mru.truncate(40);
        }
        self.list_viewed.set(false);
        {
            let mut saved = self.saved.borrow_mut();
            saved.last_chat = Some(chat.data().id.clone());
            saved.has_last_chat = true;
            saved.mru = self.mru.borrow().clone();
        }
        self.sync_content();
        self.sync_header();
        self.update_unread(false);
        self.save_soon();
    }

    pub fn on_chat_closed(&self) {
        {
            let mut saved = self.saved.borrow_mut();
            saved.last_chat = None;
            saved.has_last_chat = true;
        }
        self.list_viewed.set(false);
        self.sync_content();
        self.update_unread(false);
        self.save_soon();
    }

    pub fn on_counts_refreshed(&self, _counts: &Counts) {
        self.update_unread(true);
        if !self.pending_restore.get() {
            return;
        }
        let Some(state) = self.state.upgrade() else {
            return;
        };
        if state.sort_model.n_items() == 0 {
            return;
        }
        self.pending_restore.set(false);
        let saved = self.saved.borrow().clone();
        if state.current_chat.borrow().is_some() {
            return;
        }
        if let Some(id) = saved.last_chat
            && let Some(chat) = state.chat_by_id(&id)
        {
            state.open_chat(&chat);
            return;
        }
        if !saved.has_last_chat {
            // First run: behave like the desktop shell and open something.
            crate::ui::open_first_chat(&state);
        }
    }

    // -- menu --------------------------------------------------------------

    fn popup_menu(self: &Rc<Self>, anchor: gtk::Button) {
        let state = self.state.clone();
        let popover = gtk::Popover::new();
        popover.set_parent(&anchor);
        popover.set_has_arrow(false);
        popover.add_css_class("bp-menu");
        let box_ = gtk::Box::new(gtk::Orientation::Vertical, 2);
        box_.add_css_class("bp-menubox");

        let search = gtk::Button::with_label("Search chats  ·  Ctrl K");
        search.add_css_class("bp-menubtn");
        box_.append(&search);
        let recent = gtk::Button::with_label("Recent chats");
        recent.add_css_class("bp-menubtn");
        box_.append(&recent);
        let unread = gtk::Button::with_label("Jump to unread  ·  Alt ↓");
        unread.add_css_class("bp-menubtn");
        box_.append(&unread);

        box_.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let mode = gtk::Button::with_label(if self.effective.get() {
            "✓  Compact side window"
        } else {
            "Compact side window  ·  Ctrl Shift M"
        });
        mode.add_css_class("bp-menubtn");
        box_.append(&mode);
        if self.mode.get() != Mode::Auto {
            let auto = gtk::Button::with_label("Follow window width (automatic)");
            auto.add_css_class("bp-menubtn");
            box_.append(&auto);
            let weak = Rc::downgrade(self);
            let p = popover.clone();
            auto.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.set_override(Mode::Auto);
                    p.popdown();
                }
            });
        }
        let hint = gtk::Label::new(Some(
            if self.mode.get() == Mode::Compact && !self.bp_compact.get() {
                "Pinned compact on a wide window. Unpin here or with Ctrl Shift M; compact follows the width below 640 px."
            } else {
                "Compact mode follows the window below 640 px. Shortcut: Ctrl Shift M."
            },
        ));
        hint.add_css_class("bp-menuhint");
        hint.set_wrap(true);
        hint.set_max_width_chars(34);
        hint.set_xalign(0.0);
        box_.append(&hint);

        box_.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        // Appearance follows the same switch as the desktop menu.
        let style_manager = adw::StyleManager::default();
        let appearance = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        appearance.add_css_class("bp-menuro");
        let label = gtk::Label::new(Some("Dark mode"));
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.add_css_class("bp-menulabel");
        let dark = gtk::Switch::new();
        dark.set_active(style_manager.is_dark());
        dark.set_valign(gtk::Align::Center);
        appearance.append(&label);
        appearance.append(&dark);
        box_.append(&appearance);
        {
            let sm = style_manager.clone();
            dark.connect_notify_local(Some("active"), move |sw, _| {
                sm.set_color_scheme(if sw.is_active() {
                    adw::ColorScheme::ForceDark
                } else {
                    adw::ColorScheme::ForceLight
                });
            });
        }

        let accounts = gtk::Button::with_label("Accounts & networks");
        accounts.add_css_class("bp-menubtn");
        let info = gtk::Button::with_label("Chat info  ·  Ctrl I");
        info.add_css_class("bp-menubtn");
        box_.append(&accounts);
        box_.append(&info);

        let quit = gtk::Button::with_label("Quit beeper-lite");
        quit.add_css_class("bp-menubtn");
        box_.append(&quit);

        popover.set_child(Some(&box_));

        {
            let quick = self.quick.clone();
            let p = popover.clone();
            search.connect_clicked(move |_| {
                quick.show();
                p.popdown();
            });
        }
        {
            let weak = Rc::downgrade(self);
            let p = popover.clone();
            recent.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.show_recent();
                    p.popdown();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let p = popover.clone();
            unread.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.jump_unread(true);
                    p.popdown();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            let p = popover.clone();
            mode.connect_clicked(move |_| {
                if let Some(shell) = weak.upgrade() {
                    shell.toggle_manual();
                    p.popdown();
                }
            });
        }
        {
            let weak = state.clone();
            let p = popover.clone();
            accounts.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    crate::ui::accounts::open(&state);
                }
                p.popdown();
            });
        }
        {
            let weak = state.clone();
            let p = popover.clone();
            info.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade()
                    && let Some(split) = &*state.info_split.borrow()
                {
                    let show = !split.shows_sidebar();
                    split.set_show_sidebar(show);
                    if show
                        && let Some(chat) = state.current_chat.borrow().clone()
                        && let Some(pane) = &*state.chat.borrow()
                    {
                        pane.info.refresh(&chat);
                    }
                }
                p.popdown();
            });
        }
        {
            let window = self.window.clone();
            quit.connect_clicked(move |_| window.close());
        }

        let rect = gtk::gdk::Rectangle::new(0, anchor.height(), anchor.width(), 0);
        popover.set_pointing_to(Some(&rect));
        popover.popup();
    }

    // -- manual mode -------------------------------------------------------

    pub fn toggle_manual(&self) {
        let next = if self.mode.get() != Mode::Auto {
            Mode::Auto
        } else if self.bp_compact.get() {
            Mode::Wide
        } else {
            Mode::Compact
        };
        self.set_override(next);
    }

    /// User pin (Ctrl+Shift+M, the menu, or the "Compact pinned" pill). This is
    /// the only path allowed to persist a pin.
    pub fn set_override(&self, mode: Mode) {
        self.set_override_inner(mode, true)
    }

    /// Pin for a screenshot/preview run: applies the layout but never writes it
    /// to the data dir. `BEEPER_PREVIEW=compact` used to persist a permanent,
    /// width-blind pin — the cause of a compact-only window on a wide monitor.
    fn set_preview_override(&self, mode: Mode) {
        self.set_override_inner(mode, false)
    }

    fn set_override_inner(&self, mode: Mode, persist: bool) {
        let was = self.effective.get();
        self.mode.set(mode);
        self.pin_narrow
            .set(mode == Mode::Compact && self.bp_compact.get());
        if persist {
            self.saved.borrow_mut().mode = mode;
        }
        self.apply();
        let now = self.effective.get();
        // Pinning compact from a desktop-sized window also reshapes the window
        // into a side window (and restores the old shape when unpinned), so the
        // manual toggle does what people expect without dragging the edge.
        if !was && now && !self.bp_compact.get() {
            let (w, h) = (self.window.width(), self.window.height());
            if w > 520 {
                *self.prev_size.borrow_mut() = Some((w, h));
            }
            let height = if h >= 400 { h } else { 900 };
            self.window.set_default_size(420, height);
        } else if was && !now {
            let (w, h) = self.prev_size.borrow().unwrap_or((1100, 820));
            self.window.set_default_size(w.max(900), h.max(600));
        }
        if persist {
            self.save_soon();
        }
    }

    // -- persistence -------------------------------------------------------

    fn snapshot_size(&self) {
        let (w, h) = (self.window.width(), self.window.height());
        if w > 0 && h > 0 {
            let mut saved = self.saved.borrow_mut();
            saved.width = Some(w);
            saved.height = Some(h);
        }
    }

    fn save_now(&self) {
        self.snapshot_size();
        {
            let mut saved = self.saved.borrow_mut();
            saved.mru = self.mru.borrow().clone();
        }
        write_saved(&self.saved.borrow());
    }

    fn save_soon(&self) {
        let generation = self.save_gen.get() + 1;
        self.save_gen.set(generation);
        let save_gen = self.save_gen.clone();
        let weak = self.me.borrow().clone();
        glib::timeout_add_local_once(Duration::from_millis(350), move || {
            if save_gen.get() == generation
                && let Some(shell) = weak.upgrade()
            {
                shell.save_now();
            }
        });
    }
}

fn unread_button(strip: bool) -> gtk::Button {
    let button = gtk::Button::new();
    let label = gtk::Label::new(None);
    if strip {
        button.add_css_class("bp-strip-unread");
        label.add_css_class("bp-unreadpill");
    } else {
        button.add_css_class("bp-unreadbtn");
        label.add_css_class("bp-unreadpill");
    }
    button.set_child(Some(&label));
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some("Unread chats elsewhere"));
    button.set_visible(false);
    button
}

/// "Compact pinned" pill.
///
/// A pin is the only way the desktop layout can be overridden on a wide window,
/// so it has to be visible and one click away from being undone. Without this
/// a stale pin is indistinguishable from a broken layout.
fn pin_button() -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    let label = gtk::Label::new(Some("Compact pinned"));
    label.add_css_class("bp-key");
    button.set_child(Some(&label));
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some(
        "Compact mode is pinned, so this window uses the single-chat layout. \
         Click or press Ctrl+Shift+M to unpin it.",
    ));
    button.set_visible(false);
    button
}

// ---------------------------------------------------------------------------
// Inline recent-chat list (compact empty state)
// ---------------------------------------------------------------------------

type OnBack = Rc<RefCell<Option<Box<dyn Fn()>>>>;

struct RecentPane {
    root: gtk::Box,
    entry: gtk::SearchEntry,
    list: gtk::ListView,
    selection: gtk::SingleSelection,
    model: Rc<PickerModel>,
    empty: gtk::Label,
    caption: gtk::Label,
    state: Rc<AppState>,
    unread_btn: gtk::Button,
    /// Same "Compact pinned" escape hatch as the one-line header, for when the
    /// recent list is the visible stack child.
    pin_btn: gtk::Button,
    menu_btn: gtk::Button,
    on_back: OnBack,
}

impl RecentPane {
    fn new(state: &Rc<AppState>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("bp-recent");
        // A GtkStack child must fill; without this a hidden-at-startup child
        // can be allocated at its natural size in some compositor races.
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_halign(gtk::Align::Fill);
        root.set_valign(gtk::Align::Fill);

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        head.add_css_class("bp-recent-head");
        let title = gtk::Label::new(Some("Chats"));
        title.add_css_class("bp-recent-title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let unread_btn = unread_button(false);
        let menu_btn = paint::icon_button(Glyph::Sliders, 15, "Settings & appearance");
        menu_btn.add_css_class("bp-compactbtn");
        menu_btn.set_visible(false);
        let pin_btn = pin_button();
        let keycap = gtk::Label::new(Some("Ctrl K"));
        keycap.add_css_class("bp-key");
        head.append(&title);
        head.append(&unread_btn);
        head.append(&pin_btn);
        head.append(&menu_btn);
        head.append(&keycap);

        let entry = gtk::SearchEntry::new();
        entry.add_css_class("bp-quickentry");
        entry.add_css_class("bp-recententry");
        entry.set_placeholder_text(Some("Search chats…"));

        let caption = gtk::Label::new(Some("Unread first, then recent"));
        caption.add_css_class("bp-recent-caption");
        caption.set_xalign(0.0);

        let model = Rc::new(quick::picker_model(state));
        let factory = quick::chat_row_factory(state);
        let selection = gtk::SingleSelection::new(Some(model.sorted.clone()));
        selection.set_autoselect(true);
        selection.set_can_unselect(false);
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
        list.add_css_class("bp-quicklist");
        list.set_single_click_activate(true);

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_child(Some(&list));
        scroll.set_vexpand(true);

        let empty = gtk::Label::new(Some("No chats match that."));
        empty.add_css_class("bp-empty-sub");
        empty.set_margin_top(28);
        empty.set_visible(false);

        root.append(&head);
        root.append(&entry);
        root.append(&caption);
        root.append(&scroll);
        root.append(&empty);

        let pane = RecentPane {
            root,
            entry,
            list,
            selection,
            model,
            empty,
            caption,
            state: state.clone(),
            unread_btn,
            pin_btn,
            menu_btn,
            on_back: Rc::new(RefCell::new(None)),
        };
        // Model changes drive the empty label.
        pane.model.sorted.connect_items_changed({
            let empty = pane.empty.clone();
            move |m, _, _, _| {
                empty.set_visible(m.n_items() == 0);
            }
        });
        pane
    }

    fn wire(&self) {
        let model = Rc::clone(&self.model);
        let entry = self.entry.clone();
        let empty = self.empty.clone();
        let caption = self.caption.clone();
        self.entry.connect_search_changed(move |_| {
            let text = entry.text().to_string();
            model.set_query(&text);
            empty.set_visible(model.is_empty());
            caption.set_visible(text.trim().is_empty());
        });

        self.list.connect_activate({
            let state = self.state.clone();
            move |lv, pos| {
                if let Some(chat) = lv
                    .model()
                    .and_then(|m| m.item(pos))
                    .and_then(|o| o.downcast::<ChatSummary>().ok())
                {
                    state.open_chat(&chat);
                    if let Some(pane) = &*state.chat.borrow() {
                        pane.focus_composer();
                    }
                }
            }
        });

        let activate = {
            let model = Rc::clone(&self.model);
            let state = self.state.clone();
            let selection = self.selection.clone();
            move || {
                let n = model.sorted.n_items();
                if n == 0 {
                    return;
                }
                let pos = selection.selected().min(n - 1);
                if let Some(chat) = model
                    .sorted
                    .item(pos)
                    .and_then(|o| o.downcast::<ChatSummary>().ok())
                {
                    state.open_chat(&chat);
                    if let Some(pane) = &*state.chat.borrow() {
                        pane.focus_composer();
                    }
                }
            }
        };
        {
            let activate = activate.clone();
            self.entry.connect_activate(move |_| activate());
        }

        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let model = Rc::clone(&self.model);
        let state = self.state.clone();
        let selection = self.selection.clone();
        let list = self.list.clone();
        let on_back = Rc::clone(&self.on_back);
        key.connect_key_pressed(move |_, keyval, _, _| match keyval {
            gtk::gdk::Key::Escape => {
                // Back to the still-open chat, not "close the chat": the list
                // is a picker, and the chat underneath is remembered.
                if state.current_chat.borrow().is_some()
                    && let Some(f) = on_back.borrow().as_ref()
                {
                    f();
                }
                glib::Propagation::Stop
            }
            gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                let n = model.sorted.n_items();
                if n > 0 {
                    let pos = selection.selected().min(n - 1);
                    if let Some(chat) = model
                        .sorted
                        .item(pos)
                        .and_then(|o| o.downcast::<ChatSummary>().ok())
                    {
                        state.open_chat(&chat);
                        if let Some(pane) = &*state.chat.borrow() {
                            pane.focus_composer();
                        }
                    }
                }
                glib::Propagation::Stop
            }
            gtk::gdk::Key::Down | gtk::gdk::Key::Up => {
                let n = model.sorted.n_items() as i32;
                if n > 0 {
                    let delta = if keyval == gtk::gdk::Key::Down { 1 } else { -1 };
                    let start = if selection.selected() == gtk::INVALID_LIST_POSITION {
                        0
                    } else {
                        selection.selected() as i32
                    };
                    let next = (start + delta).rem_euclid(n) as u32;
                    selection.set_selected(next);
                    list.scroll_to(next, gtk::ListScrollFlags::NONE, None);
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        // One controller, attached once: the root must be in capture phase so
        // Return/arrows reach the sheet even while the entry has focus. Adding
        // the same controller to two widgets trips
        // `gtk_widget_add_controller: assertion ... == NULL`.
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        self.root.add_controller(key);
    }

    fn refresh(&self) {
        // The picker model is live; this only re-runs the filter so newly
        // arrived chats and unread counts are reflected the next time the
        // list is shown.
        self.model.set_query(&self.entry.text());
        self.empty.set_visible(self.model.is_empty());
        quick::rebind_list(&self.list);
    }

    /// The strip's actions are only in the header below 420 px; above that the
    /// strip itself carries them.
    fn set_actions(&self, narrow: bool) {
        self.menu_btn.set_visible(narrow);
        if !narrow {
            self.unread_btn.set_visible(false);
        }
    }

    fn focus_entry(&self) {
        self.entry.grab_focus();
    }
}

// ---------------------------------------------------------------------------
// Preview hooks for headless screenshots
// ---------------------------------------------------------------------------

/// `BEEPER_PREVIEW=compact*` hooks. Returns true when the key was handled.
pub fn preview(state: &Rc<AppState>, key: &str) -> bool {
    let Some(shell) = state.compact.borrow().clone() else {
        return false;
    };
    match key {
        "compact" => {
            shell.set_preview_override(Mode::Compact);
            true
        }
        "compact-empty" => {
            shell.set_preview_override(Mode::Compact);
            state.close_chat();
            true
        }
        "compact-switcher" => {
            shell.set_preview_override(Mode::Compact);
            shell.quick.show();
            true
        }
        "compact-media" => {
            shell.set_preview_override(Mode::Compact);
            if let Some(chat) = find_chat(state, |messages| {
                messages
                    .iter()
                    .filter(|m| m.data().gallery_item().is_some())
                    .count()
                    >= 1
            }) {
                state.open_chat(&chat);
            }
            true
        }
        "compact-long" => {
            shell.set_preview_override(Mode::Compact);
            if let Some(chat) = find_chat(state, |messages| {
                messages.iter().any(|m| m.data().body.chars().count() > 240)
            }) {
                state.open_chat(&chat);
            }
            true
        }
        // A chat that exercises both scaled media and long wrapped text.
        "compact-rich" => {
            shell.set_preview_override(Mode::Compact);
            let want = |messages: &[crate::model::MessageObject]| {
                messages.iter().any(|m| m.data().gallery_item().is_some())
                    && messages.iter().any(|m| m.data().body.chars().count() > 120)
                    && messages.iter().any(|m| m.data().link_preview.is_some())
            };
            // Skip the chat the plain `compact` preview opens so the rich
            // screenshot demonstrates a second conversation.
            let chat = find_chat_after(state, 1, want)
                .or_else(|| find_chat(state, want))
                .or_else(|| {
                    find_chat_after(state, 1, |messages| {
                        messages.iter().any(|m| m.data().gallery_item().is_some())
                    })
                })
                .or_else(|| {
                    find_chat(state, |messages| {
                        messages.iter().any(|m| m.data().gallery_item().is_some())
                    })
                });
            if let Some(chat) = chat {
                state.open_chat(&chat);
            }
            true
        }
        _ => false,
    }
}

fn find_chat(
    state: &Rc<AppState>,
    predicate: impl Fn(&[crate::model::MessageObject]) -> bool,
) -> Option<ChatSummary> {
    find_chat_after(state, 0, predicate)
}

fn find_chat_after(
    state: &Rc<AppState>,
    skip: u32,
    predicate: impl Fn(&[crate::model::MessageObject]) -> bool,
) -> Option<ChatSummary> {
    for i in skip..state.store.n_items().min(120) {
        let Some(chat) = state
            .store
            .item(i)
            .and_then(|o| o.downcast::<ChatSummary>().ok())
        else {
            continue;
        };
        if chat.data().hidden {
            continue;
        }
        let messages = state.backend.messages(&chat.data().id);
        if predicate(&messages) {
            return Some(chat);
        }
    }
    None
}

#[allow(dead_code)]
fn _keep(_: Glyph) {}

// ---------------------------------------------------------------------------
// Layout state machine tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_strings_round_trip() {
        for mode in [Mode::Auto, Mode::Compact, Mode::Wide] {
            assert_eq!(Mode::parse(mode.as_str()), mode);
        }
        // Unknown / missing values are automatic, never a pin.
        assert_eq!(Mode::parse(""), Mode::Auto);
        assert_eq!(Mode::parse("nonsense"), Mode::Auto);
        // v1 wrote an empty mode when the file did not exist.
        assert_eq!(Mode::parse("auto"), Mode::Auto);
    }

    #[test]
    fn breakpoints_are_re_evaluated_not_latched() {
        // 1920 -> 420 -> 1920 without any user action.
        assert!(!resolve_compact(Mode::Auto, false));
        assert!(resolve_compact(Mode::Auto, true));
        assert!(!resolve_compact(Mode::Auto, false));
    }

    #[test]
    fn pins_beat_the_breakpoint_in_both_directions() {
        assert!(resolve_compact(Mode::Compact, false));
        assert!(!resolve_compact(Mode::Wide, true));
    }

    #[test]
    fn v1_pin_is_dropped_on_load() {
        // v1 files were written by BEEPER_PREVIEW=compact runs as well as by
        // the user, and the pin was honoured at any width: reset it once.
        assert_eq!(migrate(0, Mode::Compact), Mode::Auto);
        assert_eq!(migrate(1, Mode::Compact), Mode::Auto);
        assert_eq!(migrate(0, Mode::Wide), Mode::Auto);
        // A pin written by the current schema is a real choice and survives.
        assert_eq!(migrate(STATE_VERSION, Mode::Compact), Mode::Compact);
        assert_eq!(migrate(STATE_VERSION, Mode::Wide), Mode::Wide);
        assert_eq!(migrate(STATE_VERSION, Mode::Auto), Mode::Auto);
    }

    #[test]
    fn a_pin_made_while_narrow_expires_when_the_window_grows() {
        // Ctrl+Shift+M at 420 px changed nothing; a later tile to 1920 px must
        // return to the desktop layout instead of keeping compact mode.
        assert!(pin_expires(true, false));
        // Still narrow: keep the pin (it is the way back to wide, too).
        assert!(!pin_expires(true, true));
        // A pin made on a wide window is deliberate and stays.
        assert!(!pin_expires(false, false));
        assert!(!pin_expires(false, true));
    }
}
