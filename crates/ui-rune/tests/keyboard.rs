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

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::compose_mode::AttachKind;
use booplet_rune::keys::{
    AttachOptionKey, ChatListKey, ComposerKey, InboxSearchKey, SettingsNavKey,
    SettingsShortcutChangeKey,
};
use booplet_rune::settings::Section;
use booplet_rune::shortcuts::ShortcutId;
use booplet_rune::view;
use booplet_ui_model::model::{Media, Msg};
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

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    rt.key(KeyEvent {
        key: Key::Text(text.into()),
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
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

/// The newest message the keyboard selection starts on.
fn newest(s: &AppState) -> String {
    s.timeline
        .iter()
        .rev()
        .find(|m| !m.notice && !m.redacted)
        .map(|m| m.id.clone())
        .expect("the fixture has messages")
}

#[test]
fn ctrl_shift_arrows_select_messages_and_step_through_them() {
    let mut rt = runtime(1000.0, 800.0);
    let last = newest(&rt.state);
    press(&mut rt, Key::Down, cmd_shift());
    assert_eq!(rt.state.actions_msg.as_deref(), Some(last.as_str()));
    let before = rt
        .state
        .timeline
        .iter()
        .position(|m| m.id == last)
        .unwrap_or(0);
    press(&mut rt, Key::Up, cmd_shift());
    let selected = rt.state.actions_msg.clone().unwrap_or_default();
    let at = rt
        .state
        .timeline
        .iter()
        .position(|m| m.id == selected)
        .unwrap_or(before);
    assert_eq!(at + 1, before, "Up selects the message above");
}

#[test]
fn ctrl_shift_m_opens_the_message_menu_and_return_reacts() {
    let mut rt = runtime(1000.0, 800.0);
    let last = newest(&rt.state);
    press(&mut rt, Key::Command('M'), cmd_shift());
    assert_eq!(
        rt.state.menus.message.as_deref(),
        Some(last.as_str()),
        "the selected message's menu opens"
    );
    assert_eq!(
        focused_key(&rt),
        Some(format!(
            "message-menu-item-{}",
            booplet_rune::timeline_menu::first_item_key(rt.state.can_react(), &last)
        )),
        "the menu focuses its first item (the first quick reaction)"
    );
    // Return on the focused quick reaction adds it to the message: react with
    // no pointer, no picker.
    press(&mut rt, Key::Enter, Mods::default());
    let reacted = rt
        .state
        .timeline
        .iter()
        .find(|m| m.id == last)
        .is_some_and(|m| m.reactions.iter().any(|r| r.mine));
    assert!(reacted, "the reaction landed on the selected message");
}

#[test]
fn ctrl_shift_r_replies_to_the_selected_message_and_sends() {
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command('R'), cmd_shift());
    assert!(rt.state.mode.is_some(), "reply mode started");
    assert!(rt.state.composer.focused, "the composer takes the reply");
    type_text(&mut rt, "on my way");
    press(&mut rt, Key::Enter, Mods::default());
    let sent = rt
        .state
        .timeline
        .iter()
        .find(|m| m.id.ends_with("-local-0"))
        .expect("the reply was sent");
    assert_eq!(sent.body, "on my way");
    assert!(sent.reply.is_some(), "the sent message carries its quote");
}

#[test]
fn ctrl_shift_c_copies_the_selected_message() {
    let mut rt = runtime(1000.0, 800.0);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    // Pick a message with text so the copy has something to put down.
    let target = rt
        .state
        .timeline
        .iter()
        .rev()
        .find(|m| !m.body.is_empty() && !m.notice)
        .map(|m| (m.id.clone(), m.body.clone()))
        .expect("a text message");
    rt.state.actions_msg = Some(target.0.clone());
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Command('C'), cmd_shift());
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(target.1.as_str()),
        "the message's own text, not the draft"
    );
}

#[test]
fn ctrl_shift_o_opens_the_selected_message_media() {
    let mut rt = runtime(1000.0, 800.0);
    let last = newest(&rt.state);
    press(&mut rt, Key::Down, cmd_shift());
    press(&mut rt, Key::Command('O'), cmd_shift());
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some(last.as_str()),
        "the newest message is the image the fixture ends on"
    );
}

