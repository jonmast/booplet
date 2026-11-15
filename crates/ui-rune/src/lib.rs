//! beeper-lite on Rune: state, animation primitives, the responsive shell and
//! the inbox/timeline/composer slice.
//!
//! The binary is `beeper-lite-rune`; this library exists so the in-process tests
//! (`tests/`) can drive the same `AppState` and view the binary runs.
//!
//! ## Rules this crate follows
//!
//! * One owner: `AppState`. Handlers and `poll` get `&mut AppState`; the view is
//!   a pure `&AppState` function. No `RefCell`, no callback into a widget.
//! * No `unwrap`/`expect`/`panic!` outside tests (denied below with clippy).
//! * Keys are newtypes from [`keys`]; a typo is a compile error, not a silent
//!   no-op. `tests/keys.rs` asserts every key the view creates resolves.
//! * Motion goes through [`motion`] tokens and [`anim`] math; the view never
//!   hand-writes an easing curve.
//! * `--snap --at t`, `--strip` and `--trace` are the verification loop; see
//!   `scripts/qa/rune-snap.sh` and `scripts/qa/rune-motion-lint.py`.

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod anim;
pub mod app;
pub mod input;
pub mod keys;
pub mod media_live;
pub mod motion;
pub mod photos;
pub mod theme;
pub mod util;
pub mod view;

pub use app::{AppMsg, AppState};
pub use view::view;
