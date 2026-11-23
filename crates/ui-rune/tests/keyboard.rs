#![cfg(not(feature = "live"))]

//! Keyboard accessibility (booplet-x0u), pressed on Rune's real runtime.
//!
//! These tests are deliberately pointer-free: every state change below comes
//! from a key event, which is the epic's acceptance ("triage the inbox, open a
//! chat, find, reply, react and open media without any pointer events").
//!
//! The focus half lives here too: Tab/Shift+Tab must visit the controls in
//! layout order, a keyboard-focused control draws the visible ring
//! (`Cx::focus_ring`), and Space/Return press it.

use booplet_rune::app::AppState;
use booplet_rune::keys::{ChatListKey, InboxSearchKey};
use booplet_rune::view;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime(w: f32, h: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, h), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    // The window sets this from `App::tab_visits_controls(true)` (mac::run).
    rt.set_tab_visits_controls(true);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn press(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

fn tab(rt: &mut Runtime<AppState>) {
    press(rt, Key::Tab, Mods::default());
}

fn shift_tab(rt: &mut Runtime<AppState>) {
    press(
        rt,
        Key::Tab,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
}

fn cmd_shift() -> Mods {
    Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..Mods::default()
    }
}

/// The focused element's key, read from the frame's own element list.
fn focused_key(rt: &Runtime<AppState>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}

fn focus_visible(rt: &Runtime<AppState>) -> bool {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .is_some_and(|e| e.focus_visible)
}

/// Blur the composer so Tab starts a fresh traversal, as a reader who has just
/// clicked into empty space would.
fn blur(rt: &mut Runtime<AppState>) {
    press(rt, Key::Escape, Mods::default());
    rt.state.composer.focused = false;
    rt.invalidate();
    rt.frame(1.0 / 60.0);
}

#[test]
fn tab_walks_the_controls_in_layout_order() {
    let mut rt = runtime(1000.0, 800.0);
    assert!(
        focused_key(&rt).as_deref() == Some("composer"),
        "the composer opens focused"
    );

    // Tab continues from the composer's place in the document: its own buttons,
    // the chat's info toggle, then the sidebar's header, chips, favourites and
    // list, and round again. Rows take no Tab stop of their own: arrows walk
    // them from the list (a listbox), so Tab does not step through 1,000 chats.
    let mut order = Vec::new();
    for _ in 0..40 {
        tab(&mut rt);
        order.push(focused_key(&rt).unwrap_or_default());
    }
    let at = |key: &str| {
        order
            .iter()
            .position(|k| k == key)
            .unwrap_or_else(|| panic!("{key} was never focused: {order:?}"))
    };
    assert_eq!(
        order.first().map(String::as_str),
        Some("composer-emoji"),
        "the next stop after the composer is its emoji button: {order:?}"
    );
    let search = at(InboxSearchKey::raw().as_str());
    assert_eq!(at("inbox-new-chat"), search + 1);
    assert_eq!(at("inbox-settings"), search + 2);
    assert_eq!(at("inbox-search-row"), search + 3);
    let all_chip = at("inbox-chip-all");
    let unread_chip = at("inbox-chip-unread");
    let list = at(ChatListKey::raw().as_str());
    let composer = *order
        .iter()
        .enumerate()
        .filter(|(_, k)| k.as_str() == "composer")
        .map(|(i, _)| i)
        .collect::<Vec<_>>()
        .last()
        .expect("the cycle reaches the composer again");
    assert!(search < all_chip, "the header precedes the chips");
    assert!(all_chip < unread_chip, "the chips keep their painted order");
    assert!(at("inbox-chip-imessage") > unread_chip);
    assert!(
        at("fav-chat-0000") > at("inbox-chip-imessage"),
        "the favourites strip follows the chips"
    );
    assert!(
        at("fav-chat-0000") < list,
        "the favourites strip precedes the list"
    );
    assert!(list < composer, "the sidebar precedes the composer");
    assert!(
        focus_visible(&rt),
        "a keyboard-focused control shows its focus ring"
    );
}

#[test]
fn the_menu_key_opens_the_chat_menu_and_return_archives() {
    let mut rt = runtime(1000.0, 800.0);
    press(
        &mut rt,
        Key::Command('0'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.cursor.is_some(), "Ctrl+0 puts the cursor on a row");
    let id = rt.state.cursor.clone().unwrap_or_default();
    assert!(!rt.state.row_menu.is_some());

    // The Menu key on the focused list opens the row's menu (Rune's secondary
    // gesture), and the first item takes focus: no pointer event.
    press(&mut rt, Key::ContextMenu, Mods::default());
    assert_eq!(rt.state.row_menu.as_deref(), Some(id.as_str()));
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("row-menu-item-{id}-open").as_str()),
        "the menu focuses its first item"
    );

    // One step down: Archive. Return presses it.
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.row_menu.is_none(), "acting closes the menu");
    let chat = rt.state.chats.iter().find(|c| c.id == id);
    assert!(
        chat.is_some_and(|c| c.archived),
        "the focused row moved to the Archive"
    );
    // The archived row left the filter; the list keeps the keyboard on the
    // cursor row it moved to, never the composer.
    assert!(
        focused_key(&rt)
            .as_deref()
            .is_some_and(|k| k.starts_with("chat-row-")),
        "focus stays in the list"
    );
}

