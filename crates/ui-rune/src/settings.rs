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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use booplet_core::config::Config;
use booplet_ui_model::model::Network;
use serde::{Deserialize, Serialize};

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
/// points; `position` is the outer top-left in physical desktop pixels and is
/// `None` where the platform does not report one (Wayland). `maximized` says
/// how the window was last shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowFrame {
    pub width: f32,
    pub height: f32,
    pub position: Option<(i32, i32)>,
    pub maximized: bool,
}

impl Default for WindowFrame {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl WindowFrame {
    /// The size the app opens at on a first launch.
    pub const DEFAULT: WindowFrame = WindowFrame {
        width: 1340.0,
        height: 900.0,
        position: None,
        maximized: false,
    };

    /// Bound every field so a corrupt or hand-edited store cannot make an
    /// unusable window. A non-finite size falls back to the default.
    pub fn sanitized(mut self) -> Self {
        self.width = if self.width.is_finite() {
            self.width.clamp(MIN_WINDOW.0, MAX_WINDOW)
        } else {
            Self::DEFAULT.width
        };
        self.height = if self.height.is_finite() {
            self.height.clamp(MIN_WINDOW.1, MAX_WINDOW)
        } else {
            Self::DEFAULT.height
        };
        self.position = self.position.map(|(x, y)| {
            (
                x.clamp(-MAX_POSITION, MAX_POSITION),
                y.clamp(-MAX_POSITION, MAX_POSITION),
            )
        });
        self
    }
}

/// The theme preference. `System` follows the window (Rune's `Cx::system_dark`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn id(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    pub fn parse(text: &str) -> Option<Appearance> {
        Appearance::ALL.into_iter().find(|a| a.id() == text)
    }

    /// The palette this preference asks for, given what the window reports.
    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// How tight the settings rows are. The inbox and timeline adopt this when their
/// owners read it (P1/P2); the settings surface is the first consumer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    pub const ALL: [Density; 2] = [Density::Comfortable, Density::Compact];

    pub fn id(self) -> &'static str {
        match self {
            Density::Comfortable => "comfortable",
            Density::Compact => "compact",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Density::Comfortable => "Comfortable",
            Density::Compact => "Compact",
        }
    }

    pub fn parse(text: &str) -> Option<Density> {
        Density::ALL.into_iter().find(|d| d.id() == text)
    }

    /// One settings row's height.
    pub fn row_h(self) -> f32 {
        match self {
            Density::Comfortable => 46.0,
            Density::Compact => 36.0,
        }
    }

    /// The gap between settings rows.
    pub fn gap(self) -> f32 {
        match self {
            Density::Comfortable => 6.0,
            Density::Compact => 2.0,
        }
    }

    /// Padding around a pane.
    pub fn pad(self) -> f32 {
        match self {
            Density::Comfortable => 18.0,
            Density::Compact => 12.0,
        }
    }
}

/// The surface's sections. Session state; never written to the store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    /// User-remappable chords (booplet-x0u.6): the same table the help sheet
    /// renders, with one Change/Reset box per row.
    Shortcuts,
    Notifications,
    Accounts,
    Privacy,
    About,
}

impl Section {
    pub const ALL: [Section; 6] = [
        Section::Appearance,
        Section::Shortcuts,
        Section::Notifications,
        Section::Accounts,
        Section::Privacy,
        Section::About,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::Shortcuts => "shortcuts",
            Section::Notifications => "notifications",
            Section::Accounts => "accounts",
            Section::Privacy => "privacy",
            Section::About => "about",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Section::Appearance => "Appearance",
            Section::Shortcuts => "Shortcuts",
            Section::Notifications => "Notifications",
            Section::Accounts => "Accounts",
            Section::Privacy => "Privacy",
            Section::About => "About",
        }
    }

    pub fn index(self) -> usize {
        Section::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// The notification policy and the window's background lifetime. The
/// preferences are persisted state and feed [`crate::notify::policy_from`] and
/// the close policy in [`crate::tray`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notifications {
    pub enabled: bool,
    pub preview: bool,
    pub sound: bool,
    pub mentions_only: bool,
    /// Closing the window hides it and keeps the app running (booplet-e16).
    /// Off by default: a build without a tray host must keep quitting, so the
    /// app is never invisible with no way back.
    pub close_to_tray: bool,
    /// Write an XDG autostart entry that launches Booplet with `--hidden`
    /// (booplet-dj1). Off by default. The entry is written only by the real
    /// binary's settings surface; a hidden start still needs close-to-tray and a
    /// live tray host, so a login without one starts visible.
    pub start_on_login: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Notifications {
            enabled: true,
            preview: true,
            sound: false,
            mentions_only: false,
            close_to_tray: false,
            start_on_login: false,
        }
    }
}

