#![cfg(not(feature = "live"))]

//! booplet-rog: tooltips for icon-only action controls.
//!
//! The primitive is Rune's `El::help` (delay, placement, clamp, dismissal and
//! idle scheduling), wrapped by [`booplet_rune::tooltip::Tip`] so the tooltip and
//! the accessible name are one string. These tests drive the real runtime: the
//! pointer rests on a control, the clock steps, and `Runtime::help_tooltip`
//! reports what a user would see. No screenshots and no sleeping.

use booplet_rune::app::AppState;
use booplet_rune::inbox_row::RowAction;
use booplet_rune::keys::{AttachButtonKey, ChatRowKey, InboxSettingsKey, RowActionKey};
use booplet_rune::view::view;
use booplet_ui_model::model::{Chat, Network};
use rune::{Env, Runtime};

fn runtime(state: AppState, size: (f32, f32)) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, size, Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn settle(rt: &mut Runtime<AppState>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 120.0);
    }
}

fn element(rt: &Runtime<AppState>, key: &str) -> Option<rune::ElementInfo> {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
}

fn rect(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
    rt.presented(key)
        .unwrap_or_else(|| panic!("{key} is not on screen"))
        .0
}

fn hover_key(rt: &mut Runtime<AppState>, key: &str) {
    let r = rect(rt, key);
    rt.pointer_move(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.frame(1.0 / 60.0);
}

/// Rest the pointer on `key` until Rune's hover delay has passed.
fn rest_until_tooltip(rt: &mut Runtime<AppState>, key: &str) -> (String, [f32; 4]) {
    hover_key(rt, key);
    rt.frame(rt.help_delay + 0.05);
    let (text, tip) = rt
        .help_tooltip()
        .unwrap_or_else(|| panic!("{key} shows a tooltip after the hover delay"));
    (text.to_owned(), tip)
}

fn mock_id(rt: &Runtime<AppState>, index: usize) -> String {
    rt.state
        .visible_ids()
        .get(index)
        .cloned()
        .unwrap_or_else(|| panic!("row {index} is above the fold"))
}

#[test]
fn row_action_labels_follow_the_chat_state() {
    let mut chat = Chat::empty("c1", "Chat", Network::Signal);
    assert_eq!(RowAction::Archive.label(&chat), "Archive");
    assert_eq!(RowAction::Pin.label(&chat), "Pin");
    assert_eq!(RowAction::Mute.label(&chat), "Mute");
    assert_eq!(RowAction::MarkUnread.label(&chat), "Mark unread");

    chat.archived = true;
    chat.pinned = true;
    chat.muted = true;
    assert_eq!(RowAction::Archive.label(&chat), "Move to Inbox");
    assert_eq!(RowAction::Pin.label(&chat), "Unpin");
    assert_eq!(RowAction::Mute.label(&chat), "Unmute");
    assert_eq!(RowAction::MarkUnread.label(&chat), "Mark unread");
}

#[test]
fn a_row_action_tooltip_waits_for_the_hover_delay_and_names_the_action() {
    let mut rt = runtime(AppState::with_mock(20), (1200.0, 900.0));
    settle(&mut rt, 6);
    let id = mock_id(&rt, 4);
    hover_key(&mut rt, ChatRowKey::new(&id).as_str());

    let key = RowActionKey::new(format!("{id}-pin"));
    let pin = element(&rt, key.as_str()).expect("the pin action is drawn on hover");
    assert_eq!(pin.label.as_deref(), Some("Pin"), "the accessible name");
    assert_eq!(
        pin.help.as_deref(),
        Some("Pin"),
        "the same string is the tooltip"
    );

    hover_key(&mut rt, key.as_str());
    assert!(
        rt.help_tooltip().is_none(),
        "no tooltip before the hover delay"
    );
    rt.frame(rt.help_delay + 0.05);
    let (text, tip) = rt
        .help_tooltip()
        .expect("the tooltip appears once the pointer has rested");
    assert_eq!(text, "Pin");

    // It hangs next to its control, not somewhere else on the screen.
    let c = rect(&rt, key.as_str());
    let below = tip[1] >= c[1] + c[3] - 0.5;
    let above = tip[1] + tip[3] <= c[1] + 0.5;
    assert!(below || above, "tooltip {tip:?} is next to action {c:?}");
}

#[test]
fn a_row_action_tooltip_follows_the_state_it_would_toggle() {
    let mut rt = runtime(AppState::with_mock(20), (1200.0, 900.0));
    settle(&mut rt, 6);
    let id = mock_id(&rt, 4);
    hover_key(&mut rt, ChatRowKey::new(&id).as_str());
    // Mute is the state that does not move the row, so the pill stays aimed at.
    let key = RowActionKey::new(format!("{id}-mute"));
    let (text, _) = rest_until_tooltip(&mut rt, key.as_str());
    assert_eq!(text, "Mute");

    rt.update(|s, tx| s.update(booplet_rune::AppMsg::Mute(id.clone()), tx));
    assert!(
        rt.state.chat(&id).map(|c| c.muted).unwrap_or(false),
        "the handler muted the row"
    );
    settle(&mut rt, 4);
    hover_key(&mut rt, ChatRowKey::new(&id).as_str());
    let muted = element(&rt, key.as_str()).expect("the mute action stays drawn");
    assert_eq!(muted.label.as_deref(), Some("Unmute"));
    assert_eq!(muted.help.as_deref(), Some("Unmute"));
    let (text, _) = rest_until_tooltip(&mut rt, key.as_str());
    assert_eq!(text, "Unmute", "the open tooltip follows the new state");
}

#[test]
fn leaving_or_pressing_hides_the_tooltip() {
    let mut rt = runtime(AppState::with_mock(20), (1200.0, 900.0));
    settle(&mut rt, 6);
    let id = mock_id(&rt, 4);
    let key = RowActionKey::new(format!("{id}-pin"));

    hover_key(&mut rt, ChatRowKey::new(&id).as_str());
    let _ = rest_until_tooltip(&mut rt, key.as_str());

    // Leaving the control hides it.
    rt.pointer_move(2.0, 2.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.help_tooltip().is_none(), "leaving hides the tooltip");

    // Show it again, then press the control: a press dismisses it.
    hover_key(&mut rt, ChatRowKey::new(&id).as_str());
    let _ = rest_until_tooltip(&mut rt, key.as_str());
    let c = rect(&rt, key.as_str());
    let (x, y) = (c[0] + c[2] / 2.0, c[1] + c[3] / 2.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.help_tooltip().is_none(), "a press hides the tooltip");
    rt.pointer_up(x, y);
}

#[test]
fn a_tooltip_is_clamped_inside_the_window_at_the_right_edge() {
    let (w, h) = (340.0, 700.0);
    let mut state = AppState::with_mock(20);
    // No chat open: at 340 pt the compact layout shows the inbox page, whose
    // header holds the rightmost icon controls.
    state.selected.clear();
    let mut rt = runtime(state, (w, h));
    settle(&mut rt, 6);
    // The inbox header's settings gear is the rightmost icon control.
    let (text, tip) = rest_until_tooltip(&mut rt, InboxSettingsKey::raw().as_str());
    assert_eq!(text, "Settings");
    assert!(tip[0] >= 0.0, "tooltip starts inside the window: {tip:?}");
    assert!(
        tip[0] + tip[2] <= w + 0.01,
        "tooltip ends inside the window: {tip:?}"
    );
    assert!(tip[1] >= 0.0 && tip[1] + tip[3] <= h + 0.01, "{tip:?}");
}

#[test]
fn a_long_disabled_tooltip_is_clamped_at_the_left_edge_and_names_the_reason() {
    let mut state = AppState::with_mock(0);
    let mut chat = Chat::empty("no-files", "No files", Network::WhatsApp);
    chat.caps.files.image.send = false;
    chat.caps.files.file.send = false;
    chat.caps.files.audio.send = false;
    state.selected = chat.id.clone();
    state.chats = vec![chat];
    state.timeline.clear();

    let (w, h) = (400.0, 700.0);
    let mut rt = runtime(state, (w, h));
    settle(&mut rt, 4);
    let (text, tip) = rest_until_tooltip(&mut rt, AttachButtonKey::raw().as_str());
    assert_eq!(
        text,
        "Attach a file — This chat does not accept attachments"
    );
    assert!(tip[0] >= 0.0, "tooltip starts inside the window: {tip:?}");
    assert!(
        tip[0] + tip[2] <= w + 0.01,
        "tooltip ends inside the window: {tip:?}"
    );
    assert!(tip[1] >= 0.0 && tip[1] + tip[3] <= h + 0.01, "{tip:?}");
}
