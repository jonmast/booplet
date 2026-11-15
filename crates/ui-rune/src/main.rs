//! `beeper-lite-rune` — the Rune binary.
//!
//! Mock by default; `BEEPER_LIVE=1` in a `--features live` build opens the
//! stored read-only session. Headless runs (`--snap`, `--strip`, `--trace`,
//! `--script`) never need a display or a compositor.
//!
//! Scenes: `wide`, `switcher`, `history`, `typing`, `stream`, `lightbox`,
//! `group`, `lab`.

use beeper_lite_rune::app::{AppMsg, AppState};
use beeper_lite_rune::input::{on_key, poll};
use beeper_lite_rune::view;
use rune::AppSpec;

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