/// Privacy switches. `read_only_badge` is presentation; the others are the
/// policy the read-only build can honour without writing (it never sends a
/// typing receipt today, so the switch is honest about being a preference).
/// `read_receipts` only has an effect in the write build: off means
/// `m.read.private`, which syncs to this account's own devices but tells nobody
/// else in the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Privacy {
    pub read_only_badge: bool,
    pub link_previews: bool,
    pub typing: bool,
    pub read_receipts: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Privacy {
            read_only_badge: true,
            link_previews: true,
            typing: true,
            // Beeper's default. Off is the "incognito" choice and is persisted,
            // so it cannot silently turn back on at the next launch.
            read_receipts: true,
        }
    }
}

/// The global search layer's remembered chips (booplet-qql). The time window
/// is stored as the relative chip, not the absolute `since` it produced, so a
/// re-anchored "past week" still means the week before the next open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchFilters {
    pub network: Option<Network>,
    pub kind: ChatKind,
    pub time: TimeRange,
}

impl Default for SearchFilters {
    fn default() -> Self {
        SearchFilters {
            network: None,
            kind: ChatKind::Any,
            time: TimeRange::Any,
        }
    }
}

/// One account's notification overrides. Absent from the map means the defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountNotify {
    pub notify: bool,
    pub preview: bool,
}

impl Default for AccountNotify {
    fn default() -> Self {
        AccountNotify {
            notify: true,
            preview: true,
        }
    }
}

/// A global switch inside the notifications or privacy pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pref {
    Notify,
    Preview,
    Sound,
    MentionsOnly,
    CloseToTray,
    StartOnLogin,
    ReadOnlyBadge,
    LinkPreviews,
    Typing,
    ReadReceipts,
}

impl Pref {
    pub fn id(self) -> &'static str {
        match self {
            Pref::Notify => "notifications-enabled",
            Pref::Preview => "notifications-preview",
            Pref::Sound => "notifications-sound",
            Pref::MentionsOnly => "notifications-mentions",
            Pref::CloseToTray => "notifications-close-to-tray",
            Pref::StartOnLogin => "notifications-start-on-login",
            Pref::ReadOnlyBadge => "privacy-badge",
            Pref::LinkPreviews => "privacy-previews",
            Pref::Typing => "privacy-typing",
            Pref::ReadReceipts => "privacy-read-receipts",
        }
    }
}

/// Which switch on an account row a message flipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSwitch {
    Notify,
    Preview,
}

impl AccountSwitch {
    pub fn id(self) -> &'static str {
        match self {
            AccountSwitch::Notify => "notify",
            AccountSwitch::Preview => "preview",
        }
    }
}

/// Why the surface has a banner: the saved file could not be used as-is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// An older store was read and rewritten at [`STORE_VERSION`].
    Migrated { from: u32 },
    /// The file was unreadable JSON (or not this app's), so defaults are in use.
    Reset,
    /// A store from a newer build: read-only for this session, never overwritten.
    Newer { version: u32 },
}

impl Notice {
    pub fn text(&self) -> String {
        match self {
            Notice::Migrated { from } => {
                format!("Settings were upgraded from an older version ({from} → {STORE_VERSION}).")
            }
            Notice::Reset => {
                "The saved settings file could not be read, so the defaults are in use. \
                 The old file was kept as ui-settings.json.corrupt."
                    .to_string()
            }
            Notice::Newer { version } => format!(
                "This settings file was written by a newer build (v{version}); \
                 changes here will not be saved."
            ),
        }
    }
}

