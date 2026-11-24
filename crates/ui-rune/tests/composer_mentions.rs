#![cfg(not(feature = "live"))]

//! The `@` mention gate: the picker belongs to the composer, and a pick becomes
//! one atomic token.
//!
//! These drive Rune's own `Runtime` over the mock fixture room (whose
//! `member_names` are the backend's member list), and assert:
//!
//! * `@` plus letters filters members by display name and localpart without
//!   touching the draft;
//! * Up/Down/Tab/Enter/Escape and a mouse click pick a row;
//! * the inserted mention is one `Mark::Pill`, so one Backspace removes the
//!   whole token, and the body carries the display name;
//! * Enter on an open picker accepts instead of sending, and the send that
//!   follows reaches the mock with the mention in it.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{ComposerKey, MentionKey, MentionRowKey};
use booplet_rune::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime() -> Runtime<AppState> {
    let state = AppState::fixture();
    let mut rt = Runtime::new(state, view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn key(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    key(rt, Key::Text(text.to_string()));
}

fn update(rt: &mut Runtime<AppState>, msg: AppMsg) {
    rt.update(|s, tx| s.update(msg, tx));
    rt.frame(1.0 / 60.0);
}

/// Select the first mock group with at least two named members, so the picker
/// has real rows.
fn group_runtime() -> (Runtime<AppState>, String) {
    let mut rt = runtime();
    let id = rt
        .state
        .chats
        .iter()
        .find(|chat| chat.member_names.len() >= 2)
        .map(|chat| chat.id.clone())
        .expect("the mock fixture has a named group");
    update(&mut rt, AppMsg::Select(id.clone()));
    (rt, id)
}

fn pills(rt: &Runtime<AppState>) -> Vec<(std::ops::Range<usize>, String)> {
    rt.state
        .composer
        .pills()
        .map(|(range, id)| (range, id.to_owned()))
        .collect()
}

#[test]
fn at_plus_letters_filters_members_and_never_reaches_the_draft() {
    let (mut rt, id) = group_runtime();
    let first = rt
        .state
        .chats
        .iter()
        .find(|chat| chat.id == id)
        .and_then(|chat| chat.member_names.first())
        .cloned()
        .expect("a member name");
    let query = first
        .split_whitespace()
        .next()
        .expect("a first name")
        .to_lowercase();

    type_text(&mut rt, "@");
    assert!(rt.state.mention.open, "`@` opens the member picker");
    assert!(
        rt.presented(MentionKey::raw().as_str()).is_some(),
        "the popup is mounted"
    );
    let all = rt.state.mention.results.len();
    assert!(all >= 2, "the roster is offered: {all}");

    type_text(&mut rt, &query);
    assert_eq!(rt.state.mention.query, query);
    assert_eq!(
        rt.state.composer.text,
        format!("@{query}"),
        "typing filters the picker, it is also in the draft"
    );
    assert_eq!(
        rt.state.mention.results.first().map(|m| m.name.as_str()),
        Some(first.as_str()),
        "the display name ranks first"
    );
    assert!(
        rt.state
            .mention
            .results
            .iter()
            .all(|m| m.name.to_lowercase().contains(&query)
                || m.localpart().to_lowercase().contains(&query)),
        "every row matches the query"
    );
    assert!(rt.state.composer.focused, "the composer keeps focus");
}

#[test]
fn the_localpart_also_finds_the_member() {
    let (mut rt, id) = group_runtime();
    let member = rt
        .state
        .chats
        .iter()
        .find(|chat| chat.id == id)
        .and_then(|chat| chat.member_names.get(1))
        .cloned()
        .expect("a second member");
    let backend_member = rt
        .state
        .members
        .iter()
        .find(|m| m.name == member)
        .cloned()
        .expect("the member list holds the chat's names");

    type_text(&mut rt, "@");
    type_text(&mut rt, backend_member.localpart());
    assert!(
        rt.state
            .mention
            .results
            .iter()
            .any(|m| m.user_id == backend_member.user_id),
        "@{} did not find {}",
        backend_member.localpart(),
        backend_member.name
    );
}

#[test]
fn arrows_tab_escape_and_a_click_pick_the_highlighted_row() {
    let (mut rt, _) = group_runtime();
    type_text(&mut rt, "@");
    assert!(rt.state.mention.open);
    let first = rt.state.mention.results[0].name.clone();

    key(&mut rt, Key::Down);
    assert_eq!(rt.state.mention.active, 1);
    key(&mut rt, Key::Up);
    assert_eq!(rt.state.mention.active, 0);
    key(&mut rt, Key::Escape);
    assert!(!rt.state.mention.open, "Escape closes the picker only");
    assert_eq!(rt.state.composer.text, "@", "the draft is untouched");

    // Reopen and accept with Tab: the token becomes the highlighted member.
    key(&mut rt, Key::Backspace);
    type_text(&mut rt, "@");
    key(&mut rt, Key::Tab);
    assert!(!rt.state.mention.open);
    assert_eq!(
        rt.state.composer.text,
        format!("{first} "),
        "Tab inserts the member's display name and one space"
    );
    assert!(
        !rt.state.composer.text.contains('@'),
        "the `@query` token is gone, not left behind"
    );
    let picked = pills(&rt);
    assert_eq!(picked.len(), 1);
    assert!(picked[0].1.starts_with('@'), "the pill carries a user id");
    assert_eq!(&rt.state.composer.text[picked[0].0.clone()], first);

    // A click on a row picks that row.
    let mut fresh = runtime();
    let id = fresh
        .state
        .chats
        .iter()
        .find(|chat| chat.member_names.len() >= 2)
        .map(|chat| chat.id.clone())
        .expect("group");
    update(&mut fresh, AppMsg::Select(id));
    type_text(&mut fresh, "@");
    let wanted = fresh.state.mention.results[1].name.clone();
    let row = rect(&fresh, MentionRowKey::new("1").as_str());
    let (x, y) = (row[0] + row[2] * 0.5, row[1] + row[3] * 0.5);
    fresh.pointer_move(x, y);
    fresh.frame(1.0 / 60.0);
    fresh.pointer_down(x, y);
    fresh.frame(1.0 / 60.0);
    fresh.pointer_up(x, y);
    fresh.frame(1.0 / 60.0);
    assert_eq!(fresh.state.composer.text, format!("{wanted} "));
    assert_eq!(pills(&fresh).len(), 1);
}

fn rect(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
    rt.presented(key)
        .map(|p| p.0)
        .unwrap_or_else(|| panic!("no element keyed {key}"))
}

#[test]
fn a_mention_is_one_token_and_backspace_removes_it_whole() {
    let (mut rt, _) = group_runtime();
    type_text(&mut rt, "hi ");
    type_text(&mut rt, "@");
    key(&mut rt, Key::Enter);
    assert_eq!(pills(&rt).len(), 1, "Enter inserted one pill");
    assert!(rt.state.composer.text.ends_with(' '));
    let before = rt.state.composer.text.clone();

    // The first Backspace removes the separating space, the second the pill.
    key(&mut rt, Key::Backspace);
    assert_eq!(rt.state.composer.text, before.trim_end());
    assert_eq!(pills(&rt).len(), 1, "the token survives deleting the space");
    key(&mut rt, Key::Backspace);
    assert_eq!(
        rt.state.composer.text, "hi ",
        "one Backspace removes the whole mention token"
    );
    assert!(pills(&rt).is_empty());
    assert_ne!(before, rt.state.composer.text);
}

#[test]
fn enter_accepts_the_mention_and_the_next_enter_sends_it() {
    let (mut rt, _) = group_runtime();
    let before = rt.state.timeline.len();
    type_text(&mut rt, "@");
    key(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.timeline.len(),
        before,
        "Enter accepted the mention instead of sending"
    );
    assert_eq!(pills(&rt).len(), 1);
    let mention = rt.state.members[0].name.clone();

    type_text(&mut rt, "hello");
    key(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.timeline.last().map(|m| m.body.as_str()),
        Some(format!("{mention} hello").as_str()),
        "the sent body carries the display name in the token's place"
    );
    assert_eq!(rt.state.composer.text, "");
    assert!(rt.state.composer.pills().next().is_none());
}

#[test]
fn a_mention_popup_hugs_the_caret_and_the_draft_keeps_focus() {
    let mut rt = runtime();
    let id = rt
        .state
        .chats
        .iter()
        .find(|chat| chat.member_names.len() >= 2)
        .map(|chat| chat.id.clone())
        .expect("group");
    update(&mut rt, AppMsg::Select(id));
    type_text(&mut rt, "say @");
    assert!(rt.state.mention.open);
    assert!(rt.presented(MentionKey::raw().as_str()).is_some());
    assert!(
        rt.presented(ComposerKey::raw().as_str()).is_some(),
        "the composer stays on screen"
    );
    assert!(rt.state.composer.focused, "the picker never takes focus");
}

/// Editing a row that carries a mention re-seeds the pill: an edit that leaves
/// the token alone keeps it a mention instead of sending the bare display name.
#[test]
fn entering_edit_mode_restores_the_rows_mention_pill() {
    use booplet_ui_model::model::{Mention, Msg};

    let mut rt = runtime();
    let mut msg = Msg::new("$edit-me", "You", "Hi Alice, ping", true, 0);
    msg.mentions = vec![Mention {
        start: 3,
        end: 8,
        user_id: "@alice:example.org".into(),
        mine: false,
    }];
    let id = msg.id.clone();
    rt.update(|s, tx| {
        s.timeline = vec![msg];
        s.update(AppMsg::EditMessage(id), tx);
    });
    rt.frame(1.0 / 60.0);

    assert!(rt.state.mode.is_some(), "the composer enters edit mode");
    assert_eq!(rt.state.composer.text, "Hi Alice, ping");
    assert_eq!(
        pills(&rt),
        vec![(3..8, "@alice:example.org".to_string())],
        "the existing mention is a pill again"
    );
}
