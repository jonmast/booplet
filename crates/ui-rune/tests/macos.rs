#![cfg(not(feature = "live"))]

//! The macOS seam that can be proved without a Mac (P10).
//!
//! A command chord is written once, as `mod+…`, and resolved by Rune against the
//! platform: ⌘ on macOS, Ctrl elsewhere. The native menu bar repeats a few of
//! those chords, and these tests keep the two from drifting:
//!
//! * every menu chord parses to ⌘ on macOS (and to Ctrl on Linux),
//! * every menu item names an action the keyboard table also binds, with the
//!   same chord,
//! * the help sheet's own labels are ⌘K / ⌘F / ⌘, / ⌘/ on macOS,
//! * a menu click and the keyboard row apply the same [`AppMsg`] effect,
//! * the titlebar band's arithmetic reserves the window's insets and nothing on
//!   a platform that has none (Linux, where all the goldens run).
//!
//! What these cannot prove is a physical ⌘ press or a linked AppKit binary; the
//! user's smoke run in `docs/port/macos.md` covers that.

use beeper_lite_rune::app::AppState;
use beeper_lite_rune::mac;
use beeper_lite_rune::shortcuts::{self, Action};
use rune::{Env, KeyPlatform, Runtime, Shortcut, Tx};

fn fixture() -> AppState {
    AppState::fixture()
}

/// The visible effect of one action, for comparing the menu path with the
/// keyboard path.
fn fingerprint(s: &AppState) -> (bool, bool, bool, String) {
    (s.switcher_open, s.help, s.settings.open, s.selected.clone())
}

#[test]
fn every_menu_chord_is_cmd_on_macos_and_ctrl_on_linux() {
    for entry in mac::MENU {
        let mac = Shortcut::parse_on(entry.keys, KeyPlatform::Mac)
            .unwrap_or_else(|e| panic!("{}: {} is not a shortcut: {e}", entry.title, entry.keys));
        let linux = Shortcut::parse_on(entry.keys, KeyPlatform::Linux)
            .unwrap_or_else(|e| panic!("{}: {} is not a shortcut: {e}", entry.title, entry.keys));
        assert!(
            mac.to_string().starts_with("super+"),
            "{} shows ⌘ on macOS (parsed {})",
            entry.title,
            mac
        );
        assert!(
            linux.to_string().starts_with("ctrl+"),
            "{} shows Ctrl on Linux (parsed {})",
            entry.title,
            linux
        );
        // The menu never spells a command chord itself.
        assert!(
            !entry.keys.contains("ctrl+") && !entry.keys.contains("super+"),
            "{}: use mod+, not a platform's own modifier",
            entry.title
        );
    }
}

#[test]
fn every_menu_item_is_a_keyboard_row_with_the_same_chord() {
    for entry in mac::MENU {
        let binding = shortcuts::bindings_all()
            .iter()
            .find(|b| b.row.action == entry.action)
            .unwrap_or_else(|| panic!("{}: no shortcut row for {:?}", entry.title, entry.action));
        let chords: Vec<&str> = binding.row.keys.split(',').map(str::trim).collect();
        assert!(
            chords.contains(&entry.keys),
            "{}: the menu says {}, the table says {:?}",
            entry.title,
            entry.keys,
            binding.row.keys
        );
        // And the row resolves on both platforms, so the item can take a key
        // equivalent there.
        for platform in [KeyPlatform::Mac, KeyPlatform::Linux] {
            assert!(
                !binding.keys.chords_on(platform).is_empty(),
                "{} has no chord on {platform:?}",
                entry.title
            );
        }
    }
}

