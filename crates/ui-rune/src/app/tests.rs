
use super::*;

fn tx() -> Tx {
    Tx::default()
}

#[test]
fn breakpoint_is_the_sum_of_the_minimums() {
    assert_eq!(SIDEBAR_MIN, 320.0, "the sidebar alone: the rail is gone");
    assert_eq!(WIDE_AT, 700.0);
    assert!(WIDE_AT >= SIDEBAR_MIN + CHAT_MIN);
}

#[test]
fn selecting_by_id_keeps_drafts_and_marks_read() {
    let mut state = AppState::fixture();
    let first = state.selected.clone();
    let second = state.chats[1].id.clone();
    state.composer.text = "unsent".into();
    state.update(AppMsg::Select(second.clone()), &mut tx());
    assert_eq!(state.selected, second);
    assert!(state.composer.text.is_empty());
    assert_eq!(state.chat(&second).map(|c| c.unread), Some(0));
    state.update(AppMsg::Select(first), &mut tx());
    assert_eq!(state.composer.text, "unsent");
}

#[test]
fn warm_start_fills_the_deferred_photos_once() {
    // Batch S: the binary's deferred constructor starts without photos
    // (frame 0 draws a placeholder tile); `on_ready` fills them. A second
    // window creation must not rebuild them.
    let mut state = AppState::fixture();
    state.photos.clear();
    let mut tx = Tx::default();
    state.warm_start(&mut tx);
    assert_eq!(state.photos.len(), 3, "the three mock photos");
    let first = state.photos[0].size();
    assert!(first.0 > 0 && first.1 > 0);
    state.warm_start(&mut tx);
    assert_eq!(state.photos.len(), 3);
    assert_eq!(state.photos[0].size(), first, "the fill is idempotent");
}

#[test]
fn a_missing_id_does_not_switch_or_panic() {
    let mut state = AppState::fixture();
    let before = state.selected.clone();
    state.update(AppMsg::Select("nope".into()), &mut tx());
    assert_eq!(state.selected, before);
}

#[test]
fn sending_requires_a_body_and_appends_a_local_echo() {
    let mut state = AppState::fixture();
    let before = state.timeline.len();
    state.update(AppMsg::Send, &mut tx());
    assert_eq!(state.timeline.len(), before);
    state.composer.text = "hello".into();
    state.update(AppMsg::Send, &mut tx());
    assert!(state.composer.text.is_empty());
    assert_eq!(
        state.timeline.last().map(|m| m.body.as_str()),
        Some("hello")
    );
    assert!(
        state
            .timeline
            .iter()
            .all(|m| m.id != crate::unread_divider::MARKER_ID),
        "sending clears the visit's new-messages divider"
    );
}

#[test]
fn a_sent_message_does_not_come_back_as_a_draft() {
    // booplet-5gs: send cleared the live composer but left the per-chat
    // draft map alone, so re-entering the chat restored the sent text.
    let mut state = AppState::fixture();
    let first = state.selected.clone();
    let second = state.chats[1].id.clone();
    let mut tx = tx();
    state.composer.text = "see you at six".into();
    state.update(AppMsg::DraftChanged, &mut tx);
    assert_eq!(state.draft_text(&first).as_deref(), Some("see you at six"));

    state.update(AppMsg::Send, &mut tx);
    assert!(state.composer.text.is_empty(), "send clears the composer");
    assert_eq!(
        state.draft_text(&first),
        None,
        "send also clears the stored draft"
    );

    state.update(AppMsg::Select(second), &mut tx);
    state.update(AppMsg::Select(first.clone()), &mut tx);
    assert!(
        state.composer.text.is_empty(),
        "re-entering the chat must not restore the sent text"
    );
    assert_eq!(state.draft_text(&first), None);
    assert_eq!(
        state.chat(&first).map(|c| c.draft),
        Some(false),
        "the inbox row is not a draft row after the send"
    );
}

#[test]
fn action_msgs_are_clamped() {
    let mut state = AppState::fixture();
    state.update(AppMsg::SwitcherMove(-5), &mut tx());
    assert_eq!(state.switcher_active, 0);
    let n = state.matches().len();
    state.update(AppMsg::SwitcherMove(99), &mut tx());
    assert!(state.switcher_active < n.max(1));
}

#[test]
fn the_stream_lands_in_the_inbox() {
    let mut state = AppState::fixture();
    state.update(AppMsg::StreamTick, &mut tx());
    state.update(AppMsg::StreamTick, &mut tx());
    assert_eq!(state.stream_seq, 2);
    assert!(state.chats.iter().any(|c| !c.preview.is_empty()));
}

#[test]
fn filtering_switches_to_a_visible_chat() {
    let mut state = AppState::fixture();
    let non_pinned = state.chats.iter().find(|c| !c.pinned).map(|c| c.id.clone());
    let Some(non_pinned) = non_pinned else { return };
    state.update(AppMsg::Select(non_pinned), &mut tx());
    state.update(AppMsg::Filter(InboxFilter::Pinned), &mut tx());
    assert!(state.selected_chat().map(|c| c.pinned).unwrap_or(false));
}

#[test]
fn read_only_live_semantics_default_to_no_sending() {
    struct ReadOnly;
    impl Backend for ReadOnly {
        fn label(&self) -> &str {
            "test"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn chats(&self) -> Vec<Chat> {
            Vec::new()
        }
        fn open_chat(&self, _: &str) -> Vec<Msg> {
            Vec::new()
        }
    }
    let state = AppState::with_backend_for_test(Rc::new(ReadOnly), None);
    assert!(
        !state.can_compose(),
        "a live backend must not send by default"
    );
    assert!(
        !state.can_react(),
        "a live backend with no outgoing path may not send a reaction, \
             even in a live-write build"
    );
    // A test must never resolve (or create) `ui-state.json` in the real
    // data dir. This constructor took the binary path once, and a goldens
    // run moved the developer's `~/.local/share/beeper-lite` to
    // `~/.local/share/booplet` as a side effect.
    assert!(state.ui_state.is_none(), "tests get no UI-state store");
}

#[test]
fn a_test_harness_never_resolves_the_real_ui_state_file() {
    // `cfg!(test)` keeps the unit-test build away from the developer's
    // `ui-state.json` even if a future test calls a binary constructor.
    assert_eq!(ui_state_path(), None);
    assert!(AppState::fixture().ui_state.is_none());
}