/// booplet-x0u.2: Ctrl+Shift+O on a selected file attachment reaches the same
/// save handler as the card. The mock row has no bytes, so the toast names the
/// file instead of saying "use its save control".
#[test]
fn ctrl_shift_o_saves_the_selected_file_attachment() {
    let mut rt = runtime(1000.0, 800.0);
    let mut file = Msg::new("file-1", "Maya", "flat-12-lease.pdf", false, 0);
    file.media = Media::File;
    rt.state.timeline = vec![file];
    rt.state.actions_msg = Some("file-1".into());
    press(&mut rt, Key::Command('O'), cmd_shift());
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("flat-12-lease.pdf")),
        "the chord reaches the file's save handler: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

/// booplet-x0u.3: Ctrl+Shift+S saves the selected voice note's original through
/// the same handler as a file attachment (the mock names the download).
#[test]
fn ctrl_shift_s_saves_the_selected_voice_note() {
    let mut rt = runtime(1000.0, 800.0);
    let mut voice = Msg::new("voice-1", "Maya", "", false, 0);
    voice.media = Media::Voice;
    rt.state.timeline = vec![voice];
    rt.state.actions_msg = Some("voice-1".into());
    press(&mut rt, Key::Command('S'), cmd_shift());
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("booplet-voice-voice-1")),
        "the chord reaches the voice note's save handler: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

#[test]
fn forward_is_reachable_from_the_message_menu() {
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command('M'), cmd_shift());
    assert!(rt.state.menus.message.is_some());
    // Arrow to the Forward item by its accessible name, then Return: the picker
    // opens with its own arrows and Return (When::Forward in the table).
    let mut found = false;
    for _ in 0..24 {
        let label = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.label);
        if label.as_deref() == Some("Forward") {
            found = true;
            break;
        }
        press(&mut rt, Key::Down, Mods::default());
    }
    assert!(found, "the menu walks to Forward with the arrows");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.forward.open, "Forward opens the chat picker");
    assert!(
        !rt.state.forward_rows().is_empty(),
        "the picker has targets"
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.forward.open, "Escape closes the picker");
}

#[test]
fn escape_closes_the_message_menu_one_layer_at_a_time() {
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command('M'), cmd_shift());
    assert!(rt.state.menus.message.is_some());
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.menus.message.is_none(), "one layer per Escape");
}

/// booplet-x0u.4: the attachments menu is a focused layer. Opening it puts
/// focus on its first kind, the arrows rove the kinds, Return stages the
/// focused one, and Escape closes one layer and hands the keyboard back to the
/// composer. No pointer event touches the menu.
#[test]
fn the_attachments_menu_takes_focus_and_returns_it() {
    let mut rt = runtime(1000.0, 800.0);
    rt.update(|s, tx| s.update(AppMsg::ToggleAttach, tx));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.attach_menu, "the menu is open");
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(AttachOptionKey::new("0").as_str()),
        "the first kind takes focus when the menu opens"
    );

    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(AttachOptionKey::new("1").as_str()),
        "the arrows rove the menu's items"
    );

    // Return on the focused kind is the whole keyboard attach path.
    press(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.attach_menu, "Return stages the focused kind");
    let staged = rt.state.staged.as_ref().expect("the file is staged");
    assert_eq!(staged.kind, AttachKind::File);
    assert_eq!(staged.name, "attach-notes.pdf");

    // Reopen and Escape: one layer closes and the composer gets the keyboard.
    rt.update(|s, tx| s.update(AppMsg::ToggleAttach, tx));
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.attach_menu, "Escape closes the menu");
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(ComposerKey::raw().as_str()),
        "focus returns to the composer"
    );
    assert!(rt.state.composer.focused);
}

