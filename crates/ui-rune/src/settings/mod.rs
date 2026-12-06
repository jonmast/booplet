//! Settings: what the surface shows, and the versioned store that remembers it.
//!
//! Two rules shape this file:
//!
//! * **No layout is persisted.** No sidebar width, no "compact" pin, no layout
//!   mode: layout is derived from the current width on every frame (the GTK
//!   8fcbd17 bug was a stale compact pin that outlived its breakpoint). The one
//!   window fact the store keeps is the frame it was last shown at — content
//!   size, maximized, and position where the platform reports one (booplet-4da)
//!   — so the app reopens where the user left it without remembering a mode.
//!   `tests/settings.rs` asserts the written JSON's key set exactly.
//! * **The store is versioned and never trusts its input.** A corrupt file
//!   loads the defaults, is moved aside as `ui-settings.json.corrupt`, and the
//!   surface says so; a v1 file is migrated field by field; a file from a newer
//!   build is left untouched and never overwritten.
//!
//! Preferences only: appearance (theme, accent, density), notification
//! defaults, per-account notification overrides, privacy switches, the
//! switcher's MRU list and the global search chips. The *section* the surface
//! is on is session state, not a preference — persisting it would be one more
//! "the app remembered a mode" trap for no gain.
//!
//! The pieces live beside this file (booplet-8zm): `types.rs` (the preference
//! enums and structs and their id/label mappings), `store.rs` (the versioned
//! load/save/migrate path and its wire shapes) and `tests.rs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use booplet_core::config::Config;
use booplet_ui_model::model::Network;

use crate::search_state::{ChatKind, TimeRange};
use crate::shortcuts::{self, Keymap, ShortcutId};

/// The schema written by this build. Bump it with a migration arm in [`Settings::adopt`].
pub const STORE_VERSION: u32 = 4;
/// The file's name inside the core data dir (`~/.local/share/booplet` on Linux).
pub const STORE_FILE: &str = "ui-settings.json";
/// How a theme or accent change crossfades: `tok::motion::CALM` (a 0.4 s reflow)
/// applied through `Tx::color_motion`, which is the runtime's documented "a theme
/// change uses CALM" path. It is slower than the click spring on purpose: a
/// palette swap should read as a dissolve, not as a pressed button.
pub const THEME_SPRING: rune::Spring = rune::tok::motion::CALM;
/// The accent slots the palette offers ([`rune::tok::ACCENT_NAMES`]).
pub const ACCENTS: usize = 6;
/// How many MRU chat ids the store keeps (P7). The walk itself is capped in
/// `app::RECENT_MAX`; this is a second, independent bound so a hand-edited file
/// cannot grow the store without limit.
pub const RECENT_STORED: usize = 24;

/// The smallest window the app allows (the binary's `AppSpec::min_size`), in
/// points. A restored frame never goes below it.
pub const MIN_WINDOW: (f32, f32) = (360.0, 480.0);
/// The largest frame the store will believe, in points. A corrupt or
/// hand-edited file cannot ask for a window no display has.
pub const MAX_WINDOW: f32 = 16_384.0;
/// Desktop positions are physical pixels and can legitimately be negative (a
/// display left of the primary); this bounds a corrupt file without ruling
/// out a large multi-monitor layout.
pub const MAX_POSITION: i32 = 1_000_000;

/// The window frame remembered between launches (booplet-4da).
///
/// A frame is not a layout mode: the app still derives wide/compact from the
/// current width on every frame (8fcbd17). `width`/`height` are content sizes in
mod store;
mod types;

pub use types::*;

use self::store::StoredWindow;

pub struct Settings {
    pub open: bool,
    pub section: Section,
    pub appearance: Appearance,
    pub accent: usize,
    pub density: Density,
    pub notifications: Notifications,
    pub privacy: Privacy,
    /// The self-updater's switch (docs/research/auto-update.md).
    pub updates: UpdatePrefs,
    /// Per-account overrides, keyed by the account row's stable id
    /// (`view::accounts::row_id`: bridge/login id, else the network).
    pub accounts: BTreeMap<String, AccountNotify>,
    /// The quick switcher's most-recently-used chat ids, newest first (P7).
    /// Persisted here rather than in the legacy `ui-state.json`: this file is the
    /// port's own versioned store, and a stale list is filtered against the
    /// inbox at launch, so a chat that left the account can never reopen.
    pub recent: Vec<String>,
    /// The global search layer's chips (booplet-qql). Chip choices, not the
    /// layer's open state or query.
    pub search: SearchFilters,
    /// The user's key remaps over [`crate::shortcuts::ROWS`] (booplet-x0u.6).
    /// Session readers (dispatch, the sheet, the search row) go through it.
    pub shortcuts: Keymap,
    /// The row the Shortcuts page is capturing a chord for, if any.
    pub capture: Option<ShortcutId>,
    /// Why the last captured chord was refused, shown under the row.
    pub capture_error: Option<String>,
    /// The frame the window was last shown at (booplet-4da). Read before Rune
    /// builds the window, saved on close and quit.
    pub window: WindowFrame,
    /// The id whose remove button is armed, if any. One at a time.
    pub confirm_delete: Option<String>,
    /// A recovered/migrated/newer store, shown as a banner until dismissed.
    pub notice: Option<Notice>,
    /// The pane's slide direction on the last section change.
    pub forward: bool,
    /// Where the store lives. `None` is the fixture/test state: memory only, so
    /// no test or snapshot can touch the user's real settings.
    store: Option<PathBuf>,
    /// Set for a store from a newer build: never overwrite it from this session.
    store_locked: bool,
}

