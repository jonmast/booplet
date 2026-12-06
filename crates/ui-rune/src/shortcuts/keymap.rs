//! The user's remap overlay and chord capture (booplet-8zm).
//!
//! A stored file names rows by [`ShortcutId`] and holds one chord per row.
//! Everything that reads a chord goes through [`Keymap`], so dispatch and the
//! help sheet cannot drift from what the settings page shows.

use std::collections::BTreeMap;

use rune::{Chord, ChordKey, ChordMod, Key, KeyEvent, KeyPlatform, Keybind, Tx};

use super::*;
use crate::app::{AppMsg, AppState};

/// Why a remap was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemapError {
    /// The literal is not one bindable chord ("mod+shift+", "s", "mod+a, mod+b").
    Invalid,
    /// Another row that can be active at the same time already uses it.
    Conflict(&'static str),
}

impl std::fmt::Display for RemapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RemapError::Invalid => {
                f.write_str("That is not one chord — hold Ctrl/⌘ or Alt and press a key")
            }
            RemapError::Conflict(title) => write!(f, "Already used by \u{201c}{title}\u{201d}"),
        }
    }
}

/// The user's remaps: row ids to the one chord that row now listens for.
///
/// [`ROWS`] stays the defaults; this is the overlay the settings store keeps.
/// Everything that reads a chord — dispatch, the help sheet, the search row's
/// chip — asks this first, so there is still one effective table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    /// Canonical literal per row, in id order. Absent means the row's default.
    remapped: BTreeMap<ShortcutId, String>,
}

impl Keymap {
    /// The user's chord for `row`, or `None` for the table's default.
    pub fn override_for(&self, row: &Shortcut) -> Option<&str> {
        self.remapped.get(&row.id).map(String::as_str)
    }

    /// The chord `row` listens for now, parsed. `None` only if the table's own
    /// literal does not parse (a test asserts that never happens).
    pub fn keys(&self, row: &Shortcut) -> Option<Keybind> {
        match self.override_for(row) {
            Some(literal) => literal.parse::<Keybind>().ok(),
            None => row.keys.parse::<Keybind>().ok(),
        }
    }

    /// Whether `id` has been remapped away from its default.
    pub fn is_remapped(&self, id: ShortcutId) -> bool {
        self.remapped.contains_key(&id)
    }

    /// How many rows the user has remapped.
    pub fn len(&self) -> usize {
        self.remapped.len()
    }

    pub fn is_empty(&self) -> bool {
        self.remapped.is_empty()
    }

    /// Bind `id` to `literal`. The chord must be exactly one bindable chord; a
    /// second chord is not offered (the sheet shows one box per action).
    ///
    /// Rebinding a row to the chord it already has (its default, or the same
    /// keys in another spelling) clears the override instead of storing a
    /// no-op remap.
    pub fn set(&mut self, id: ShortcutId, literal: &str) -> bool {
        let Some(canonical) = bindable(literal) else {
            return false;
        };
        if let (Some(row), Ok(candidate)) = (id.row(), canonical.parse::<Chord>())
            && let Ok(default) = row.keys.parse::<Keybind>()
            && default
                .chords_on(KeyPlatform::current())
                .iter()
                .any(|chord| chord.same_keys(&candidate, KeyPlatform::current()))
        {
            self.remapped.remove(&id);
            return true;
        }
        self.remapped.insert(id, canonical);
        true
    }

    /// Put `id` back on its default.
    pub fn reset(&mut self, id: ShortcutId) {
        self.remapped.remove(&id);
    }

    /// Put every row back on its default.
    pub fn reset_all(&mut self) {
        self.remapped.clear();
    }

    /// The stored form: ids and canonical literals, in id order.
    pub fn stored(&self) -> Vec<(ShortcutId, String)> {
        self.remapped
            .iter()
            .map(|(id, keys)| (*id, keys.clone()))
            .collect()
    }

    /// Read a stored file's entries. Unknown ids, unknown chords and a chord
    /// with no modifier are dropped with a log line — one bad entry must not
    /// reset a whole store, and a bare letter remap would break typing.
    pub fn from_stored(entries: impl IntoIterator<Item = (String, String)>) -> Keymap {
        let mut keymap = Keymap::default();
        for (id, literal) in entries {
            let Some(id) = ShortcutId::parse(&id) else {
                tracing::debug!("shortcuts: ignoring an unknown stored id {id:?}");
                continue;
            };
            if id.row().is_none() {
                tracing::debug!("shortcuts: ignoring a stored id with no row {id:?}");
                continue;
            }
            if !keymap.set(id, &literal) {
                tracing::debug!(
                    "shortcuts: ignoring an unbindable stored chord {literal:?} for {id:?}"
                );
            }
        }
        keymap
    }

    /// The chords `row` listens for, in `platform`'s spelling.
    pub fn labels(&self, row: &Shortcut, platform: KeyPlatform) -> Vec<String> {
        match self.keys(row) {
            Some(keys) => keys
                .chords_on(platform)
                .iter()
                .map(|chord| chord.label_on(platform))
                .collect(),
            None => Vec::new(),
        }
    }

    /// One row's chord list, joined for a chip or a tooltip ("Ctrl+K").
    pub fn summary(&self, id: ShortcutId, platform: KeyPlatform) -> String {
        let Some(row) = id.row() else {
            return String::new();
        };
        self.labels(row, platform).join(" / ")
    }
}

