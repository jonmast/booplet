#![cfg(not(feature = "live"))]

//! Forwarding (booplet-njt) on the mock: the picker filters by name, recent
//! chats lead, a supported target receives a local copy, and an unsupported
//! target is refused with the capability reason and no event.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::forward::ForwardMsg;
use booplet_rune::keys::{
    ForwardCheckKey, ForwardPickerKey, ForwardRowKey, ForwardSendKey, MessageMenuItemKey,
};
use booplet_rune::shortcuts::{self, Layer};
use booplet_rune::view::view as root_view;
use booplet_ui_model::backend::Backend;
use booplet_ui_model::forward::NO_TEXT;
use booplet_ui_model::model::{Chat, Msg, Network};
use rune::{Env, Key, KeyEvent, Mods, Runtime, Tx};

fn source(state: &AppState) -> booplet_ui_model::model::Msg {
    state
        .timeline
        .iter()
        .find(|m| !m.notice && !m.redacted && !m.utd && !m.body.is_empty())
        .cloned()
        .expect("the fixture timeline has a message")
}

/// The newest forwardable message: the timeline opens at its bottom, so its bubble is laid out
/// and an overlay anchored to it is drawn (Rune suppresses an anchored overlay whose anchor is
/// not in the tree instead of drawing it at the origin).
fn shown_source(state: &AppState) -> booplet_ui_model::model::Msg {
    state
        .timeline
        .iter()
        .rev()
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
    let source = shown_source(&state);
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

// ---------------------------------------------------------------------------
// Multi-target forward (booplet-njt.1)
// ---------------------------------------------------------------------------

/// A backend that records forwards and can refuse one target, so the partial
/// failure path is exercised without a network or the live-write feature.
struct RefusingBackend {
    chats: Vec<Chat>,
    refuse: String,
}

impl Backend for RefusingBackend {
    fn label(&self) -> &str {
        "script"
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
    fn forward(&self, chat_id: &str, _: &booplet_ui_model::forward::ForwardContent) -> bool {
        chat_id != self.refuse
    }
}

fn script_state(refuse: &str) -> AppState {
    let chats = vec![
        Chat::empty("a", "Ana", Network::Telegram),
        Chat::empty("b", "Ben", Network::Signal),
        Chat::empty("c", "Cara", Network::WhatsApp),
    ];
    let backend = RefusingBackend {
        chats,
        refuse: refuse.to_owned(),
    };
    let mut state = AppState::with_backend_for_test(std::rc::Rc::new(backend), None);
    state.composer.focused = false;
    state.timeline = vec![Msg::new("m1", "Maya", "hello", false, 0)];
    state
}

#[test]
fn checked_targets_get_one_copy_each_and_the_toast_counts_them() {
    let mut state = AppState::fixture();
    let source = source(&state);
    picker_for(&mut state, &source.id);
    filter_to(&mut state, "");
    let rows = state.forward_rows();
    let picks: Vec<String> = rows
        .iter()
        .filter(|row| row.chat_id != state.selected && row.enabled())
        .take(2)
        .map(|row| row.chat_id.clone())
        .collect();
    assert_eq!(picks.len(), 2, "two enabled targets in the window");

    let mut tx = Tx::default();
    for id in &picks {
        let index = state
            .forward_rows()
            .iter()
            .position(|row| &row.chat_id == id)
            .expect("the target is listed");
        state.update(AppMsg::Forward(ForwardMsg::Toggle(index)), &mut tx);
    }
    assert_eq!(state.forward.checked, picks, "both rows are checked");

    state.update(AppMsg::Forward(ForwardMsg::AcceptAll), &mut tx);
    assert!(!state.forward.open, "a batch forward closes the picker");
    assert!(
        state
            .toasts
            .iter()
            .any(|toast| toast.text == "Forwarded to 2 chats"),
        "one toast counts the batch: {:?}",
        state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
    for id in &picks {
        assert!(
            state
                .chat(id)
                .is_some_and(|chat| chat.preview.starts_with("You:")),
            "one copy per checked target ({id})"
        );
    }
}

#[test]
fn a_checked_target_stays_checked_when_the_filter_hides_it() {
    let mut state = AppState::fixture();
    let source = source(&state);
    picker_for(&mut state, &source.id);
    filter_to(&mut state, "");
    let rows = state.forward_rows();
    let target = rows
        .iter()
        .find(|row| row.chat_id != state.selected && row.enabled())
        .map(|row| (row.chat_id.clone(), row.name.clone()))
        .expect("an enabled target");
    let index = rows
        .iter()
        .position(|row| row.chat_id == target.0)
        .expect("its index");
    let mut tx = Tx::default();
    state.update(AppMsg::Forward(ForwardMsg::Toggle(index)), &mut tx);

    // Typing a filter that hides the checked chat must not silently drop it.
    filter_to(&mut state, "nobody-matches-this");
    assert!(state.forward_rows().is_empty());
    let checked = state.forward.checked_targets(&state.chats);
    assert_eq!(checked.len(), 1);
    assert_eq!(checked[0].chat_id, target.0);

    state.update(AppMsg::Forward(ForwardMsg::AcceptAll), &mut tx);
    assert!(
        state
            .chat(&target.0)
            .is_some_and(|chat| chat.preview.starts_with("You:")),
        "the hidden checked target still received its copy"
    );
}

#[test]
fn a_gated_target_cannot_be_checked() {
    let mut state = AppState::fixture();
    let source = source(&state);
    let target = target_not_selected(&state, "");
    if let Some(chat) = state.chats.iter_mut().find(|c| c.id == target) {
        chat.caps = booplet_core::features::RoomCapabilities::from_features(
            &serde_json::json!({"text": 0}),
        );
    }
    picker_for(&mut state, &source.id);
    filter_to(&mut state, "");
    let index = state
        .forward_rows()
        .iter()
        .position(|row| row.chat_id == target)
        .expect("the gated target is listed");
    let mut tx = Tx::default();
    state.update(AppMsg::Forward(ForwardMsg::Toggle(index)), &mut tx);
    assert!(
        state.forward.checked.is_empty(),
        "a gated row is not checked"
    );
    assert!(
        state.toasts.iter().any(|toast| toast.text == NO_TEXT),
        "Space on a gated row says why: {:?}",
        state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

#[test]
fn a_partial_failure_names_the_targets_that_failed() {
    let mut state = script_state("b");
    let mut tx = Tx::default();
    state.update(AppMsg::Forward(ForwardMsg::Open("m1".into())), &mut tx);
    assert!(
        state.forward.open,
        "the picker opened over the script backend"
    );
    state.update(AppMsg::Forward(ForwardMsg::Toggle(0)), &mut tx);
    state.update(AppMsg::Forward(ForwardMsg::Toggle(1)), &mut tx);
    assert_eq!(state.forward.checked, vec!["a", "b"]);

    state.update(AppMsg::Forward(ForwardMsg::AcceptAll), &mut tx);
    let toast = state
        .toasts
        .iter()
        .map(|toast| toast.text.as_str())
        .find(|text| text.contains("failed"))
        .unwrap_or_default()
        .to_owned();
    assert!(
        toast.contains("Forwarded to 1 of 2 chats") && toast.contains("Ben"),
        "the toast names the failed target: {toast:?}"
    );
    assert!(
        state
            .chat("a")
            .is_some_and(|chat| chat.preview.starts_with("You:")),
        "the good one sent"
    );
    assert!(
        !state
            .chat("b")
            .is_some_and(|chat| chat.preview.starts_with("You:")),
        "the refused one sent nothing"
    );
    assert!(!state.forward.open, "a partial success closes the picker");
}

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, root_view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.set_tab_visits_controls(true);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn click_key(rt: &mut Runtime<AppState>, key: &str) {
    let (rect, _) = rt.presented(key).expect("the control is drawn");
    let (x, y) = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn pointer_checks_two_rows_and_send_to_two_forwards_both() {
    let mut state = AppState::fixture();
    let source = source(&state);
    picker_for(&mut state, &source.id);
    let mut rt = runtime(state);
    let rows: Vec<String> = rt
        .state
        .forward_rows()
        .iter()
        .filter(|row| row.enabled() && row.chat_id != rt.state.selected)
        .take(2)
        .map(|row| row.chat_id.clone())
        .collect();
    assert_eq!(rows.len(), 2);

    click_key(&mut rt, ForwardCheckKey::new(&rows[0]).as_str());
    click_key(&mut rt, ForwardCheckKey::new(&rows[1]).as_str());
    assert_eq!(
        rt.state.forward.checked, rows,
        "the check boxes checked both"
    );

    click_key(&mut rt, ForwardSendKey::raw().as_str());
    assert!(!rt.state.forward.open, "Send to 2 closed the picker");
    for id in &rows {
        assert!(
            rt.state
                .chat(id)
                .is_some_and(|chat| chat.preview.starts_with("You:")),
            "{id} received its copy"
        );
    }
}

#[test]
fn space_on_a_focused_row_checks_it_and_ctrl_enter_sends_the_set() {
    let mut state = AppState::fixture();
    let source = source(&state);
    picker_for(&mut state, &source.id);
    let mut rt = runtime(state);
    let rows: Vec<String> = rt
        .state
        .forward_rows()
        .iter()
        .filter(|row| row.enabled() && row.chat_id != rt.state.selected)
        .take(2)
        .map(|row| row.chat_id.clone())
        .collect();
    assert_eq!(rows.len(), 2);

    // Tab from the search field to a row, Space checks it (the row's own key),
    // then Tab to the next row.
    for id in &rows {
        rt.update(|_, tx| tx.focus(ForwardRowKey::new(id).as_str(), true));
        rt.frame(1.0 / 60.0);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }
    assert_eq!(rt.state.forward.checked, rows, "Space checked both rows");

    // Ctrl+Enter anywhere in the picker sends the checked set.
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!rt.state.forward.open, "Ctrl+Enter sent the batch");
    for id in &rows {
        assert!(
            rt.state
                .chat(id)
                .is_some_and(|chat| chat.preview.starts_with("You:")),
            "{id} received its copy"
        );
    }
}