/// What the app should do beyond the state change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    /// The palette changed: crossfade every colour with [`THEME_SPRING`].
    Theme,
    /// Rows or spacing changed: one animated commit, no colour work.
    Repaint,
    /// Defaults were restored: crossfade *and* say so. `clear_autostart` is
    /// true when the previous preferences had "Start on login" on, so the file
    /// the reset turned off is removed with the setting.
    Reset {
        clear_autostart: bool,
    },
    Toast(String),
    /// "Start on login" changed: write (`true`) or remove (`false`) the XDG
    /// autostart entry. The surface owns the preference; the app owns the file.
    Autostart(bool),
    /// Remove this account from the app's list (the store part is already done).
    RemoveAccount(String),
    /// The Accounts section's "Manage accounts": open P4's full surface.
    ManageAccounts,
}

/// Everything the settings surface can be told. Every arm is applied by
/// [`Settings::apply`], so a click, Escape and a test take the same path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsMsg {
    /// Ctrl+, (through `shortcuts::ROWS`) and the rail's gear land here.
    Open,
    /// The close button, Escape's modal dismissal, and a click outside.
    Close,
    Section(Section),
    Appearance(Appearance),
    /// An index into [`rune::tok::ACCENT_NAMES`].
    Accent(usize),
    Density(Density),
    Pref(Pref),
    AccountSwitch {
        id: String,
        which: AccountSwitch,
        on: bool,
    },
    /// Arm the inline "remove this account?" confirm.
    AskDelete(String),
    CancelDelete,
    /// The confirm's Remove: mock-only.
    Delete(String),
    /// Open the accounts surface above this one (P4's rows, wizard, sign-in).
    ManageAccounts,
    /// Back to the shipped defaults (and write them).
    Reset,
    DismissNotice,
    /// Start ("press a new chord") or stop (`None`) capturing a row's chord
    /// (booplet-x0u.6).
    Capture(Option<ShortcutId>),
    /// A captured chord could not be used; keep capturing and show why.
    CaptureError(String),
    /// Bind a row to a captured chord, refusing one another row uses.
    Remap {
        id: ShortcutId,
        keys: String,
    },
    /// Put one row back on its default.
    ResetShortcut(ShortcutId),
    /// Put every row back on its default.
    ResetShortcuts,
}

pub struct Settings {
    pub open: bool,
    pub section: Section,
    pub appearance: Appearance,
    pub accent: usize,
    pub density: Density,
    pub notifications: Notifications,
    pub privacy: Privacy,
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

    /// Write the current preferences. A memory-only settings has nothing to do;
    /// a store from a newer build is never overwritten. Errors are ignored on
    /// purpose: a read-only home directory must not take the UI down, and the
    /// next change retries.
    pub fn save(&self) {
        if self.store_locked {
            return;
        }
        let Some(path) = self.store.as_ref() else {
            return;
        };
        let Ok(body) = serde_json::to_string_pretty(&self.snapshot()) else {
            return;
        };
        let _ = write_atomic(path, &body);
    }

    fn snapshot(&self) -> Stored {
        Stored {
            version: STORE_VERSION,
            appearance: self.appearance.id().to_string(),
            accent: accent_name(self.accent).to_string(),
            density: self.density.id().to_string(),
            notifications: StoredNotifications {
                enabled: self.notifications.enabled,
                preview: self.notifications.preview,
                sound: self.notifications.sound,
                mentions_only: self.notifications.mentions_only,
                close_to_tray: self.notifications.close_to_tray,
                start_on_login: self.notifications.start_on_login,
            },
            privacy: StoredPrivacy {
                read_receipts: self.privacy.read_receipts,
            },
            accounts: self
                .accounts
                .iter()
                .map(|(id, prefs)| {
                    (
                        id.clone(),
                        StoredAccount {
                            notify: prefs.notify,
                            preview: prefs.preview,
                        },
                    )
                })
                .collect(),
            recent: self.recent.clone(),
            search: StoredSearch::from(self.search),
            shortcuts: self
                .shortcuts
                .stored()
                .into_iter()
                .map(|(id, keys)| StoredShortcut { id: id.id(), keys })
                .collect(),
            window: StoredWindow::from(self.window),
        }
    }