impl Settings {
    /// Defaults with no store behind them (fixtures, tests, snapshots).
    pub fn memory() -> Settings {
        Settings {
            open: false,
            section: Section::Appearance,
            appearance: Appearance::System,
            accent: 0,
            density: Density::Comfortable,
            notifications: Notifications::default(),
            privacy: Privacy::default(),
            updates: UpdatePrefs::default(),
            accounts: BTreeMap::new(),
            recent: Vec::new(),
            search: SearchFilters::default(),
            shortcuts: Keymap::default(),
            capture: None,
            capture_error: None,
            window: WindowFrame::DEFAULT,
            confirm_delete: None,
            notice: None,
            forward: true,
            store: None,
            store_locked: false,
        }
    }

    /// The store's path for a core `Config`, and the only place it is computed.
    pub fn path(config: &Config) -> PathBuf {
        config.data_dir.join(STORE_FILE)
    }

    /// The window frame this launch should open at, read before Rune builds the
    /// window (`AppSpec::size` is fixed at construction, booplet-4da).
    ///
    /// Side-effect free on purpose: the [`Settings::load`] in `AppState::app`
    /// owns migrations, notices and rewrites, and this read cannot race a
    /// migration's banner. A file this build cannot read, or one from a newer
    /// build, opens at the default frame.
    pub fn launch_frame(config: &Config) -> WindowFrame {
        let Ok(text) = std::fs::read_to_string(Self::path(config)) else {
            return WindowFrame::DEFAULT;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return WindowFrame::DEFAULT;
        };
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        if version > STORE_VERSION {
            return WindowFrame::DEFAULT;
        }
        value
            .get("window")
            .cloned()
            .and_then(|window| serde_json::from_value::<StoredWindow>(window).ok())
            .map(|window| {
                WindowFrame {
                    width: window.width,
                    height: window.height,
                    position: window.position(),
                    maximized: window.maximized,
                }
                .sanitized()
            })
            .unwrap_or(WindowFrame::DEFAULT)
    }

    /// Load the store behind `config`; defaults when it does not exist yet.
    pub fn load(config: &Config) -> Settings {
        Settings::load_from(&Settings::path(config))
    }

    /// Load from an explicit path. Never panics: every failure is a notice and
    /// the in-memory defaults.
    pub fn load_from(path: &Path) -> Settings {
        let mut settings = Settings::memory();
        settings.store = Some(path.to_path_buf());
        match std::fs::read_to_string(path) {
            Ok(text) => settings.adopt(&text, path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                settings.notice = Some(Notice::Reset);
                settings.store_locked = true;
            }
        }
        settings
    }

    /// Point a memory-only `Settings` at a real file (tests restart the app by
    /// loading a second `AppState` from the same directory instead).
    pub fn attach_store(&mut self, path: impl Into<PathBuf>) {
        self.store = Some(path.into());
        self.store_locked = false;
    }

    pub fn store_path(&self) -> Option<&Path> {
        self.store.as_deref()
    }

    /// The palette to draw with, given what the window's system theme reports.
    pub fn dark(&self, system_dark: bool) -> bool {
        self.appearance.dark(system_dark)
    }

