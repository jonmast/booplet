//! The versioned settings store (booplet-8zm).
//!
//! Load, migrate and save `ui-settings.json`, plus the wire shapes it is read
//! as. A corrupt file falls back to defaults and is kept aside; a newer build's
//! file is never overwritten. `tests/settings.rs` asserts the written key set.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::*;

impl Settings {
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

    pub(super) fn snapshot(&self) -> Stored {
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
            updates: StoredUpdates {
                auto_check: self.updates.auto_check,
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
    pub(super) fn adopt(&mut self, text: &str, path: &Path) {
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

    pub(super) fn from_stored(&mut self, stored: Stored) {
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
        self.updates.auto_check = stored.updates.auto_check;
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
    pub(super) fn from_v1(&mut self, value: &serde_json::Value) {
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

    pub(super) fn reset_corrupt(&mut self, path: &Path) {
        self.notice = Some(Notice::Reset);
        let aside = path.with_extension("json.corrupt");
        // Keep the evidence when we can; a failure to rename must not stop the
        // defaults from being used or saved.
        let _ = std::fs::rename(path, &aside);
        self.save();
    }
}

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
pub(super) struct Stored {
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
    /// The self-updater's switch (docs/research/auto-update.md). `default`
    /// reads a file written before it existed as "on"; no `STORE_VERSION` bump.
    #[serde(default)]
    updates: StoredUpdates,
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
pub(super) struct StoredWindow {
    pub(super) width: f32,
    pub(super) height: f32,
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    #[serde(default)]
    pub(super) maximized: bool,
}

impl StoredWindow {
    pub(super) fn position(&self) -> Option<(i32, i32)> {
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

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
struct StoredUpdates {
    #[serde(default = "yes")]
    auto_check: bool,
}

impl Default for StoredUpdates {
    fn default() -> Self {
        StoredUpdates {
            auto_check: UpdatePrefs::default().auto_check,
        }
    }
}

/// serde's default for a missing bool must be Beeper's "on", not `false`.
fn yes() -> bool {
    true
}