    /// Read a file's text into `self`. The version decides the path; anything
    /// that is not recognisably ours is moved aside and the defaults stand.
    fn adopt(&mut self, text: &str, path: &Path) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            self.reset_corrupt(path);
            return;
        };
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as u32;
        match version {
            1 => {
                self.from_v1(&value);
                self.notice = Some(Notice::Migrated { from: 1 });
                // Rewrite immediately: the next launch reads the current schema,
                // and the migration is exercised once rather than every start.
                self.save();
            }
            v if v == STORE_VERSION => match serde_json::from_value::<Stored>(value) {
                Ok(stored) => self.from_stored(stored),
                Err(_) => self.reset_corrupt(path),
            },
            2 => {
                // v3 added P7's persisted switcher history. Every v2 field is
                // read unchanged; `recent` defaults to empty, so the first launch
                // after the upgrade starts a fresh MRU walk.
                match serde_json::from_value::<Stored>(value) {
                    Ok(stored) => {
                        self.from_stored(stored);
                        self.notice = Some(Notice::Migrated { from: 2 });
                        self.save();
                    }
                    Err(_) => self.reset_corrupt(path),
                }
            }
            3 => {
                // v4 added booplet-4da's window frame. A v3 file has no
                // `window` object, so the defaults (1340×900, normal) stand
                // until the first close records one.
                match serde_json::from_value::<Stored>(value) {
                    Ok(stored) => {
                        self.from_stored(stored);
                        self.notice = Some(Notice::Migrated { from: 3 });
                        self.save();
                    }
                    Err(_) => self.reset_corrupt(path),
                }
            }
            0 => self.reset_corrupt(path),
            newer => {
                // A future build owns this file. Keep our defaults for the
                // session and refuse to write over a schema we cannot see all of.
                self.notice = Some(Notice::Newer { version: newer });
                self.store_locked = true;
            }
        }
    }

    fn from_stored(&mut self, stored: Stored) {
        self.appearance = Appearance::parse(&stored.appearance).unwrap_or_default();
        self.accent = accent_slot(&stored.accent).unwrap_or(0);
        self.density = Density::parse(&stored.density).unwrap_or_default();
        self.notifications = Notifications {
            enabled: stored.notifications.enabled,
            preview: stored.notifications.preview,
            sound: stored.notifications.sound,
            mentions_only: stored.notifications.mentions_only,
            close_to_tray: stored.notifications.close_to_tray,
            start_on_login: stored.notifications.start_on_login,
        };
        self.privacy.read_receipts = stored.privacy.read_receipts;
        self.accounts = stored
            .accounts
            .into_iter()
            .filter(|(_, prefs)| !(prefs.notify && prefs.preview))
            .map(|(id, prefs)| {
                (
                    id,
                    AccountNotify {
                        notify: prefs.notify,
                        preview: prefs.preview,
                    },
                )
            })
            .collect();
        // Dedupe and bound a file a person may have edited by hand.
        let mut recent: Vec<String> = Vec::new();
        for id in stored.recent {
            if id.is_empty() || recent.iter().any(|seen| *seen == id) {
                continue;
            }
            recent.push(id);
            if recent.len() == RECENT_STORED {
                break;
            }
        }
        self.recent = recent;
        self.search = stored.search.filters();
        self.shortcuts = Keymap::from_stored(
            stored
                .shortcuts
                .into_iter()
                .map(|entry| (entry.id, entry.keys)),
        );
        // The frame is data, not a mode: it only says where the window was.
        self.window = WindowFrame {
            width: stored.window.width,
            height: stored.window.height,
            position: stored.window.position(),
            maximized: stored.window.maximized,
        }
        .sanitized();
    }

    /// v1 was the GTK store's shape: a `theme` name, a numeric accent, and the
    /// window geometry that caused 8fcbd17. The geometry is dropped here, and
    /// the schema below cannot express it again.
    fn from_v1(&mut self, value: &serde_json::Value) {
        let theme = value
            .get("theme")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("system");
        self.appearance = Appearance::parse(theme).unwrap_or_default();
        if let Some(accent) = value.get("accent") {
            self.accent = match accent.as_u64() {
                Some(index) => (index as usize) % ACCENTS,
                None => accent.as_str().and_then(accent_slot).unwrap_or(0),
            };
        }
        let density = value
            .get("density")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("comfortable");
        // v1's third value ("cozy", the GTK middle size) has no v2 equivalent:
        // density is a two-state preference now, so an unknown value is the default.
        self.density = Density::parse(density).unwrap_or_default();
        if let Some(notify) = value
            .get("notifications")
            .and_then(serde_json::Value::as_bool)
        {
            self.notifications.enabled = notify;
        }
        // `width`, `height`, `sidebar_width` and `compact` in a v1 file are
        // deliberately not read: layout comes from the frame's width.
    }

    fn reset_corrupt(&mut self, path: &Path) {
        self.notice = Some(Notice::Reset);
        let aside = path.with_extension("json.corrupt");
        // Keep the evidence when we can; a failure to rename must not stop the
        // defaults from being used or saved.
        let _ = std::fs::rename(path, &aside);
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

/// Write via a sibling temp file and a rename, so a crash mid-write cannot
/// leave a half-JSON store behind.
fn write_atomic(path: &Path, body: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

// ---------------------------------------------------------------------------
// The wire shape
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct Stored {
    version: u32,
    appearance: String,
    accent: String,
    density: String,
    #[serde(default)]
    notifications: StoredNotifications,
    /// Added after v3; a file written before it has no object and keeps the
    /// defaults (read receipts on). `read_receipts` itself defaults to `true`,
    /// so a hand-written file that omits it cannot silently turn receipts off.
    /// No `STORE_VERSION` bump is needed for either direction.
    #[serde(default)]
    privacy: StoredPrivacy,
    #[serde(default)]
    accounts: BTreeMap<String, StoredAccount>,
    /// P7's switcher history. `default` reads a v2 file made before it existed.
    #[serde(default)]
    recent: Vec<String>,
    /// booplet-qql's global search chips. `default` reads a v4 file made before
    /// they were persisted; no `STORE_VERSION` bump is needed in either
    /// direction.
    #[serde(default)]
    search: StoredSearch,
    /// booplet-x0u.6's key remaps. `default` reads a file written before the
    /// Shortcuts page existed; no `STORE_VERSION` bump is needed, and an unknown
    /// id (a row a newer build added) is dropped rather than resetting the file.
    #[serde(default)]
    shortcuts: Vec<StoredShortcut>,
    /// booplet-4da's frame. `default` reads a v3 file made before it existed
    /// (the defaults stand until the first close records one).
    #[serde(default)]
    window: StoredWindow,
}

/// One remap as written: the row's stable id and its canonical chord literal.
/// Both are strings on the wire so one unknown id cannot fail the whole file;
/// [`crate::shortcuts::Keymap::from_stored`] is the checked reader.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct StoredShortcut {
    id: String,
    keys: String,
}

/// booplet-qql's search chips, as stable ids (not Rust variant names), so a
/// renamed enum cannot change what a saved file means. Unknown ids read as the
/// widest choice.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
struct StoredSearch {
    #[serde(default)]
    network: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    time: String,
}

impl From<SearchFilters> for StoredSearch {
    fn from(filters: SearchFilters) -> Self {
        StoredSearch {
            network: filters.network.map(|network| network.id().to_string()),
            kind: filters.kind.id().to_string(),
            time: filters.time.id().to_string(),
        }
    }
}

impl StoredSearch {
    fn filters(&self) -> SearchFilters {
        SearchFilters {
            network: self.network.as_deref().and_then(Network::from_id),
            kind: ChatKind::from_id(&self.kind),
            time: TimeRange::from_id(&self.time),
        }
    }
}

/// The window frame as written to the store. Sizes are points; the position is
/// physical desktop pixels, written as two optional integers so a Wayland save
/// (which has no position) is explicit.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct StoredWindow {
    width: f32,
    height: f32,
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    #[serde(default)]
    maximized: bool,
}

