//! The shortcut table's unit tests (booplet-8zm).

use super::*;

#[cfg(all(test, not(feature = "live")))]
mod shortcut_tests {
    use rune::{Chord, Key, KeyEvent, KeyPlatform, Keybind, Mods};

    use super::*;
    use crate::app::AppState;

    #[test]
    fn the_table_parses_and_covers_both_platforms() {
        assert!(unparsed().is_empty(), "every keys literal parses");
        for binding in bindings_all() {
            for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
                assert!(
                    !binding.keys.chords_on(platform).is_empty(),
                    "{} has a chord on {platform:?}",
                    binding.row.title
                );
            }
        }
    }

    fn event(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }

    #[test]
    fn every_row_has_one_distinct_id_and_the_id_list_is_the_table() {
        let ids: Vec<ShortcutId> = ROWS.iter().map(|row| row.id).collect();
        assert_eq!(
            ids,
            ShortcutId::ALL.to_vec(),
            "ALL lists every row, in order"
        );
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "an id names one row");
        for id in ShortcutId::ALL {
            assert!(id.row().is_some(), "every id has a row");
            assert!(!id.title().is_empty(), "{id:?} has a settings title");
            assert_eq!(
                ShortcutId::parse(&id.id()),
                Some(id),
                "the stored id reads back"
            );
        }
    }

    #[test]
    fn a_captured_chord_reads_back_as_the_table_writes_it() {
        for literal in ["mod+shift+s", "mod+k", "ctrl+tab", "alt+up", "f5"] {
            let chord = literal.parse::<Chord>().expect("a chord");
            let captured = chord_literal(
                &event_for_chord(chord, KeyPlatform::Linux),
                KeyPlatform::Linux,
            )
            .expect("a bindable chord");
            let captured = captured.parse::<Chord>().expect("a chord again");
            assert!(
                captured.same_keys(&chord, KeyPlatform::Linux),
                "{literal} round-trips through capture"
            );
        }
        // A bare letter would break typing; a modifier press is not a chord.
        assert_eq!(
            chord_literal(
                &event(
                    Key::Command('s'),
                    Mods {
                        cmd: true,
                        ctrl: true,
                        ..Mods::default()
                    }
                ),
                KeyPlatform::Linux
            )
            .as_deref(),
            Some("mod+s")
        );
        assert_eq!(
            chord_literal(
                &event(Key::Command('s'), Mods::default()),
                KeyPlatform::Linux
            ),
            None
        );
        assert_eq!(
            chord_literal(
                &event(
                    Key::Modifier {
                        modifier: rune::Modifier::ShiftLeft,
                        pressed: true
                    },
                    Mods {
                        shift: true,
                        ..Mods::default()
                    }
                ),
                KeyPlatform::Linux
            ),
            None
        );
        // On macOS a bare Ctrl is the Control key, not the primary: the literal
        // keeps `ctrl` so it still matches there.
        assert_eq!(
            chord_literal(
                &event(
                    Key::Command('j'),
                    Mods {
                        ctrl: true,
                        ..Mods::default()
                    }
                ),
                KeyPlatform::Mac
            )
            .as_deref(),
            Some("ctrl+j")
        );
    }

    #[test]
    fn only_one_modifier_chord_is_bindable() {
        assert_eq!(bindable("mod+shift+s").as_deref(), Some("mod+shift+s"));
        assert_eq!(bindable("f5").as_deref(), Some("f5"));
        assert_eq!(bindable("s"), None, "a bare letter is typing");
        assert_eq!(
            bindable("shift+tab"),
            None,
            "Shift alone is still typing/navigation"
        );
        assert_eq!(bindable("mod+a, mod+b"), None, "a remap is one chord");
        assert_eq!(bindable("mod+"), None);
        assert_eq!(
            bindable("mod+hyper+s"),
            None,
            "Hyper never reaches a KeyEvent, so the chord could not fire"
        );
    }

    #[test]
    fn a_conflicting_chord_is_refused_and_names_the_row() {
        let map = Keymap::default();
        let candidate = "mod+k".parse::<Keybind>().expect("a keybind");
        let taken = conflict(&map, ShortcutId::SaveSelected, &candidate)
            .expect("Quick switch is an Anywhere row");
        assert_eq!(taken.id, ShortcutId::Switch);
        assert_eq!(taken.title, "Quick switch");
        // The row itself never conflicts with its own chord.
        assert!(conflict(&map, ShortcutId::Switch, &candidate).is_none());
        // Two scoped rows that cannot both apply may share a chord, exactly as
        // the table's own duplicate check allows (Switcher vs Timeline).
        let pageup = "pageup".parse::<Keybind>().expect("a keybind");
        assert!(conflict(&map, ShortcutId::SwitcherNext, &pageup).is_none());
        // Two Anywhere rows may not, and a Layer row may not share with a Layer row.
        let esc = "escape".parse::<Keybind>().expect("a keybind");
        assert_eq!(
            conflict(&map, ShortcutId::Switch, &esc).map(|row| row.id),
            Some(ShortcutId::CloseLayer)
        );
        // The field's own Ctrl+C stays copy: a remap may not take it away.
        let copy = "mod+c".parse::<Keybind>().expect("a keybind");
        assert_eq!(
            conflict(&map, ShortcutId::SaveSelected, &copy).map(|row| row.id),
            Some(ShortcutId::FieldClipboard)
        );
    }

    #[test]
    fn a_remap_is_the_chord_dispatch_uses_and_the_sheet_shows() {
        let mut s = AppState::fixture();
        assert_eq!(
            s.settings
                .shortcuts
                .summary(ShortcutId::Switch, KeyPlatform::Linux),
            "Ctrl+K",
            "the default when nothing is remapped"
        );
        let jump = event(
            Key::Command('j'),
            Mods {
                cmd: true,
                ctrl: true,
                alt: true,
                ..Mods::default()
            },
        );
        assert_eq!(action_for_on(&jump, &s, KeyPlatform::Linux), None);
        assert!(s.settings.shortcuts.set(ShortcutId::Switch, "ctrl+alt+j"));
        assert_eq!(
            action_for_on(&jump, &s, KeyPlatform::Linux),
            Some(Action::Switch)
        );
        let old = event_for_chord(
            "mod+k".parse::<Chord>().expect("a chord"),
            KeyPlatform::Linux,
        );
        assert_eq!(
            action_for_on(&old, &s, KeyPlatform::Linux),
            None,
            "the default is gone"
        );
        let sheet = help_rows(&s.settings.shortcuts, KeyPlatform::Linux);
        let keys: Vec<&String> = sheet
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .filter(|row| row.title == "Quick switch")
            .flat_map(|row| row.keys.iter())
            .collect();
        assert_eq!(keys, vec!["Ctrl+Alt+J"], "the sheet shows the user's chord");
    }

    #[test]
    fn a_remap_onto_the_default_is_a_reset() {
        let mut map = Keymap::default();
        assert!(map.set(ShortcutId::Switch, "mod+shift+k"));
        assert!(map.is_remapped(ShortcutId::Switch));
        assert!(
            map.set(ShortcutId::Switch, "mod+k"),
            "the default is bindable"
        );
        assert!(!map.is_remapped(ShortcutId::Switch), "back on the default");
        assert!(map.is_empty());
    }

    #[test]
    fn stored_remaps_read_back_and_bad_entries_are_dropped() {
        let mut map = Keymap::default();
        assert!(map.set(ShortcutId::Switch, "mod+shift+k"));
        assert!(map.set(ShortcutId::CopySelected, "ctrl+alt+c"));
        let stored: Vec<(String, String)> = map
            .stored()
            .into_iter()
            .map(|(id, keys)| (id.id(), keys))
            .collect();
        let mut with_junk = stored.clone();
        with_junk.push(("invented-row".into(), "mod+9".into()));
        with_junk.push(("switch".into(), "s".into()));
        let read = Keymap::from_stored(with_junk);
        assert_eq!(
            read, map,
            "known ids survive; the unknown id and bare letter do not"
        );
        assert_eq!(
            read.summary(ShortcutId::Switch, KeyPlatform::Linux),
            "Ctrl+Shift+K"
        );
    }

    #[test]
    fn field_rows_are_documented_but_never_claimed() {
        let s = AppState::fixture();
        for binding in bindings_all().iter().filter(|b| b.row.when == When::Field) {
            for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
                let e = key_event(binding, platform);
                assert_eq!(
                    action_for_on(&e, &s, platform),
                    None,
                    "{} must stay in the message field",
                    binding.row.title
                );
            }
        }
    }
}
