//! App-level input and the per-frame poll.
//!
//! These live in the library (not `main.rs`) so `tests/` can install the real
//! `on_key` and `poll` on a `Runtime` and drive exactly the binary's behaviour.
//! `main.rs` only wires them into `AppSpec`.
//!
//! `on_key` does no matching of its own: every chord, its platform spelling and its
//! context live in [`crate::shortcuts::ROWS`], so the bindings and the help sheet are
//! one table. What is left here is the unclaimed-key contract — `false` means the
//! focused editor (or Rune's own navigation) keeps the key, which is what makes
//! Ctrl+Z, Ctrl+A/C/V, Shift+Enter and Escape-with-nothing-open the field's.

use crate::app::{AppMsg, AppState};
use crate::keys::ComposerKey;
use rune::{KeyEvent, Tx};

pub fn on_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx) -> bool {
    // The Shortcuts page's "press a new chord" mode owns every key first: a
    // captured chord must not act on the app behind the sheet (booplet-x0u.6).
    if crate::shortcuts::capture(s, e, tx) {
        return true;
    }
    crate::shortcuts::dispatch(s, e, tx)
}

pub fn poll(s: &mut AppState, t: f64, tx: &mut Tx) -> bool {
    if !s.booted {
        s.update(AppMsg::Boot, tx);
        // The composer starts focused only when it can send. A read-only live
        // account must not open on a caret over the "Read-only account"
        // placeholder (QA round 2, P3-2); the field keeps its model focus off,
        // so nothing draws the caret.
        if s.can_compose() {
            tx.focus(ComposerKey::raw().as_str(), false);
        }
    }
    s.poll(t, tx)
}
