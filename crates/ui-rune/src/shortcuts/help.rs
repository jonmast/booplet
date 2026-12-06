//! The help sheet's view of the shortcut table (booplet-8zm).
//!
//! Rows and their platform spelling come from [`ROWS`] with the user's remap
//! overlay, so the sheet cannot drift from the chords that fire.

use rune::{Chord, ChordKey, ChordMod, Key, KeyEvent, KeyPlatform, Mods};

use super::*;

// ---------------------------------------------------------------------------
// The help sheet's view of the same table
// ---------------------------------------------------------------------------

/// One line of the help sheet: what it does, the detail under it, and the chords
/// that do it in this platform's spelling.
#[derive(Clone)]
pub struct HelpRow {
    pub title: &'static str,
    pub detail: &'static str,
    /// One label per chord ("Ctrl+K", "Ctrl+F"). `⌘1…⌘9` is one label.
    pub keys: Vec<String>,
}

/// The sheet's sections for `platform`, derived from [`ROWS`] with the user's
/// remaps overlaid — the table is the only place a binding is written, so the
/// sheet cannot drift from the keys (booplet-x0u.6).
pub fn help_rows(keymap: &Keymap, platform: KeyPlatform) -> Vec<(Group, Vec<HelpRow>)> {
    let mut out: Vec<(Group, Vec<HelpRow>)> = Vec::new();
    for row in ROWS {
        if let Action::ChatAt(n) = row.action {
            // ⌘1…⌘9 collapses to one line: nine identical titles are noise.
            if n == 1 {
                let first = first_label(keymap, row, platform).unwrap_or_default();
                let last = ROWS
                    .iter()
                    .rfind(|r| matches!(r.action, Action::ChatAt(_)))
                    .and_then(|r| first_label(keymap, r, platform))
                    .unwrap_or_default();
                push_row(
                    &mut out,
                    row.group,
                    HelpRow {
                        title: row.title,
                        detail: row.detail,
                        keys: vec![format!("{first}…{last}")],
                    },
                );
            }
            continue;
        }
        let keys = keymap.labels(row, platform);
        if keys.is_empty() {
            continue;
        }
        push_row(
            &mut out,
            row.group,
            HelpRow {
                title: row.title,
                detail: row.detail,
                keys,
            },
        );
    }
    out
}

fn push_row(out: &mut Vec<(Group, Vec<HelpRow>)>, group: Group, row: HelpRow) {
    if let Some((_, rows)) = out.iter_mut().find(|(g, _)| *g == group) {
        rows.push(row);
        return;
    }
    out.push((group, vec![row]));
}

fn first_label(keymap: &Keymap, row: &Shortcut, platform: KeyPlatform) -> Option<String> {
    keymap.labels(row, platform).into_iter().next()
}

/// The platform's name for the sheet's header ("macOS" / "Linux").
pub fn platform_name(platform: KeyPlatform) -> &'static str {
    match platform {
        KeyPlatform::Mac => "macOS",
        KeyPlatform::Windows => "Windows",
        KeyPlatform::Linux => "Linux",
    }
}

/// The modifier the sheet's header names: ⌘ on macOS, Ctrl elsewhere.
pub fn primary_name(platform: KeyPlatform) -> &'static str {
    match platform {
        KeyPlatform::Mac => "⌘",
        _ => "Ctrl",
    }
}

/// The key event a chord arrives as on `platform`. Modifiers are the ones that
/// platform reports: ⌘ is `cmd + logo` on macOS and Ctrl is `cmd + ctrl` on Linux,
/// exactly as a window delivers them.
pub fn event_for_chord(chord: Chord, platform: KeyPlatform) -> KeyEvent {
    let mut mods = Mods::default();
    for m in chord.mods_on(platform) {
        match m {
            // A bare `cmd` is Rune's own spelling for "this platform's primary
            // modifier" (`Mods`: "a `Mods` with `cmd` and neither key holds
            // `platform`'s primary"). Spelling it out — `cmd + logo` for ⌘,
            // `cmd + ctrl` for Ctrl — would be resolved against *this* build's
            // keyboard, so a Linux test host could not press the macOS form. The
            // modifiers a platform actually reports are asserted by name in
            // `the_platforms_do_not_share_a_command_modifier`.
            ChordMod::Primary => mods.cmd = true,
            ChordMod::Ctrl if platform == KeyPlatform::Mac => mods.ctrl = true,
            ChordMod::Ctrl => {
                mods.cmd = true;
                mods.ctrl = true;
            }
            ChordMod::Alt => mods.alt = true,
            ChordMod::Shift => mods.shift = true,
            ChordMod::Super => mods.logo = true,
            // `Mods` has no Hyper bit (Rune reads it from `Tx::key_modifier_state`), and
            // `keymap::bindable` refuses a chord that uses it, so no binding carries one.
            ChordMod::Hyper => {}
        }
    }
    let key = match chord.key() {
        ChordKey::Char(c) => Key::Command(c),
        ChordKey::Enter => Key::Enter,
        ChordKey::Tab => Key::Tab,
        ChordKey::Escape => Key::Escape,
        ChordKey::Backspace => Key::Backspace,
        ChordKey::Delete => Key::Delete,
        ChordKey::Insert => Key::Insert,
        ChordKey::Home => Key::Home,
        ChordKey::End => Key::End,
        ChordKey::PageUp => Key::PageUp,
        ChordKey::PageDown => Key::PageDown,
        ChordKey::Left => Key::Left,
        ChordKey::Right => Key::Right,
        ChordKey::Up => Key::Up,
        ChordKey::Down => Key::Down,
        ChordKey::Function(n) => Key::Function(n),
        ChordKey::ContextMenu => Key::ContextMenu,
        ChordKey::PrintScreen => Key::PrintScreen,
        ChordKey::ScrollLock => Key::ScrollLock,
        ChordKey::Pause => Key::Pause,
        // A future key Rune grows: nothing in the table uses it yet, and a test
        // would fail on the row that did rather than silently pressing F0.
        _ => Key::Function(0),
    };
    KeyEvent { key, mods }
}

/// [`event_for_chord`] for a binding's first chord: what pressing the row looks
/// like. `tests/keys_shortcuts.rs` presses every chord of every row on both
/// platform mappings, so the platform resolution is proven, not assumed.
pub fn key_event(binding: &Binding, platform: KeyPlatform) -> KeyEvent {
    let chord = binding
        .keys
        .chords_on(platform)
        .first()
        .copied()
        .unwrap_or_else(|| Chord::new(ChordKey::Char('k')));
    event_for_chord(chord, platform)
}
