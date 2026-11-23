#![cfg(not(feature = "live"))]

//! Forwarding (booplet-njt) on the mock: the picker filters by name, recent
//! chats lead, a supported target receives a local copy, and an unsupported
//! target is refused with the capability reason and no event.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::forward::ForwardMsg;
use booplet_rune::keys::{ForwardPickerKey, ForwardRowKey, MessageMenuItemKey};
use booplet_rune::shortcuts::{self, Layer};
use booplet_rune::view::view as root_view;
use booplet_ui_model::forward::NO_TEXT;
use rune::{Env, Runtime, Tx};

fn source(state: &AppState) -> booplet_ui_model::model::Msg {
    state
        .timeline
        .iter()
        .find(|m| !m.notice && !m.redacted && !m.utd && !m.body.is_empty())
        .cloned()
        .expect("the fixture timeline has a message")
}

fn picker_for(state: &mut AppState, msg_id: &str) {
    let mut tx = Tx::default();
    state.update(AppMsg::Forward(ForwardMsg::Open(msg_id.into())), &mut tx);
    assert!(state.forward.open, "the picker opened");
}

fn filter_to(state: &mut AppState, query: &str) {
    let mut tx = Tx::default();
    state.forward.query.replace_text(query);
    state.update(AppMsg::Forward(ForwardMsg::Changed), &mut tx);
}

fn target_not_selected(state: &AppState, query: &str) -> String {
    state
        .chats
        .iter()
        .find(|c| c.id != state.selected && c.name.contains(query))
        .map(|c| c.id.clone())
        .expect("a target chat")
}

#[test]
fn the_picker_filters_by_name_and_recent_chats_come_first() {
    let mut state = AppState::fixture();
    let source = source(&state);
    picker_for(&mut state, &source.id);
    assert_eq!(shortcuts::top_layer(&state), Some(Layer::Forward));

    let all = state.forward_rows();
    assert!(!all.is_empty());
    assert_eq!(
        all[0].chat_id, state.recent[0],
        "the most-recently-used chat leads"
    );

    let name = state
        .chats
        .iter()
        .find(|c| !c.name.is_empty())
        .map(|c| c.name.clone())
        .expect("a chat");
    filter_to(&mut state, &name);
    let rows = state.forward_rows();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|row| row.name.to_lowercase().contains(&name.to_lowercase())),
        "every row matches the filter: {rows:?}"
    );
}

#[test]
fn forwarding_to_a_mock_chat_appends_a_copy_there() {
    let mut state = AppState::fixture();
    let source = source(&state);
    let target = target_not_selected(&state, "");
    picker_for(&mut state, &source.id);
    filter_to(&mut state, "");
    let rows = state.forward_rows();
    let index = rows
        .iter()
        .position(|row| row.chat_id == target)
        .expect("the target is in the first window");
    let name = rows[index].name.clone();

    let mut tx = Tx::default();
    state.update(AppMsg::Forward(ForwardMsg::Pick(index)), &mut tx);

    assert!(
        !state.forward.open,
        "a successful forward closes the picker"
    );
    assert!(
        state.toasts.iter().any(|toast| toast.text.contains(&name)),
        "the toast names the target"
    );

    // Opening the target shows the copy the mock kept for it.
    state.update(AppMsg::Select(target.clone()), &mut tx);
    assert!(
        state
            .timeline
            .iter()
            .any(|m| m.mine && m.forward.is_some() && m.body == source.body),
        "the forwarded text is in the target chat"
    );
    assert_eq!(
        state.chat(&target).map(|chat| chat.preview.clone()),
        Some(booplet_rune::util::one_line(
            &format!("You: {}", source.body),
            120
        )),
        "the inbox row preview follows the forward"
    );
}

#[test]
fn an_unsupported_target_is_refused_with_the_reason_and_sends_nothing() {
    let mut state = AppState::fixture();
    let source = source(&state);
    let target = target_not_selected(&state, "");
    // The target advertises no text: the picker greys it and the handler
    // refuses with the same sentence.
    if let Some(chat) = state.chats.iter_mut().find(|c| c.id == target) {
        chat.caps = booplet_core::features::RoomCapabilities::from_features(
            &serde_json::json!({"text": 0}),
        );
    }
    picker_for(&mut state, &source.id);
    filter_to(&mut state, "");

    let rows = state.forward_rows();
    let index = rows
        .iter()
        .position(|row| row.chat_id == target)
        .expect("the target is listed");
    assert_eq!(rows[index].reason, Some(NO_TEXT));

    let mut tx = Tx::default();
    state.update(AppMsg::Forward(ForwardMsg::Pick(index)), &mut tx);
    assert!(state.forward.open, "a refused target keeps the picker open");
    assert!(
        state.toasts.iter().any(|toast| toast.text == NO_TEXT),
        "the refusal is the target's reason"
    );
    state.update(AppMsg::Select(target.clone()), &mut tx);
    assert!(
        !state.timeline.iter().any(|m| m.mine && m.forward.is_some()),
        "nothing was forwarded"
    );
}

#[test]
fn the_picker_mounts_and_draws_a_row_for_each_target() {
    let mut state = AppState::fixture();
    let source = source(&state);
    picker_for(&mut state, &source.id);
    let first = state
        .forward_rows()
        .first()
        .map(|row| row.chat_id.clone())
        .expect("a target");
    state.composer.focused = false;
    let mut rt = Runtime::new(state, root_view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.presented(ForwardPickerKey::raw().as_str()).is_some(),
        "the picker is drawn"
    );
    assert!(
        rt.presented(ForwardRowKey::new(&first).as_str()).is_some(),
        "the first target row is drawn"
    );
}

#[test]
fn the_message_menu_forward_item_opens_the_picker() {
    let mut state = AppState::fixture();
    let source = source(&state);
    state.menus.message = Some(source.id.clone());
    state.composer.focused = false;
    let mut rt = Runtime::new(state, root_view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key = MessageMenuItemKey::new(format!("{}-forward", source.id));
    let (rect, _) = rt
        .presented(key.as_str())
        .expect("the Forward item is drawn");
    let (x, y) = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.forward.open, "Forward opened the picker");
    assert_eq!(
        shortcuts::top_layer(&rt.state),
        Some(Layer::Forward),
        "the picker is the top layer"
    );
}
