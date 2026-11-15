//! Scene functions for the timeline bubble matrix (`--scene timeline-*`).
//!
//! Each scene swaps the open chat's timeline for one close-up fixture, so the
//! still shows the variant at a readable size rather than wherever it happens to
//! land in the real 1,000-chat mock. The fixtures themselves (and their content
//! assertions) live in `timeline_fixtures`.

use beeper_lite_ui_model::model::Msg;

use crate::app::AppState;
use crate::timeline_fixtures as fx;

fn show(s: &mut AppState, rows: Vec<Msg>) {
    s.timeline = rows;
    s.pages = 0;
    s.loading_older = false;
    s.actions_msg = None;
    s.flash = None;
}

pub fn media(s: &mut AppState) {
    show(s, fx::media(s.now));
}

pub fn replies(s: &mut AppState) {
    show(s, fx::replies(s.now));
    // The ring a reply jump leaves on the message it lands on.
    s.flash_message("reply-4");
}

pub fn reactions(s: &mut AppState) {
    show(s, fx::reactions(s.now));
    // Hover is state, so a still frame can show the action bar (react/reply).
    s.actions_msg = Some("react-2".into());
}

pub fn links(s: &mut AppState) {
    show(s, fx::links(s.now));
}

pub fn states(s: &mut AppState) {
    show(s, fx::states(s.now));
}

pub fn group(s: &mut AppState) {
    show(s, fx::group(s.now));
}

pub fn heic(s: &mut AppState) {
    show(s, fx::heic(s.now));
}

pub fn text(s: &mut AppState) {
    show(s, fx::text_block(s.now));
}
