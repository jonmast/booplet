//! App-level input and the per-frame poll.
//!
//! These live in the library (not `main.rs`) so `tests/` can install the real
//! `on_key` and `poll` on a `Runtime` and drive exactly the binary's behaviour.
//! `main.rs` only wires them into `AppSpec`.

use crate::app::{AppMsg, AppState};
use crate::keys::{ComposerKey, TimelineKey};
use rune::{Key, KeyEvent, Tx};

pub fn on_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    // Ctrl/Cmd+K toggles the palette anywhere, including from the composer.
    if e.is_command('k') {
        if s.switcher_open {
            s.update(AppMsg::CloseSwitcher, tx);
        } else {
            s.update(AppMsg::OpenSwitcher, tx);
        }
        return true;
    }

    // Ctrl+, opens the accounts surface (Beeper's settings shows accounts
    // first). Package P5 will put its settings beside this surface; until the
    // rail's gear is wired, this and the QA scenes are the way in.
    if e.is_command(',') {
        s.update(AppMsg::Wizard(crate::wizard::WizardMsg::Open), tx);
        return true;
    }

    // The accounts surface and the add-account sheet are layers above the app:
    // Escape pops exactly one of them per press (wizard sheet, then the surface,
    // then the app's own layers). This is P4's acceptance criterion, and it is
    // the fix for the GTK probe's P1-1/P2-2, where Escape closed the window
    // behind the wizard and orphaned it.
    if e.key == Key::Escape && s.wizard.any_layer() {
        s.update(
            AppMsg::Wizard(crate::wizard::WizardMsg::Escape),
            tx,
        );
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

pub fn poll(s: &mut AppState, t: f64, tx: &mut Tx) -> bool {
    if !s.booted {
        s.update(AppMsg::Boot, tx);
        // The composer starts focused; the first frame should not have to be
        // clicked before typing works.
        tx.focus(ComposerKey::raw().as_str(), false);
    }
    s.poll(t, tx)
}
