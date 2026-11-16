//! Scenes for Batch D2: the message menu, the reaction picker, the who-reacted
//! list, the source sheet and the received typing indicator.
//!
//! They share the reaction close-up (`timeline_fixtures::reactions`) so the same
//! rows are recognisable across the stills.

use crate::app::{AppMsg, AppState};
use crate::timeline_fixtures as fx;

fn show(s: &mut AppState) {
    s.timeline = fx::reactions(s.now);
    s.pages = 0;
    s.loading_older = false;
    s.actions_msg = None;
    s.flash = None;
    s.composer.focused = false;
}

/// The context menu over a message from the other side (mid-timeline, so it
/// opens below the row and the whole item list is visible).
pub fn context_menu(s: &mut AppState) {
    show(s);
    s.quiet(AppMsg::MessageMenu(Some("react-2".into())));
}

/// The same menu on one of our own messages: edit/delete are present, and the
/// menu aligns to the bubble's trailing edge.
pub fn context_menu_mine(s: &mut AppState) {
    show(s);
    s.quiet(AppMsg::MessageMenu(Some("react-4".into())));
}

/// The reaction picker anchored above a bubble.
pub fn reaction_picker(s: &mut AppState) {
    show(s);
    s.quiet(AppMsg::ReactionPicker(Some("react-2".into())));
}

/// The picker on our own message, where it grows from the bubble's trailing
/// corner instead of its leading one.
pub fn reaction_picker_mine(s: &mut AppState) {
    show(s);
    s.quiet(AppMsg::ReactionPicker(Some("react-4".into())));
}

/// "Who reacted" pinned above a chip.
pub fn reactors(s: &mut AppState) {
    show(s);
    s.quiet(AppMsg::OpenReactors {
        msg_id: "react-1".into(),
        emoji: "❤️".into(),
        pinned: true,
    });
}

/// The source sheet for a message with reactions and a reply-free body.
pub fn source(s: &mut AppState) {
    show(s);
    s.quiet(AppMsg::ShowSource(Some("react-2".into())));
}

/// Two people are typing, under a timeline that is already at rest. The still is
/// taken after the dot shimmer has settled.
pub fn typing(s: &mut AppState) {
    show(s);
    s.typing
        .show(vec!["Maya Chen".into(), "Tom Okafor".into()], s.clock());
}

/// The trace scene: the row is up at 0 s and expires at 0.9 s, so the trace has
/// an entrance, an exit and then idle frames.
pub fn typing_expire(s: &mut AppState) {
    show(s);
    s.typing.show_until(
        vec!["Maya Chen".into(), "Tom Okafor".into()],
        0.9,
    );
}
