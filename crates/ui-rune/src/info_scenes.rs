//! Scenes for the chat info surface (P11).
//!
//! The panel is *state*, so a still can show the docked column and the narrow
//! sheet without any input at all. `--snap --scene info` opens it before the
//! first frame, which Rune lands whole (a first-commit mount is cut, not
//! sprung); the motion script taps [`crate::keys::InfoToggleKey`] instead, so the
//! entrance and the resize across the breakpoint are what the trace sees.

use beeper_lite_ui_model::model::Network;

use crate::app::{AppMsg, AppState};
use crate::info_panel::InfoMsg;

fn open(s: &mut AppState) {
    s.quiet(AppMsg::Info(InfoMsg::Toggle));
}

/// The docked surface for the curated first chat: a photo-rich DM, muted and
/// pinned so both switches show their non-default state.
///
/// The state is set directly rather than through `AppMsg::Mute`/`Pin`: those
/// toasts, and a still of the panel is evidence of the panel, not of two toast
/// pills over its shared-media grid (`scene-notify` is the toast's evidence).
pub fn docked(s: &mut AppState) {
    let id = s.selected.clone();
    if let Some(chat) = s.chats.iter_mut().find(|c| c.id == id) {
        chat.pinned = true;
        chat.muted = true;
    }
    open(s);
}

/// A group: five named members plus the folded count, which is the case the
/// panel exists for.
pub fn group(s: &mut AppState) {
    let pick = s
        .chats
        .iter()
        .find(|c| !c.is_dm && c.member_names.len() > 2)
        .or_else(|| s.chats.iter().find(|c| !c.is_dm))
        .map(|c| c.id.clone());
    if let Some(id) = pick {
        s.quiet(AppMsg::Select(id));
    }
    open(s);
}

/// The empty state: a chat with no media and no member names (a fresh DM), so
/// both lists say what they are waiting for.
pub fn empty(s: &mut AppState) {
    let pick = s
        .chats
        .iter()
        .find(|c| c.is_dm && c.network == Network::Sms)
        .or_else(|| s.chats.iter().find(|c| c.is_dm))
        .map(|c| c.id.clone());
    if let Some(id) = pick {
        s.quiet(AppMsg::Select(id));
    }
    open(s);
}