    pub fn accent_name(&self) -> &'static str {
        accent_name(self.accent)
    }

    /// This account's overrides (defaults when it has none).
    pub fn account(&self, id: &str) -> AccountNotify {
        self.accounts.get(id).copied().unwrap_or_default()
    }

    /// Remember the switcher's MRU order (P7). The caller owns the list's cap;
    /// this keeps the stored copy bounded and writes it through the same atomic
    /// path as every other preference. A memory-only store (fixtures, tests,
    /// snapshots) records it in memory and writes nothing.
    pub fn remember_recent(&mut self, ids: &[String]) {
        let mut recent: Vec<String> = Vec::with_capacity(ids.len().min(RECENT_STORED));
        for id in ids {
            if id.is_empty() || recent.iter().any(|seen| seen == id) {
                continue;
            }
            recent.push(id.clone());
            if recent.len() == RECENT_STORED {
                break;
            }
        }
        if self.recent == recent {
            return;
        }
        self.recent = recent;
        self.save();
    }

    /// Remember the global search layer's chips (booplet-qql). A no-op when they
    /// did not change, so opening a chip and pressing it twice writes once.
    pub fn set_search_filters(&mut self, filters: SearchFilters) {
        if self.search == filters {
            return;
        }
        self.search = filters;
        self.save();
    }

    pub fn pref(&self, pref: Pref) -> bool {
        match pref {
            Pref::Notify => self.notifications.enabled,
            Pref::Preview => self.notifications.preview,
            Pref::Sound => self.notifications.sound,
            Pref::MentionsOnly => self.notifications.mentions_only,
            Pref::CloseToTray => self.notifications.close_to_tray,
            Pref::StartOnLogin => self.notifications.start_on_login,
            Pref::ReadOnlyBadge => self.privacy.read_only_badge,
            Pref::LinkPreviews => self.privacy.link_previews,
            Pref::Typing => self.privacy.typing,
            Pref::ReadReceipts => self.privacy.read_receipts,
            Pref::AutoUpdate => self.updates.auto_check,
        }
    }

    fn set_pref(&mut self, pref: Pref, on: bool) {
        match pref {
            Pref::Notify => self.notifications.enabled = on,
            Pref::Preview => self.notifications.preview = on,
            Pref::Sound => self.notifications.sound = on,
            Pref::MentionsOnly => self.notifications.mentions_only = on,
            Pref::CloseToTray => self.notifications.close_to_tray = on,
            Pref::StartOnLogin => self.notifications.start_on_login = on,
            Pref::ReadOnlyBadge => self.privacy.read_only_badge = on,
            Pref::LinkPreviews => self.privacy.link_previews = on,
            Pref::Typing => self.privacy.typing = on,
            Pref::ReadReceipts => self.privacy.read_receipts = on,
            Pref::AutoUpdate => self.updates.auto_check = on,
        }
    }

    // -- update -------------------------------------------------------------

    pub fn apply(&mut self, msg: SettingsMsg) -> Effect {
        match msg {
            SettingsMsg::Open => {
                self.open = true;
                self.confirm_delete = None;
                self.capture = None;
                self.capture_error = None;
                Effect::None
            }
            SettingsMsg::Close => {
                self.open = false;
                self.confirm_delete = None;
                self.capture = None;
                self.capture_error = None;
                Effect::None
            }
            SettingsMsg::Section(section) => {
                // The pane slides the way the nav moved, so a jump from About to
                // Appearance is not a second "next". Leaving the Shortcuts pane
                // abandons a capture: the box the chord was for is gone.
                if section != self.section {
                    self.forward = section.index() > self.section.index();
                    self.section = section;
                    self.confirm_delete = None;
                    self.capture = None;
                    self.capture_error = None;
                }
                Effect::None
            }
            SettingsMsg::Appearance(appearance) => {
                if self.appearance == appearance {
                    return Effect::None;
                }
                self.appearance = appearance;
                self.save();
                Effect::Theme
            }
            SettingsMsg::Accent(index) => {
                let index = index % ACCENTS;
                if self.accent == index {
                    return Effect::None;
                }
                self.accent = index;
                self.save();
                Effect::Theme
            }
            SettingsMsg::Density(density) => {
                if self.density == density {
                    return Effect::None;
                }
                self.density = density;
                self.save();
                Effect::Repaint
            }
            SettingsMsg::Pref(pref) => {
                let on = !self.pref(pref);
                self.set_pref(pref, on);
                self.save();
                if pref == Pref::StartOnLogin {
                    // The preference is the surface's; the desktop entry is the
                    // app's to write or remove (booplet-dj1).
                    Effect::Autostart(on)
                } else {
                    Effect::None
                }
            }
            SettingsMsg::AccountSwitch { id, which, on } => {
                let mut prefs = self.account(&id);
                match which {
                    AccountSwitch::Notify => prefs.notify = on,
                    AccountSwitch::Preview => prefs.preview = on,
                }
                // Keep the map honest: an account on the defaults takes no space.
                if prefs == AccountNotify::default() {
                    self.accounts.remove(&id);
                } else {
                    self.accounts.insert(id, prefs);
                }
                self.save();
                Effect::None
            }
            SettingsMsg::AskDelete(id) => {
                self.confirm_delete = Some(id);
                Effect::None
            }
            SettingsMsg::CancelDelete => {
                self.confirm_delete = None;
                Effect::None
            }
            SettingsMsg::Delete(id) => {
                self.confirm_delete = None;
                self.accounts.remove(&id);
                self.save();
                Effect::RemoveAccount(id)
            }
            SettingsMsg::ManageAccounts => Effect::ManageAccounts,
            SettingsMsg::Reset => {
                let store = self.store.clone();
                let open = self.open;
                let section = self.section;
                let clear_autostart = self.notifications.start_on_login;
                *self = Settings::memory();
                self.store = store;
                self.open = open;
                self.section = section;
                self.save();
                Effect::Reset { clear_autostart }
            }
            SettingsMsg::DismissNotice => {
                self.notice = None;
                Effect::None
            }
            SettingsMsg::Capture(id) => {
                self.capture = id;
                self.capture_error = None;
                Effect::None
            }
            SettingsMsg::CaptureError(why) => {
                self.capture_error = Some(why);
                Effect::None
            }
            SettingsMsg::Remap { id, keys } => {
                let Some(candidate) = shortcuts::bindable(&keys) else {
                    self.capture_error = Some(shortcuts::RemapError::Invalid.to_string());
                    return Effect::None;
                };
                let Ok(parsed) = candidate.parse::<rune::Keybind>() else {
                    self.capture_error = Some(shortcuts::RemapError::Invalid.to_string());
                    return Effect::None;
                };
                if let Some(taken) = shortcuts::conflict(&self.shortcuts, id, &parsed) {
                    self.capture_error =
                        Some(shortcuts::RemapError::Conflict(taken.title).to_string());
                    return Effect::None;
                }
                if !self.shortcuts.set(id, &candidate) {
                    self.capture_error = Some(shortcuts::RemapError::Invalid.to_string());
                    return Effect::None;
                }
                self.capture = None;
                self.capture_error = None;
                self.save();
                Effect::None
            }
            SettingsMsg::ResetShortcut(id) => {
                self.shortcuts.reset(id);
                if self.capture == Some(id) {
                    self.capture = None;
                    self.capture_error = None;
                }
                self.save();
                Effect::None
            }
            SettingsMsg::ResetShortcuts => {
                self.shortcuts.reset_all();
                self.capture = None;
                self.capture_error = None;
                self.save();
                Effect::None
            }
        }
    }

    // -- the store ----------------------------------------------------------

    /// Remember the frame the window closes at (booplet-4da) and write it. Kept
    /// apart from the layout: nothing here changes how the UI lays out.
    pub fn set_window_frame(&mut self, frame: WindowFrame) {
        let frame = frame.sanitized();
        if self.window == frame {
            return;
        }
        self.window = frame;
        self.save();
    }
}
impl Default for Settings {
    fn default() -> Self {
        Settings::memory()
    }
}

