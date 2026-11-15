//! `beeper-lite-rune` — the Rune binary.
//!
//! Mock by default; `BEEPER_LIVE=1` in a `--features live` build opens the
//! stored read-only session. Headless runs (`--snap`, `--strip`, `--trace`,
//! `--script`) never need a display or a compositor.
//!
//! Scenes: `wide`, `switcher`, `history`, `typing`, `stream`, `lightbox`,
//! `group`, `lab`.

use beeper_lite_rune::app::{AppMsg, AppState, PAGE};
use beeper_lite_rune::keys::{ComposerKey, TimelineKey};
use beeper_lite_rune::view;
use rune::{AppSpec, Key, KeyEvent, Tx};

fn on_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    // Ctrl/Cmd+K toggles the palette anywhere, including from the composer.
    if e.is_command('k') {
        if s.switcher_open {
            s.update(AppMsg::CloseSwitcher, tx);
        } else {
            s.update(AppMsg::OpenSwitcher, tx);
        }
        return true;
    }

    // Escape closes the topmost layer only (lightbox, then switcher) — the
    // acceptance criterion from the GTK accounts-wizard probe.
    if e.key == Key::Escape {
        if s.lightbox.is_some() {
            s.update(AppMsg::CloseLightbox, tx);
            return true;
        }
        if s.switcher_open {
            s.update(AppMsg::CloseSwitcher, tx);
            return true;
        }
        return false;
    }

    // The switcher owns arrows and Return while it is open.
    if s.switcher_open {
        match e.key {
            Key::Down => {
                s.update(AppMsg::SwitcherMove(1), tx);
                return true;
            }
            Key::Up => {
                s.update(AppMsg::SwitcherMove(-1), tx);
                return true;
            }
            Key::Enter => {
                s.update(AppMsg::SwitcherAccept, tx);
                return true;
            }
            _ => {}
        }
    }

    // Recent/unread cycling without opening the palette (also the soak's fast
    // switch): Ctrl/Cmd+Up/Down.
    if e.mods.cmd && !s.switcher_open {
        match e.key {
            Key::Down => {
                s.update(AppMsg::Cycle(1), tx);
                return true;
            }
            Key::Up => {
                s.update(AppMsg::Cycle(-1), tx);
                return true;
            }
            _ => {}
        }
    }

    // Timeline navigation. Rune has no scrollbar widget, so these keys are the
    // keyboard path a message list needs (reviewer A's gap). They stay out of
    // the way while the composer has focus, where PageUp/Down belong to the
    // editor.
    if !s.composer.focused {
        let key = TimelineKey::new(&s.selected);
        match e.key {
            Key::PageUp => {
                tx.scroll_page(key.as_str(), -1);
                return true;
            }
            Key::PageDown => {
                tx.scroll_page(key.as_str(), 1);
                return true;
            }
            Key::Home => {
                tx.scroll_to_y(key.as_str(), 0.0);
                return true;
            }
            Key::End => {
                tx.scroll_to_bottom(key.as_str());
                return true;
            }
            _ => {}
        }
    }
    false
}

fn poll(s: &mut AppState, t: f64, tx: &mut Tx) -> bool {
    if !s.booted {
        s.update(AppMsg::Boot, tx);
        // The composer starts focused; the first frame should not have to be
        // clicked before typing works.
        tx.focus(ComposerKey::raw().as_str(), false);
    }
    s.poll(t, tx)
}

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

fn scene_none(_: &mut AppState) {}

fn scene_switcher(s: &mut AppState) {
    s.quiet(AppMsg::OpenSwitcher);
    s.switcher.text = "des".into();
    s.switcher.focus = s.switcher.text.len();
    s.switcher.anchor = s.switcher.focus;
    s.switcher_active = 0;
}

fn scene_history(s: &mut AppState) {
    for _ in 0..3 {
        s.quiet(AppMsg::LoadOlder);
    }
}

fn scene_typing(s: &mut AppState) {
    s.composer.text =
        "So: balcony until four, smaller kitchen — I say we take it.\nWhat do you think?".into();
    s.composer.focus = s.composer.text.len();
    s.composer.anchor = s.composer.focus;
}

fn scene_stream(s: &mut AppState) {
    s.stream = true;
}

fn scene_lightbox(s: &mut AppState) {
    let pick = s
        .timeline
        .iter()
        .find(|m| m.id == "cur-5")
        .or_else(|| s.timeline.iter().find(|m| m.photo.is_some()))
        .map(|m| m.id.clone());
    if let Some(id) = pick {
        s.quiet(AppMsg::OpenLightbox(id));
    }
}

fn scene_group(s: &mut AppState) {
    let pick = s
        .chats
        .iter()
        .find(|c| !c.is_dm && c.name.contains("Family"))
        .or_else(|| s.chats.iter().find(|c| !c.is_dm))
        .map(|c| c.id.clone());
    if let Some(id) = pick {
        s.quiet(AppMsg::Select(id));
    }
}

fn scene_lab(s: &mut AppState) {
    s.lab = true;
}

fn main() {
    let _ = PAGE;
    rune::run(AppSpec::<AppState> {
        scenes: &[
            ("wide", scene_none),
            ("switcher", scene_switcher),
            ("history", scene_history),
            ("typing", scene_typing),
            ("stream", scene_stream),
            ("lightbox", scene_lightbox),
            ("group", scene_group),
            ("lab", scene_lab),
        ],
        on_key: Some(on_key),
        poll: Some(poll),
        min_size: Some((360.0, 480.0)),
        ..AppSpec::new("beeper-lite · Rune", (1340.0, 900.0), AppState::new, view::view)
    });
}