#[test]
fn the_help_sheet_reads_command_chords_on_macos() {
    let labels = |action: Action, platform: KeyPlatform| -> Vec<String> {
        let binding = shortcuts::bindings_all()
            .iter()
            .find(|b| b.row.action == action)
            .expect("the action has a row");
        binding
            .keys
            .chords_on(platform)
            .iter()
            .map(|chord| chord.label_on(platform))
            .collect()
    };

    // The chords the brief names for the Mac, plus the help sheet itself. The
    // table is P7/P11's and may gain rows; assert the mapping, not the order.
    assert!(
        labels(Action::Switch, KeyPlatform::Mac).contains(&"⌘K".to_string()),
        "quick switch is ⌘K on macOS"
    );
    assert_eq!(labels(Action::Settings, KeyPlatform::Mac), ["⌘,"]);
    assert_eq!(labels(Action::Help, KeyPlatform::Mac), ["⌘/"]);
    assert_eq!(
        labels(Action::ChatAt(1), KeyPlatform::Mac),
        ["⌘1"],
        "⌘1…⌘9 open the Nth chat"
    );
    assert_eq!(labels(Action::CloseWindow, KeyPlatform::Mac), ["⌘W"]);
    assert_eq!(labels(Action::Quit, KeyPlatform::Mac), ["⌘Q"]);

    // ⌘F is P11's in-chat find (the switcher keeps ⌘K), and ⌘⇧F is global
    // search: whichever action owns them, they must be Cmd on macOS and Ctrl on
    // Linux.
    assert!(
        labels(Action::FindInChat, KeyPlatform::Mac).contains(&"⌘F".to_string()),
        "⌘F is find-in-conversation"
    );
    assert!(
        labels(Action::GlobalSearch, KeyPlatform::Mac).contains(&"⇧⌘F".to_string()),
        "⌘⇧F is the global search layer"
    );
    let chord_named = |spec: &str, platform: KeyPlatform| {
        shortcuts::bindings_all()
            .iter()
            .flat_map(|b| b.keys.chords_on(platform))
            .find(|chord| chord.to_string() == spec)
            .copied()
            .unwrap_or_else(|| panic!("mod+f is bound on {platform:?}"))
    };
    assert_eq!(
        chord_named("mod+f", KeyPlatform::Mac).label_on(KeyPlatform::Mac),
        "⌘F"
    );
    assert_eq!(
        chord_named("mod+f", KeyPlatform::Linux).label_on(KeyPlatform::Linux),
        "Ctrl+F"
    );

    // The same rows are Ctrl on Linux: the mapping is Rune's, not a hard-coded
    // macOS spelling that would break the existing platform.
    assert!(
        labels(Action::Switch, KeyPlatform::Linux).contains(&"Ctrl+K".to_string()),
        "quick switch is Ctrl+K on Linux"
    );
    assert_eq!(labels(Action::Settings, KeyPlatform::Linux), ["Ctrl+,"]);
}

#[test]
fn a_menu_click_applies_the_same_action_as_its_chord() {
    for entry in mac::MENU {
        let mut via_menu = fixture();
        let mut menu_tx = Tx::default();
        (entry.run)(&mut via_menu, &mut menu_tx);

        let mut via_key = fixture();
        let mut key_tx = Tx::default();
        assert!(
            shortcuts::apply(&mut via_key, entry.action, &mut key_tx),
            "{}: the declared action is reachable",
            entry.title
        );

        assert_eq!(
            fingerprint(&via_menu),
            fingerprint(&via_key),
            "{}: the menu item and the keyboard row do different things",
            entry.title
        );
    }
}

#[test]
fn the_titlebar_band_is_reserved_only_where_the_window_reports_one() {
    // Linux (and every snapshot run) has no full-size titlebar.
    let skin = beeper_lite_rune::theme::Skin::new(true);
    assert!(mac::titlebar_band(&skin, rune::ChromeInsets::default()).is_none());
}

#[test]
fn a_reported_titlebar_pushes_the_shell_down_by_exactly_its_height() {
    let mut rt = Runtime::new(
        AppState::fixture(),
        beeper_lite_rune::view,
        (1200.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let (side, _) = rt.presented("sidebar").expect("the sidebar is mounted");
    assert_eq!(side[1], 0.0, "with no insets the shell starts at the top");

    // What a macOS window reports with App::titlebar: the band plus the
    // traffic lights' leading inset. Linux never sets this (the test is the
    // only place a non-zero inset is constructed).
    let mut insets = rune::ChromeInsets::default();
    insets.height = mac::TITLEBAR_HEIGHT;
    rt.set_chrome_insets(insets);
    rt.frame(1.0 / 60.0);

    let (side, _) = rt.presented("sidebar").expect("the sidebar stays mounted");
    assert!(
        (side[1] - mac::TITLEBAR_HEIGHT).abs() < 0.5,
        "the inbox starts under the band, not beneath the traffic lights: {side:?}"
    );
    // The chat column stops at the window's bottom edge, not 28 pt below it.
    let (chat, _) = rt
        .presented(beeper_lite_rune::keys::TimelineKey::new(&rt.state.selected).as_str())
        .expect("the open chat is mounted");
    assert!(
        chat[3] > 0.0,
        "the timeline still lays out inside the shortened body"
    );
}
