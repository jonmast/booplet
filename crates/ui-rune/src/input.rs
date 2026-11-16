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
    crate::shortcuts::dispatch(s, e, tx)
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