impl StoredWindow {
    fn position(&self) -> Option<(i32, i32)> {
        Some((self.x?, self.y?))
    }
}

impl Default for StoredWindow {
    fn default() -> Self {
        StoredWindow::from(WindowFrame::DEFAULT)
    }
}

impl From<WindowFrame> for StoredWindow {
    fn from(frame: WindowFrame) -> Self {
        StoredWindow {
            width: frame.width,
            height: frame.height,
            x: frame.position.map(|(x, _)| x),
            y: frame.position.map(|(_, y)| y),
            maximized: frame.maximized,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct StoredNotifications {
    enabled: bool,
    preview: bool,
    sound: bool,
    mentions_only: bool,
    /// Added after v3; a previous v3 file has no field and keeps the default
    /// (off), so no `STORE_VERSION` bump is needed.
    #[serde(default)]
    close_to_tray: bool,
    /// Added after v4 (booplet-dj1); a previous file keeps the default (off),
    /// so no `STORE_VERSION` bump is needed.
    #[serde(default)]
    start_on_login: bool,
}

impl Default for StoredNotifications {
    fn default() -> Self {
        let defaults = Notifications::default();
        StoredNotifications {
            enabled: defaults.enabled,
            preview: defaults.preview,
            sound: defaults.sound,
            mentions_only: defaults.mentions_only,
            close_to_tray: defaults.close_to_tray,
            start_on_login: defaults.start_on_login,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct StoredAccount {
    notify: bool,
    preview: bool,
}

/// The persisted privacy switches. Only the ones the write build acts on are
/// stored; the presentation switches stay session state.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct StoredPrivacy {
    #[serde(default = "yes")]
    read_receipts: bool,
}

impl Default for StoredPrivacy {
    fn default() -> Self {
        StoredPrivacy {
            read_receipts: Privacy::default().read_receipts,
        }
    }
}

/// serde's default for a missing bool must be Beeper's "on", not `false`.
fn yes() -> bool {
    true
}
#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "booplet-settings-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn read_receipts_default_on_and_only_off_when_written_off() {
        // A store from before the field existed means "receipts on": the default
        // must never silently turn a privacy preference on or off.
        let dir = temp_dir("receipts");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":3,"appearance":"system","accent":"blue",
                "density":"comfortable",
                "notifications":{"enabled":true,"preview":true,"sound":true,
                    "mentions_only":false,"close_to_tray":false},
                "accounts":{},"recent":[]}"#,
        )
        .unwrap();
        let settings = Settings::load_from(&path);
        assert!(
            settings.privacy.read_receipts,
            "an older file keeps receipts on"
        );

        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.privacy.read_receipts = false;
        settings.save();
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(value["privacy"]["read_receipts"], serde_json::json!(false));
        let reloaded = Settings::load_from(&path);
        assert!(
            !reloaded.privacy.read_receipts,
            "off survives a restart: a privacy choice cannot turn itself back on"
        );
        // A file whose privacy object exists but omits the key is still on.
        std::fs::write(
            &path,
            r#"{"version":3,"appearance":"system","accent":"blue",
                "density":"comfortable","notifications":{},"privacy":{},
                "accounts":{},"recent":[]}"#,
        )
        .unwrap();
        assert!(Settings::load_from(&path).privacy.read_receipts);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appearance_round_trips_through_its_id() {
        for appearance in Appearance::ALL {
            assert_eq!(Appearance::parse(appearance.id()), Some(appearance));
        }
        assert_eq!(Appearance::parse("sepia"), None);
        assert!(Appearance::Dark.dark(false));
        assert!(!Appearance::Light.dark(true));
        assert!(Appearance::System.dark(true));
    }

    #[test]
    fn accents_are_named_not_numbered() {
        for slot in 0..ACCENTS {
            assert_eq!(accent_slot(accent_name(slot)), Some(slot));
        }
        assert_eq!(accent_slot("chartreuse"), None);
        assert_eq!(accent_name(ACCENTS + 1), "purple");
    }

    #[test]
    fn a_saved_file_keeps_only_a_window_frame() {
        let dir = temp_dir("keys");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.appearance = Appearance::Dark;
        settings.accent = 3;
        settings.save();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let mut keys: Vec<&str> = value
            .as_object()
            .map(|object| object.keys().map(String::as_str).collect())
            .unwrap_or_default();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "accent",
                "accounts",
                "appearance",
                "density",
                "notifications",
                "privacy",
                "recent",
                "search",
                "shortcuts",
                "version",
                "window"
            ],
            "the schema keeps a window frame and no layout/mode field"
        );
        assert_eq!(value["window"]["width"], serde_json::json!(1340.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_switcher_history_round_trips_and_is_versioned() {
        let dir = temp_dir("recent");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.remember_recent(&["a".into(), "b".into(), "a".into(), String::new()]);
        assert_eq!(settings.recent, ["a", "b"], "deduped, order kept");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        assert_eq!(value["version"], STORE_VERSION);
        assert_eq!(value["recent"][0], "a");
        assert_eq!(value["recent"][1], "b");

        let restarted = Settings::load_from(&path);
        assert_eq!(restarted.recent, ["a", "b"], "survives a restart");
        assert_eq!(restarted.notice, None, "a current file is not a migration");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_migrates_to_v3_and_keeps_its_preferences() {
        let dir = temp_dir("v2");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":2,"appearance":"dark","accent":"purple","density":"compact",
                "notifications":{"enabled":false,"preview":false,"sound":true,"mentions_only":true},
                "accounts":{}}"#,
        )
        .unwrap();

        let settings = Settings::load_from(&path);
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.accent_name(), "purple");
        assert_eq!(settings.density, Density::Compact);
        assert!(!settings.notifications.enabled);
        assert!(settings.notifications.sound);
        assert!(settings.recent.is_empty(), "a v2 file had no history");
        assert_eq!(settings.notice, Some(Notice::Migrated { from: 2 }));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(
            value["version"], STORE_VERSION,
            "rewritten at the new schema"
        );
        assert_eq!(value["recent"], serde_json::json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_v1_file_still_migrates_straight_to_the_current_schema() {
        let dir = temp_dir("migrate");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"theme":"dark","accent":2,"density":"cozy",
                "width":1180,"height":760,"sidebar_width":340,"compact":true,
                "notifications":false}"#,
        )
        .unwrap();

        let settings = Settings::load_from(&path);
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.accent, 2);
        assert_eq!(settings.density, Density::Comfortable);
        assert!(!settings.notifications.enabled);
        assert_eq!(settings.notice, Some(Notice::Migrated { from: 1 }));

        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        assert_eq!(value["version"], STORE_VERSION);
        for dropped in ["width", "height", "sidebar_width", "compact"] {
            assert!(
                value.get(dropped).is_none(),
                "{dropped} must not survive the migration"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_falls_back_to_defaults_and_is_kept() {
        let dir = temp_dir("corrupt");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{not json at all").unwrap();

        let settings = Settings::load_from(&path);
        assert_eq!(settings.notice, Some(Notice::Reset));
        assert_eq!(settings.appearance, Appearance::System);
        assert!(path.with_extension("json.corrupt").exists());
        // The next mutation writes a valid file over the (moved) original.
        let reparsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(reparsed["version"], STORE_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_store_is_never_overwritten() {
        let dir = temp_dir("newer");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        let original = r#"{"version":9,"appearance":"dark"}"#;
        std::fs::write(&path, original).unwrap();

        let mut settings = Settings::load_from(&path);
        assert_eq!(settings.notice, Some(Notice::Newer { version: 9 }));
        settings.appearance = Appearance::Light;
        settings.save();
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tooling_runs_are_recognised() {
        assert!(tooling_args(["--snap".to_string(), "out.png".to_string()]));
        assert!(tooling_args(["--scene=settings".to_string()]));
        assert!(!tooling_args(["--verbose".to_string()]));
        assert!(!tooling_args(Vec::new()));
    }

    #[test]
    fn the_window_frame_round_trips_through_a_restart() {
        let dir = temp_dir("frame");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        let frame = WindowFrame {
            width: 1500.0,
            height: 1000.0,
            position: Some((120, 60)),
            maximized: true,
        };
        settings.set_window_frame(frame);
        assert_eq!(Settings::load_from(&path).window, frame);
        // The launch read (before Rune builds the window) agrees.
        let config = Config {
            data_dir: dir.clone(),
            domain: booplet_core::config::DEFAULT_DOMAIN.to_owned(),
        };
        assert_eq!(Settings::launch_frame(&config), frame);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hand_edited_frame_is_bounded_and_a_missing_one_is_the_default() {
        let dir = temp_dir("frame-bounds");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":4,"appearance":"system","accent":"blue",
                "density":"comfortable",
                "notifications":{"enabled":true,"preview":true,"sound":true,
                    "mentions_only":false,"close_to_tray":false},
                "accounts":{},"recent":[],
                "window":{"width":999999.0,"height":-20.0,
                    "x":99999999,"y":-99999999,"maximized":true}}"#,
        )
        .unwrap();
        let frame = Settings::load_from(&path).window;
        assert_eq!(frame.width, MAX_WINDOW);
        assert_eq!(frame.height, MIN_WINDOW.1);
        assert_eq!(
            frame.position,
            Some((MAX_POSITION, -MAX_POSITION)),
            "a position is bounded, never dropped by an absurd value"
        );
        assert!(frame.maximized);

        // A file from before the frame existed opens at the default.
        std::fs::write(
            &path,
            r#"{"version":3,"appearance":"system","accent":"blue",
                "density":"comfortable",
                "notifications":{"enabled":true,"preview":true,"sound":true,
                    "mentions_only":false,"close_to_tray":false},
                "accounts":{},"recent":[]}"#,
        )
        .unwrap();
        let legacy = Settings::load_from(&path);
        assert_eq!(legacy.window, WindowFrame::DEFAULT);
        assert_eq!(legacy.notice, Some(Notice::Migrated { from: 3 }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_from_a_newer_build_is_not_trusted_at_launch() {
        let dir = temp_dir("frame-newer");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":999,"window":{"width":800.0,"height":600.0,
                "x":0,"y":0,"maximized":true}}"#,
        )
        .unwrap();
        let config = Config {
            data_dir: dir.clone(),
            domain: booplet_core::config::DEFAULT_DOMAIN.to_owned(),
        };
        assert_eq!(Settings::launch_frame(&config), WindowFrame::DEFAULT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_frame_with_no_position_omits_the_position() {
        let dir = temp_dir("frame-none");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.set_window_frame(WindowFrame {
            position: None,
            ..WindowFrame::DEFAULT
        });
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(value["window"]["x"], serde_json::Value::Null);
        assert_eq!(value["window"]["y"], serde_json::Value::Null);
        assert_eq!(Settings::load_from(&path).window.position, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_offscreen_mode_is_a_tooling_run() {
        // A golden must never read the developer's data. Keep this list in step
        // with Rune's headless modes: a new flag that renders offscreen but is
        // missing here would open the real settings store and `ui-state.json`.
        for flag in [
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
        ] {
            assert!(
                tooling_args([flag.to_string()]),
                "{flag} must be recognised as tooling"
            );
            assert!(
                tooling_args([format!("{flag}=value")]),
                "{flag}=value must be recognised as tooling"
            );
        }
    }
}
