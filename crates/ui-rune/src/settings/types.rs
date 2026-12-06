//! The settings surface's own types (booplet-8zm).
//!
//! Plain preference values and their stable store ids. Every enum that is
//! written to `ui-settings.json` keeps the id mapping next to the variants, so
//! reordering a list cannot change what a file means.

use booplet_ui_model::model::Network;

use super::*;
use crate::search_state::{ChatKind, TimeRange};
use crate::shortcuts::ShortcutId;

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

/// The self-updater's preference (docs/research/auto-update.md). On by
/// default: an updating build exists to update. Off stops the timed checks; a
/// manual "Check now" still runs. Builds without the updater ignore it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdatePrefs {
    pub auto_check: bool,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        UpdatePrefs { auto_check: true }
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
    AutoUpdate,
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
            Pref::AutoUpdate => "updates-auto-check",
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