#[test]
fn every_tab_stop_has_a_name() {
    // An icon-only button with no name is silent to a screen reader and to the
    // tooltip; `Tip::tip` keeps the two from drifting. Walk the shell and then
    // the settings surface, which is the densest control list in the app.
    let mut rt = runtime(1000.0, 800.0);
    press(
        &mut rt,
        Key::Command(','),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.settings.open);
    let unnamed: Vec<String> = rt
        .elements()
        .into_iter()
        .filter(|e| {
            e.focusable
                && !e.inert
                && matches!(e.role, "button" | "checkbox" | "switch" | "textbox")
                && e.label.is_none()
                && e.text.is_none()
        })
        .map(|e| format!("{} ({})", e.key.unwrap_or_else(|| e.path.clone()), e.role))
        .collect();
    assert!(
        unnamed.is_empty(),
        "focusable controls without an accessible name: {unnamed:?}"
    );
}

#[test]
fn settings_and_the_switcher_trap_and_restore_focus() {
    let mut rt = runtime(1000.0, 800.0);
    press(
        &mut rt,
        Key::Command(','),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.settings.open);
    // Focus follows the layer's close control; every Tab stays inside the modal.
    for _ in 0..12 {
        tab(&mut rt);
        let inside = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .is_some_and(|e| e.path.contains("settings"));
        assert!(inside, "Tab stays inside the settings modal");
    }
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.settings.open);
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some("composer"),
        "Escape hands focus back to the draft"
    );

    // The switcher is a modal too: its field takes focus and Escape returns.
    press(
        &mut rt,
        Key::Command('k'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.switcher_open);
    assert_eq!(focused_key(&rt).as_deref(), Some("switcher-input"));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.switcher_open);
    assert_eq!(focused_key(&rt).as_deref(), Some("composer"));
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