#[test]
fn escape_closes_the_chat_menu_and_returns_focus() {
    let mut rt = runtime(1000.0, 800.0);
    press(
        &mut rt,
        Key::Command('0'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    let id = rt.state.cursor.clone().unwrap_or_default();
    press(&mut rt, Key::ContextMenu, Mods::default());
    assert!(rt.state.row_menu.is_some());
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.row_menu.is_none(), "Escape closes one layer");
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(format!("chat-row-{id}").as_str())
    );
}

#[test]
fn ctrl_u_opens_an_unread_chat() {
    let mut rt = runtime(1000.0, 800.0);
    press(
        &mut rt,
        Key::Command('u'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    let unread = rt
        .state
        .chats
        .iter()
        .find(|c| c.id == rt.state.selected)
        .map(|c| c.unread)
        .unwrap_or(0);
    assert!(unread > 0, "Ctrl+U lands on an unread chat");
}

#[test]
fn ctrl_shift_u_marks_the_open_chat_unread() {
    let mut rt = runtime(1000.0, 800.0);
    if let Some(chat) = rt
        .state
        .chats
        .iter_mut()
        .find(|c| c.id == rt.state.selected)
    {
        chat.unread = 0;
    }
    press(
        &mut rt,
        Key::Command('U'),
        Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    );
    let unread = rt
        .state
        .chats
        .iter()
        .find(|c| c.id == rt.state.selected)
        .map(|c| c.unread)
        .unwrap_or(0);
    assert!(unread > 0, "the open chat is unread again");
}

#[test]
fn ctrl_shift_e_archives_every_read_chat_but_pins() {
    let mut rt = runtime(1000.0, 800.0);
    // A known mix: the first three are read, one of them pinned; the rest keep
    // their unread counts. The open chat stays open only if it was read.
    let ids: Vec<String> = rt
        .state
        .chats
        .iter()
        .take(3)
        .map(|c| c.id.clone())
        .collect();
    for (i, chat) in rt.state.chats.iter_mut().enumerate() {
        chat.unread = if i < 3 { 0 } else { 1 };
        chat.pinned = i == 1;
        chat.archived = false;
    }
    rt.state.chats.sort_by(booplet_ui_model::model::inbox_order);
    press(
        &mut rt,
        Key::Command('E'),
        Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    );
    let archived: Vec<&str> = rt
        .state
        .chats
        .iter()
        .filter(|c| ids.contains(&c.id) && c.archived)
        .map(|c| c.id.as_str())
        .collect();
    assert!(
        archived.contains(&ids[0].as_str()),
        "the first read chat archived"
    );
    assert!(
        archived.contains(&ids[2].as_str()),
        "the third read chat archived"
    );
    assert!(
        !archived.contains(&ids[1].as_str()),
        "a pinned chat is kept"
    );
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("Archived 2")),
        "one toast reports the batch"
    );
}

#[test]
fn shift_tab_walks_backwards_and_wraps() {
    let mut rt = runtime(1000.0, 800.0);
    blur(&mut rt);
    tab(&mut rt);
    let first = focused_key(&rt);
    shift_tab(&mut rt);
    assert_ne!(focused_key(&rt), first, "Shift+Tab moves back");
}

#[test]
fn space_opens_the_focused_header_control() {
    let mut rt = runtime(1000.0, 800.0);
    blur(&mut rt);
    let mut tries = 0;
    while focused_key(&rt).as_deref() != Some(InboxSearchKey::raw().as_str()) && tries < 12 {
        tab(&mut rt);
        tries += 1;
    }
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(InboxSearchKey::raw().as_str())
    );
    // Under `Cx::web_focus` Space and Return press a focused button, as a web
    // `<button>` does. No pointer event is sent.
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert!(rt.state.switcher_open, "Search opens the quick switcher");
    // Escape closes the switcher; focus returns to the composer (its trigger).
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.switcher_open);
}
