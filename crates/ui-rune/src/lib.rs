//! Booplet on Rune: state, animation primitives, the responsive shell and
//! the inbox/timeline/composer slice.
//!
//! The binary is `booplet-rune`; this library exists so the in-process tests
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
pub mod attachment;
pub mod autostart;
pub mod compose_mode;
pub mod emoji;
pub mod favourites;
pub mod file_save;
pub mod forward;
pub mod help;
pub mod inbox_chrome;
pub mod inbox_row;
pub mod info_panel;
#[cfg(not(feature = "live"))]
pub mod info_scenes;
pub mod input;
pub mod keys;
pub mod mac;
pub mod media_audio;
pub mod media_cache;
pub mod media_heic;
pub mod media_live;
pub mod media_save;
#[cfg(not(feature = "live"))]
pub mod media_scenes;
pub mod media_sticker;
pub mod media_video;
pub mod media_viewer;
pub mod media_voice;
pub mod mention;
pub mod motion;
pub mod network_marks;
pub mod new_chat;
pub mod notify;
/// The real notifier over D-Bus (booplet-184). Linux only: the two interfaces
/// it speaks are freedesktop ones, and macOS/Windows keep [`notify::Noop`].
#[cfg(target_os = "linux")]
pub mod notify_desktop;
#[cfg(not(feature = "live"))]
pub mod photos;
/// When a chat counts as read (booplet-9yd): focus, visibility, the scroll
/// position, the debounce and the per-chat marker bookkeeping.
pub mod read_policy;
pub mod search_hits;
#[cfg(not(feature = "live"))]
pub mod search_scenes;
pub mod search_state;
pub mod settings;
#[cfg(not(feature = "live"))]
pub mod settings_scenes;
pub mod shortcuts;
pub mod theme;
pub mod timeline_blurhash;
pub mod timeline_bubble;
#[cfg(not(feature = "live"))]
pub mod timeline_fixtures;
pub mod timeline_heic;
pub mod timeline_media;
pub mod timeline_menu;
#[cfg(not(feature = "live"))]
pub mod timeline_menu_scenes;
pub mod timeline_reactions;
pub mod timeline_rows;
#[cfg(not(feature = "live"))]
pub mod timeline_scenes;
pub mod timeline_scroll;
pub mod timeline_typing;
pub mod tooltip;
/// Close to tray (booplet-e16): the background lifetime, the StatusNotifierItem
/// icon and the one close policy. The D-Bus half is Linux-only; macOS uses the
/// Dock as the way back and other platforms keep [`tray::NoopTray`].
pub mod tray;
pub mod unread_divider;
/// Self-update for the macOS app (docs/research/auto-update.md): the signed
/// manifest, the bundle swap and the check schedule. The network half is the
/// `self-update` feature.
pub mod update;
pub mod util;
pub mod view;
pub mod window_frame;
pub mod wizard;
pub mod wizard_fields;
#[cfg(not(feature = "live"))]
pub mod wizard_flows;
pub mod wizard_login;
#[cfg(not(feature = "live"))]
pub mod wizard_qr;
#[cfg(not(feature = "live"))]
pub mod wizard_scenes;
pub mod write_live;

pub use app::{AppMsg, AppState};
pub use view::view;
