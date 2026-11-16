//! Scenes for the find bar, the global search layer and the notification toast
//! (P11).

use beeper_lite_ui_model::model::{Msg, Network};

use crate::app::{AppMsg, AppState};
use crate::search_state::SearchMsg;

fn find(s: &mut AppState, query: &str) {
    s.quiet(AppMsg::Search(SearchMsg::FindInChat));
    s.search.query.text = query.to_string();
    s.search.query.focus = s.search.query.text.len();
    s.search.query.anchor = s.search.query.focus;
    s.quiet(AppMsg::Search(SearchMsg::Changed));
}

fn global(s: &mut AppState, query: &str) {
    s.quiet(AppMsg::Search(SearchMsg::Open));
    s.search.query.text = query.to_string();
    s.search.query.focus = s.search.query.text.len();
    s.search.query.anchor = s.search.query.focus;
    s.quiet(AppMsg::Search(SearchMsg::Changed));
}

/// The find bar over a chat whose curated page mentions the radiator twice: a
/// count, a current hit and rows with the term painted.
pub fn find_hits(s: &mut AppState) {
    find(s, "the");
}

/// A query that matches nothing: the bar says so instead of showing an empty card.
pub fn find_none(s: &mut AppState) {
    find(s, "zzz");
}

/// A long message with the hit far from its start: the snippet windows around it
/// and the ellipses show where it was cut.
pub fn find_snippet(s: &mut AppState) {
    find(s, "radiator");
}

/// The global layer: chats and messages, in one list.
pub fn search_all(s: &mut AppState) {
    global(s, "the");
}

/// The global layer with messages only.
pub fn search_messages(s: &mut AppState) {
    global(s, "the");
    s.quiet(AppMsg::Search(SearchMsg::Scope(
        crate::search_state::Scope::Messages,
    )));
}

/// An arriving DM from a chat that is not open: the policy's toast, which is the
/// in-app notification this build ships (desktop notes stay off).
pub fn notify(s: &mut AppState) {
    let pick = s
        .chats
        .iter()
        .enumerate()
        .find(|(_, c)| c.id != s.selected && c.is_dm && !c.muted)
        .or_else(|| s.chats.iter().enumerate().find(|(_, c)| c.id != s.selected))
        .map(|(_, c)| (c.id.clone(), c.name.clone()));
    let Some((id, name)) = pick else { return };
    let mut msg = Msg::new(
        format!("{id}-stage-toast"),
        name,
        "the boiler is fixed — come home whenever",
        false,
        s.now,
    );
    msg.media = beeper_lite_ui_model::model::Media::None;
    s.notify_message(&id, &msg, false);
}

/// The same policy on a muted chat: nothing appears. Kept as a scene so a
/// reviewer can compare the two stills rather than trust the unit test alone.
pub fn notify_muted(s: &mut AppState) {
    let pick = s
        .chats
        .iter()
        .find(|c| c.id != s.selected && c.network == Network::Signal)
        .map(|c| c.id.clone());
    if let Some(id) = pick {
        s.quiet(AppMsg::Mute(id.clone()));
        let msg = Msg::new(
            format!("{id}-stage-toast"),
            "Maya",
            "the boiler is fixed — come home whenever",
            false,
            s.now,
        );
        s.notify_message(&id, &msg, false);
    }
}
