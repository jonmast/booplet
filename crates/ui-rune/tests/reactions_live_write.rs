#![cfg(feature = "live-write")]

//! Reactions on a `live-write` build (booplet-lq9).
//!
//! The live backend has an outgoing reaction path only when `live-write` is
//! compiled in. These tests prove the UI half of that gate: the hover action,
//! the context menu's quick reactions, "React…" and the picker are all back,
//! existing pills toggle, and a refused hand-off rolls the optimistic pill back
//! with a fixed toast. The transport itself is covered against matrix-sdk's
//! in-process mock homeserver in `ui-model/tests/live_write.rs`; nothing here
//! opens a session or reaches the network.
//!
//! The live-without-`live-write` counterpart lives in
//! `tests/live_integration.rs::a_live_account_without_live_write_offers_no_reaction_controls`.

use std::rc::Rc;

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::view::view as root_view;
use booplet_ui_model::backend::{Backend, BackendEvent};
use booplet_ui_model::model::{Chat, Msg, Network, Reaction};
use rune::{Env, Runtime, Tx};

struct SendSource {
    chats: Vec<Chat>,
}

impl Backend for SendSource {
    fn label(&self) -> &str {
        "live-write"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn can_send(&self) -> bool {
        true
    }
    fn chats(&self) -> Vec<Chat> {
        self.chats.clone()
    }
    fn open_chat(&self, _: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn react(&self, _chat_id: &str, _msg_id: &str, _emoji: &str) -> bool {
        true
    }
}

fn state() -> AppState {
    let chat = Chat::empty("room-a", "Maya", Network::WhatsApp);
    let mut state =
        AppState::with_backend_for_test(Rc::new(SendSource { chats: vec![chat] }), None);
    let mut msg = Msg::new("$r1", "Maya", "hello", false, 10);
    msg.reactions = vec![Reaction::new("👍", 2, false)];
    state.timeline = vec![msg];
    state
}

fn keys(rt: &Runtime<AppState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.key).collect()
}

#[test]
fn a_live_write_build_offers_every_reaction_control() {
    let mut state = state();
    assert!(state.can_react(), "live-write may write the own reaction");
    state.menus.message = Some("$r1".into());
    let mut rt = Runtime::new(state, root_view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let shown = keys(&rt);
    assert!(
        shown
            .iter()
            .any(|k| k.starts_with("message-menu-item-$r1-quick-")),
        "quick reactions are back: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|k| k == "message-menu-item-$r1-react-more"),
        "React… is back: {shown:?}"
    );
    assert!(
        shown.iter().any(|k| k == "reaction-$r1-👍"),
        "the existing pill is shown: {shown:?}"
    );

    // The picker the menu item opens is present too.
    rt.state.update(
        AppMsg::ReactionPicker(Some("$r1".into())),
        &mut Tx::default(),
    );
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    let shown = keys(&rt);
    assert!(
        shown.iter().any(|k| k == "reaction-picker"),
        "the emoji picker opens on live-write: {shown:?}"
    );
    assert!(
        shown
            .iter()
            .any(|k| k.starts_with("reaction-picker-cell-$r1-")),
        "the picker offers emoji cells: {shown:?}"
    );
}

#[test]
fn a_pill_press_toggles_the_optimistic_reaction() {
    let mut state = state();
    let mut tx = Tx::default();
    let chat = state.selected.clone();

    // Someone else's 👍: the click adds the same key as mine.
    state.update(
        AppMsg::React {
            chat_id: chat.clone(),
            msg_id: "$r1".into(),
            emoji: "👍".into(),
        },
        &mut tx,
    );
    assert_eq!(
        state.timeline[0].reactions[0].count, 3,
        "adding the same key raises the count"
    );
    assert!(state.timeline[0].reactions[0].mine);

    // Clicking it again removes the own reaction.
    state.update(
        AppMsg::React {
            chat_id: chat,
            msg_id: "$r1".into(),
            emoji: "👍".into(),
        },
        &mut tx,
    );
    assert_eq!(state.timeline[0].reactions[0].count, 2);
    assert!(!state.timeline[0].reactions[0].mine);
}

#[test]
fn a_refused_reaction_rolls_back_with_a_toast() {
    let mut state = state();
    let mut tx = Tx::default();
    let chat = state.selected.clone();
    state.update(
        AppMsg::React {
            chat_id: chat.clone(),
            msg_id: "$r1".into(),
            emoji: "👍".into(),
        },
        &mut tx,
    );
    assert!(state.timeline[0].reactions[0].mine, "optimistic add");

    state.update(
        AppMsg::Backend(BackendEvent::ReactionRejected {
            chat_id: chat,
            msg_id: "$r1".into(),
            emoji: "👍".into(),
        }),
        &mut tx,
    );
    assert_eq!(
        state.timeline[0].reactions[0].count, 2,
        "the pill is back to its server state"
    );
    assert!(!state.timeline[0].reactions[0].mine);
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.text.contains("Could not add your reaction")),
        "the failure is explained: {:?}",
        state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}
