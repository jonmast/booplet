#![cfg(not(feature = "live"))]

//! booplet-k6o — the new-chat dialog on the real Rune runtime.
//!
//! The pure state has its own unit tests (`new_chat::tests`); these are the
//! in-process checks the package is accepted on: the `+` button mounts the
//! dialog, typing filters the bridge contacts, the arrows move the highlight,
//! Enter opens an existing DM (and creates no row for it), Escape closes one
//! layer and returns focus to the composer, and a read-only backend shows the
//! contact but refuses the create with a reason.

use booplet_rune::keys::{NewChatCardKey, NewChatInputKey, NewChatKey, NewChatNetworkKey};
use booplet_rune::new_chat::NewChatMsg;
use booplet_rune::view;
use booplet_rune::{AppMsg, AppState};
use booplet_ui_model::backend::Backend;
use booplet_ui_model::mock::MockBackend;
use booplet_ui_model::model::Network;
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit, Tx};
use std::rc::Rc;

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (1200.0, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn key(rt: &mut Runtime<AppState>, k: Key) {
    rt.key(KeyEvent {
        key: k,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    rt.state.new_chat.query = TextEdit::new(text);
    rt.state.new_chat.query.focused = true;
    let mut tx = Tx::default();
    rt.state
        .update(AppMsg::NewChat(NewChatMsg::Changed), &mut tx);
    rt.frame(1.0 / 60.0);
}

fn texts(rt: &Runtime<AppState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.text).collect()
}

fn present(rt: &Runtime<AppState>, key: &str) -> bool {
    rt.presented(key).is_some()
}

#[test]
fn the_plus_button_opens_the_dialog_and_escape_returns_to_the_composer() {
    let mut rt = runtime(AppState::with_mock(12));
    let plus = booplet_rune::keys::InboxNewChatKey::raw()
        .as_str()
        .to_owned();
    let r = rt.presented(&plus).expect("the + button").0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    assert!(rt.state.new_chat.open, "the + opened the dialog");
    assert!(present(&rt, NewChatKey::raw().as_str()));
    assert!(present(&rt, NewChatCardKey::raw().as_str()));
    assert!(present(&rt, NewChatInputKey::raw().as_str()));
    assert!(!rt.state.composer.focused, "the dialog owns the keyboard");
    // Every network with a set-up mock account has a chip.
    for network in Network::ALL {
        let key = NewChatNetworkKey::new(network.id()).to_string();
        assert!(present(&rt, &key), "network chip {key} missing");
    }
    assert!(
        texts(&rt).iter().any(|t| t.contains("contacts")),
        "the footer counts the bridge's contacts"
    );

    key(&mut rt, Key::Escape);
    assert!(!rt.state.new_chat.open, "Escape closes the layer");
    assert!(rt.state.composer.focused, "focus returns to the composer");
    // The overlay fades out over a few frames before it unmounts.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!present(&rt, NewChatKey::raw().as_str()));
}

#[test]
fn typing_filters_the_bridge_contacts_and_arrows_move_the_highlight() {
    let mut rt = runtime(AppState::with_mock(12));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);

    let all = rt.state.new_chat.rows().len();
    assert!(all > 2, "the mock has contacts, got {all}");

    // A name fragment narrows the list to matches.
    let first_name = rt
        .state
        .new_chat
        .rows()
        .first()
        .and_then(|r| r.contact().map(|c| c.name.clone()))
        .expect("a contact");
    type_text(&mut rt, &first_name[..first_name.len().min(4)]);
    let filtered = rt.state.new_chat.rows();
    assert!(!filtered.is_empty());
    assert!(filtered.len() <= all, "filtering never grows the list");
    assert!(filtered.iter().all(|r| {
        match r.contact() {
            Some(c) => c
                .name
                .to_lowercase()
                .contains(&first_name[..first_name.len().min(4)].to_lowercase()),
            None => true,
        }
    }));

    // ↓ moves the highlight (after the filter, from the top).
    let before = rt.state.new_chat.active;
    key(&mut rt, Key::Down);
    assert_eq!(
        rt.state.new_chat.active,
        (before + 1).min(filtered.len() - 1)
    );
    key(&mut rt, Key::Up);
    assert_eq!(rt.state.new_chat.active, before);
}

#[test]
fn enter_opens_an_existing_dm_without_creating_anything() {
    let mut rt = runtime(AppState::with_mock(12));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);

    let rows = rt.state.new_chat.rows();
    let (at, contact) = rows
        .iter()
        .enumerate()
        .find_map(|(i, r)| {
            r.contact()
                .filter(|c| c.existing_dm().is_some())
                .map(|c| (i, c.clone()))
        })
        .expect("the mock's DMs are contacts");
    let chat_id = contact.existing_dm().expect("dm").to_owned();
    rt.state.new_chat.active = at;
    let before = rt.state.chats.len();

    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected, chat_id, "the existing room is open");
    assert_eq!(rt.state.chats.len(), before, "no row was invented");
    assert!(!rt.state.new_chat.open);
    assert!(rt.state.composer.focused);
}

#[test]
fn a_read_only_backend_shows_the_contact_but_refuses_the_create() {
    let backend: Rc<dyn Backend> = Rc::new(MockBackend::read_only());
    let mut rt = runtime(AppState::with_backend_for_test(backend, None));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);

    assert!(
        !rt.state.can_start_chat(),
        "a read-only backend may not create"
    );
    let rows = rt.state.new_chat.rows();
    assert!(!rows.is_empty(), "contacts are still listed");
    let at = rows
        .iter()
        .position(|r| r.contact().is_some_and(|c| c.existing_dm().is_none()))
        .expect("a contact without a DM");
    rt.state.new_chat.active = at;
    let before = rt.state.chats.len();

    let mut tx = Tx::default();
    rt.state
        .update(AppMsg::NewChat(NewChatMsg::Accept), &mut tx);
    assert!(rt.state.new_chat.open, "the dialog stays up");
    assert_eq!(rt.state.chats.len(), before, "nothing was created");
    assert!(
        rt.state
            .new_chat
            .note()
            .is_some_and(|n| n.contains("read-only")),
        "the reason is shown, got {:?}",
        rt.state.new_chat.note()
    );
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).iter().any(|t| t.contains("read-only")),
        "the reason is drawn under the list"
    );
}

#[test]
fn the_network_chip_switches_the_contact_book() {
    let mut rt = runtime(AppState::with_mock(12));
    let mut tx = Tx::default();
    rt.state.update(AppMsg::NewChat(NewChatMsg::Open), &mut tx);
    rt.frame(1.0 / 60.0);
    let first = rt.state.new_chat.network.expect("a network");

    let other = Network::ALL
        .into_iter()
        .find(|n| {
            *n != first
                && rt.state.accounts.iter().any(|a| {
                    a.network == *n
                        && a.state != booplet_ui_model::model::AccountState::Unconfigured
                })
        })
        .expect("a second network");
    let key = NewChatNetworkKey::new(other.id()).to_string();
    let r = rt.presented(&key).expect("the chip").0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.new_chat.network, Some(other));
    assert!(
        rt.state
            .new_chat
            .book
            .as_ref()
            .is_some_and(|b| b.contacts.iter().any(|c| c.network == other)),
        "the book switched with the chip"
    );
}