/// The canonical literal for a bindable chord, or `None`.
///
/// A remap is one chord, and it must use a modifier: a bare `s` would be typing.
/// A function key is the exception (F5 is not a character). The primary
/// modifier is written `mod`, so a file made on Linux reads as ⌘ on macOS.
pub fn bindable(literal: &str) -> Option<String> {
    if literal.contains(',') {
        return None;
    }
    let chord = literal.trim().parse::<Chord>().ok()?;
    // Hyper never reaches a `KeyEvent`'s `Mods`, so a chord with it could not fire.
    if chord.has(ChordMod::Hyper) {
        return None;
    }
    let has_modifier = chord.has(ChordMod::Primary)
        || chord.has(ChordMod::Ctrl)
        || chord.has(ChordMod::Alt)
        || chord.has(ChordMod::Super);
    if !has_modifier && !matches!(chord.key(), ChordKey::Function(_)) {
        return None;
    }
    Some(chord.to_string())
}

/// The row that already owns `candidate` in a state `id` can also be in, if any.
///
/// Two rows may share a chord only where they cannot both apply: the scoped
/// rows ([`When::Switcher`], [`When::NewChat`], [`When::Forward`], [`When::Layer`],
/// [`When::Timeline`]). An `Anywhere` row applies in every state, and the
/// existing table test (`no_chord_is_bound_twice_where_both_rows_apply`) also
/// refuses two `Layer` rows, so a remap obeys the same rule instead of
/// inventing a looser one. The field's own rows are refused outright: the app's
/// chords win over the editor, so a remap onto Ctrl+C would take copy away from
/// the draft. Checks both platform mappings, because a stored file is shared.
pub fn conflict(keymap: &Keymap, id: ShortcutId, candidate: &Keybind) -> Option<&'static Shortcut> {
    for row in ROWS {
        if row.id == id {
            continue;
        }
        let Some(keys) = keymap.keys(row) else {
            continue;
        };
        let shared = [KeyPlatform::Linux, KeyPlatform::Mac]
            .iter()
            .any(|platform| {
                candidate.chords_on(*platform).iter().any(|chord| {
                    keys.chords_on(*platform)
                        .iter()
                        .any(|other| other.same_keys(chord, *platform))
                })
            });
        if !shared {
            continue;
        }
        // The field's own chords are never claimed *by the table*, but the
        // app's chords run before the editor: a remap onto Ctrl+C would take
        // copy away from the draft. Refuse those too.
        if row.when == When::Field {
            return Some(row);
        }
        let compatible = row.when != When::Anywhere
            && matches!(id.row().map(|r| r.when), Some(when) if when != When::Anywhere)
            && !(row.when == When::Layer && id.row().map(|r| r.when) == Some(When::Layer));
        if !compatible {
            return Some(row);
        }
    }
    None
}

/// The chord `e` is, in the table's literal syntax, or `None` when it is not
/// something the shortcuts page accepts: a modifier-only press, a bare letter,
/// or a key with no chord name.
pub fn chord_literal(e: &KeyEvent, platform: KeyPlatform) -> Option<String> {
    if matches!(e.key, Key::Modifier { .. }) {
        return None;
    }
    let key = match &e.key {
        Key::Command(c) => ChordKey::Char(*c),
        Key::Enter => ChordKey::Enter,
        Key::Tab => ChordKey::Tab,
        Key::Escape => ChordKey::Escape,
        Key::Backspace => ChordKey::Backspace,
        Key::Delete => ChordKey::Delete,
        Key::Insert => ChordKey::Insert,
        Key::Home => ChordKey::Home,
        Key::End => ChordKey::End,
        Key::PageUp => ChordKey::PageUp,
        Key::PageDown => ChordKey::PageDown,
        Key::Left => ChordKey::Left,
        Key::Right => ChordKey::Right,
        Key::Up => ChordKey::Up,
        Key::Down => ChordKey::Down,
        Key::Function(n) => ChordKey::Function(*n),
        Key::ContextMenu => ChordKey::ContextMenu,
        Key::PrintScreen => ChordKey::PrintScreen,
        Key::ScrollLock => ChordKey::ScrollLock,
        Key::Pause => ChordKey::Pause,
        _ => return None,
    };
    let mut chord = Chord::new(key);
    // Off macOS Ctrl *is* the primary, so a captured Ctrl chord is written
    // `mod` (and reads as ⌘ on macOS). `ctrl` is the literal Control key, which
    // only exists as a separate modifier on macOS.
    if e.mods.cmd {
        chord = chord.with(ChordMod::Primary);
    }
    if platform == KeyPlatform::Mac && e.mods.ctrl {
        chord = chord.with(ChordMod::Ctrl);
    }
    if e.mods.alt {
        chord = chord.with(ChordMod::Alt);
    }
    if e.mods.shift {
        chord = chord.with(ChordMod::Shift);
    }
    if e.mods.logo {
        chord = chord.with(ChordMod::Super);
    }
    bindable(&chord.to_string())
}

/// One key press while the settings page is capturing a new chord. Escape
/// cancels; a bindable chord is applied (or refused with the conflict named);
/// everything else is swallowed so a half-pressed chord cannot act on the app
/// behind the sheet. Returns whether the key was consumed.
pub fn capture(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(id) = s.settings.capture.filter(|_| s.settings.open) else {
        return false;
    };
    let platform = KeyPlatform::current();
    if e.key == Key::Escape && !e.mods.cmd && !e.mods.alt && !e.mods.ctrl {
        s.update(
            AppMsg::Settings(crate::settings::SettingsMsg::Capture(None)),
            tx,
        );
        return true;
    }
    match chord_literal(e, platform) {
        Some(literal) => s.update(
            AppMsg::Settings(crate::settings::SettingsMsg::Remap { id, keys: literal }),
            tx,
        ),
        None if matches!(e.key, Key::Modifier { .. }) => {}
        None => s.update(
            AppMsg::Settings(crate::settings::SettingsMsg::CaptureError(
                "That is not one chord — hold Ctrl/⌘ or Alt and press a key".into(),
            )),
            tx,
        ),
    }
    true
}