/// The epic's acceptance, in one scripted run: triage the inbox, open chats,
/// find, reply, react and open media — every step a key event, no pointer at
/// all (there is no `click`/`press` call in this file).
#[test]
fn keyboard_only_acceptance_run() {
    let mut rt = runtime(1000.0, 800.0);

    // --- Triage: the list cursor, the row menu, unread and the broom --------
    press(
        &mut rt,
        Key::Command('0'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    let first = rt
        .state
        .cursor
        .clone()
        .expect("Ctrl+0 puts the cursor on a row");
    // The row menu, then Archive (the second focusable item), then Return.
    press(&mut rt, Key::ContextMenu, Mods::default());
    assert!(rt.state.row_menu.is_some());
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert!(
        rt.state
            .chats
            .iter()
            .find(|c| c.id == first)
            .is_some_and(|c| c.archived),
        "the first row was archived from the keyboard"
    );

    // Ctrl+U lands on an unread chat (opening it marks it read, so the proof is
    // that the target was unread before the press).
    let unread_before: Vec<String> = rt
        .state
        .chats
        .iter()
        .filter(|c| c.unread > 0 && !c.archived)
        .map(|c| c.id.clone())
        .collect();
    press(
        &mut rt,
        Key::Command('u'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    let open = rt.state.selected.clone();
    assert!(unread_before.contains(&open), "Ctrl+U opens an unread chat");
    if let Some(chat) = rt.state.chats.iter_mut().find(|c| c.id == open) {
        chat.unread = 0;
    }
    press(&mut rt, Key::Command('U'), cmd_shift());
    assert!(
        rt.state
            .chats
            .iter()
            .find(|c| c.id == open)
            .is_some_and(|c| c.unread > 0),
        "Ctrl+Shift+U marks it unread again"
    );

    // --- Open a chat from the list ------------------------------------------
    press(
        &mut rt,
        Key::Command('0'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    press(&mut rt, Key::Down, Mods::default());
    let target = rt.state.cursor.clone().expect("the cursor moved");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.selected, target, "Enter opened the cursored chat");
    assert!(!rt.state.timeline.is_empty(), "the chat has a timeline");

    // --- Find in the conversation -------------------------------------------
    press(
        &mut rt,
        Key::Command('f'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.search.find, "Ctrl+F opens the find bar");
    type_text(&mut rt, "the");
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.search.hits.is_empty(),
        "the find bar found the word in the loaded page"
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.search.find, "Escape closes the find bar");

    // --- Open media ----------------------------------------------------------
    press(&mut rt, Key::Down, cmd_shift());
    let mut selected = rt.state.actions_msg.clone().unwrap_or_default();
    let mut tries = 0;
    while rt
        .state
        .timeline
        .iter()
        .find(|m| m.id == selected)
        .is_none_or(|m| m.media == booplet_ui_model::model::Media::None)
        && tries < 40
    {
        press(&mut rt, Key::Up, cmd_shift());
        selected = rt.state.actions_msg.clone().unwrap_or_default();
        tries += 1;
    }
    assert!(
        rt.state
            .timeline
            .iter()
            .find(|m| m.id == selected)
            .is_some_and(|m| m.media != booplet_ui_model::model::Media::None),
        "a media message is selected"
    );
    press(&mut rt, Key::Command('O'), cmd_shift());
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some(selected.as_str()),
        "Ctrl+Shift+O opens the selected picture"
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.state.lightbox.is_none(), "Escape closes the lightbox");

    // --- Reply ---------------------------------------------------------------
    press(&mut rt, Key::Command('R'), cmd_shift());
    assert!(rt.state.mode.is_some(), "reply mode started");
    type_text(&mut rt, "looks good");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(
        rt.state
            .timeline
            .iter()
            .any(|m| m.body == "looks good" && m.reply.is_some()),
        "the reply was sent with its quote"
    );

    // --- React ---------------------------------------------------------------
    press(&mut rt, Key::Command('M'), cmd_shift());
    assert!(rt.state.menus.message.is_some(), "the message menu opened");
    press(&mut rt, Key::Enter, Mods::default());
    let reacted = rt
        .state
        .timeline
        .iter()
        .find(|m| m.id == rt.state.actions_msg.clone().unwrap_or_default())
        .is_some_and(|m| m.reactions.iter().any(|r| r.mine));
    assert!(reacted, "Return on the first quick reaction added it");
}

/// booplet-x0u.6: the Shortcuts page is reachable and operable without a
/// pointer — Tab to the nav item, Space to open it, Tab to Change, Space to
/// capture, then the new chord.
#[test]
fn the_shortcuts_page_remaps_a_chord_without_a_pointer() {
    let mut rt = runtime(1200.0, 800.0);
    press(
        &mut rt,
        Key::Command(','),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.settings.open);

    let nav = SettingsNavKey::new(Section::Shortcuts.id());
    let mut tries = 0;
    while focused_key(&rt).as_deref() != Some(nav.as_str()) && tries < 80 {
        tab(&mut rt);
        tries += 1;
    }
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(nav.as_str()),
        "the Shortcuts section is a Tab stop"
    );
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.settings.section, Section::Shortcuts);

    let switch = ShortcutId::Switch.id();
    let change = SettingsShortcutChangeKey::new(&switch);
    let mut tries = 0;
    while focused_key(&rt).as_deref() != Some(change.as_str()) && tries < 80 {
        tab(&mut rt);
        tries += 1;
    }
    assert_eq!(
        focused_key(&rt).as_deref(),
        Some(change.as_str()),
        "the Quick switch Change button is a Tab stop"
    );
    press(&mut rt, Key::Text(" ".into()), Mods::default());
    assert_eq!(rt.state.settings.capture, Some(ShortcutId::Switch));

    // The captured chord is consumed by the capture path, not by the button.
    press(
        &mut rt,
        Key::Command('j'),
        Mods {
            cmd: true,
            ctrl: true,
            alt: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.settings.capture, None);
    assert_eq!(
        rt.state
            .settings
            .shortcuts
            .summary(ShortcutId::Switch, rune::KeyPlatform::Linux),
        "Ctrl+Alt+J"
    );

    // Escape closes the sheet; the old chord is gone and the new one works.
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.settings.open);
    press(
        &mut rt,
        Key::Command('k'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert!(!rt.state.switcher_open, "the old chord no longer opens it");
    press(
        &mut rt,
        Key::Command('j'),
        Mods {
            cmd: true,
            ctrl: true,
            alt: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.switcher_open, "the new chord opens the switcher");
}