/// `blue`, `purple`, … — the name written to the store, so reordering the
/// palette cannot change what a saved file means.
pub fn accent_name(slot: usize) -> &'static str {
    rune::tok::ACCENT_NAMES
        .get(slot % ACCENTS)
        .copied()
        .unwrap_or("blue")
}

pub fn accent_slot(name: &str) -> Option<usize> {
    rune::tok::ACCENT_NAMES
        .iter()
        .position(|candidate| *candidate == name)
}

/// Whether this process is a headless tooling run (`--snap`, `--strip`,
/// `--trace`, `--script`, `--scene`, and every other offscreen Rune mode such
/// as `--video`, `--tree` or `--html`). Those must not read or write the
/// developer's real data dir, settings, chat history or secret service: a
/// golden that depends on someone's theme is not a golden. The binary uses
/// this in `AppState::app`; tests use the memory store.
///
/// `rune::is_headless()` is the authoritative list (it owns the flags), and
/// [`tooling_args`] covers the documented flags too so the answer does not
/// depend on a newer `rune` build's argument table.
pub fn tooling_run() -> bool {
    rune::is_headless() || tooling_args(std::env::args().skip(1))
}

pub fn tooling_args(args: impl IntoIterator<Item = String>) -> bool {
    // Every mode that renders offscreen or replays a script. `--native` with
    // `--trace`/`--script` opens a window, but it is still QA rather than a
    // person's session, so it stays in the tooling set on purpose.
    const FLAGS: [&str; 16] = [
        "--snap",
        "--strip",
        "--trace",
        "--script",
        "--scene",
        "--playground",
        "--tree",
        "--html",
        "--video",
        "--frames",
        "--out",
        "--desktop",
        "--list-scenes",
        "--list-windows",
        "--first-pixels",
        "--cpu-boot",
    ];
    args.into_iter().any(|arg| {
        FLAGS
            .iter()
            .any(|flag| arg == *flag || arg.starts_with(&format!("{flag}=")))
    })
}

#[cfg(test)]
mod tests;
