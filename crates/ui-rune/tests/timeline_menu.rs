#![cfg(not(feature = "live"))]

//! Batch D2: the message menu, reaction picker, who-reacted list, source sheet
//! and the received typing row — driven through Rune's own `Runtime`.
//!
//! Pointer input goes through the same secondary/primary paths a window uses, so
//! a right-click, a long-press and the Menu key cannot pass here by calling a
//! handler directly. Clipboard assertions use Rune's memory clipboard.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{
    MessageBodyKey, MessageBubbleKey, MessageMenuItemKey, MessageMenuKey, ReactionPickerCellKey,
    ReactionPickerKey, ReactionPillKey, ReactorsKey, SourceTextKey, TimelineKey, TypingKey,
};
use booplet_rune::shortcuts::{self, Layer};
use booplet_rune::timeline_fixtures as fx;
use booplet_rune::view::view as root_view;
use booplet_ui_model::backend::Backend;
use booplet_ui_model::model::{Chat, Msg, Reaction};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::rc::Rc;

fn runtime(rows: Vec<Msg>, size: (f32, f32)) -> Runtime<AppState> {
    let mut state = AppState::fixture();
    state.timeline = rows;
    state.composer.focused = false;
    let mut rt = Runtime::new(state, root_view, size, Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn settle(rt: &mut Runtime<AppState>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 60.0);
    }
}

fn frame(rt: &mut Runtime<AppState>) {
    rt.frame(1.0 / 60.0);
}

fn centre(rt: &Runtime<AppState>, key: &str) -> Option<(f32, f32)> {
    let (r, _) = rt.presented(key)?;
    Some((r[0] + r[2] * 0.5, r[1] + r[3] * 0.5))
}

fn rect(rt: &Runtime<AppState>, key: &str) -> Option<[f32; 4]> {
    rt.presented(key).map(|(r, _)| r)
}

fn click(rt: &mut Runtime<AppState>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    frame(rt);
    rt.pointer_down(x, y);
    frame(rt);
    rt.pointer_up(x, y);
    frame(rt);
    frame(rt);
}

fn click_key(rt: &mut Runtime<AppState>, key: &str) -> bool {
    let Some((x, y)) = centre(rt, key) else {
        return false;
    };
    click(rt, x, y);
    settle(rt, 6);
    true
}

fn secondary(rt: &mut Runtime<AppState>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    frame(rt);
    rt.secondary_down(x, y);
    frame(rt);
    rt.secondary_up(x, y);
    frame(rt);
    settle(rt, 6);
}

fn escape(rt: &mut Runtime<AppState>) {
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(rt, 8);
}

fn text_of(rt: &Runtime<AppState>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.text)
}

fn react_two(rt: &Runtime<AppState>) -> Option<&Msg> {
    rt.state.timeline.iter().find(|m| m.id == "react-2")
}

// ---------------------------------------------------------------------------
// 1. The context menu: open, items, Escape, keyboard
// ---------------------------------------------------------------------------

#[test]
fn secondary_press_opens_the_menu_and_escape_closes_one_layer() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let (x, y) = centre(&rt, MessageBodyKey::new("react-2").as_str()).expect("body");
    secondary(&mut rt, x, y);
    assert_eq!(rt.state.menus.message.as_deref(), Some("react-2"));
    assert!(
        rt.presented(MessageMenuKey::raw().as_str()).is_some(),
        "the menu is drawn"
    );
    assert_eq!(shortcuts::top_layer(&rt.state), Some(Layer::MessageMenu));

    // The named items GTK offers, plus React…, all exist (delete only on ours).
    for item in ["reply", "react-more", "copy-text", "view-source"] {
        assert!(
            rt.presented(MessageMenuItemKey::new(format!("react-2-{item}")).as_str())
                .is_some(),
            "menu item {item}"
        );
    }
    assert!(
        rt.presented(MessageMenuItemKey::new("react-2-copy-link").as_str())
            .is_none(),
        "no link in this body, so no Copy link"
    );

    escape(&mut rt);
    assert!(rt.state.menus.message.is_none(), "Escape closed the menu");
    assert_eq!(shortcuts::top_layer(&rt.state), None);
    settle(&mut rt, 60);
    assert!(
        !rt.elements()
            .into_iter()
            .any(|e| e.key.as_deref() == Some(MessageMenuKey::raw().as_str()) && !e.exiting),
        "the menu left the tree"
    );
}

#[test]
fn the_menu_key_and_shift_f10_open_the_menu_on_a_focused_bubble() {
    for (what, key, mods) in [
        ("Menu key", Key::ContextMenu, Mods::default()),
        (
            "Shift+F10",
            Key::Function(10),
            Mods {
                shift: true,
                ..Mods::default()
            },
        ),
    ] {
        let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
        settle(&mut rt, 20);
        // A click puts focus in the selectable body, as a reader clicking a
        // message does; the secondary gesture is a keyboard fallback from there.
        let (x, y) = centre(&rt, MessageBodyKey::new("react-2").as_str()).expect("body");
        click(&mut rt, x, y);
        rt.key(KeyEvent { key, mods });
        settle(&mut rt, 6);
        assert_eq!(
            rt.state.menus.message.as_deref(),
            Some("react-2"),
            "{what} opened the message menu"
        );
    }
}

#[test]
fn a_file_message_offers_save_file_and_return_saves_it() {
    let mut rt = runtime(fx::media(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    rt.update(|s, tx| s.update(AppMsg::MessageMenu(Some("media-8".into())), tx));
    frame(&mut rt);
    assert!(
        rt.presented(MessageMenuItemKey::new("media-8-save-file").as_str())
            .is_some(),
        "a file message offers Save file"
    );
    assert!(
        rt.presented(MessageMenuItemKey::new("media-1-save-file").as_str())
            .is_none(),
        "a text message does not"
    );

    // Walk the focused menu to Save file and press it. The mock row has no
    // bytes to fetch, so the toast names the attachment (the card's sentence).
    let mut found = false;
    for _ in 0..30 {
        let label = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.label);
        if label.as_deref() == Some("Save file") {
            found = true;
            break;
        }
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        settle(&mut rt, 2);
    }
    assert!(found, "the arrows walk to Save file");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(&mut rt, 4);
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("flat-12-lease.pdf")),
        "Save file reaches the handler with the attachment: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

/// booplet-x0u.3: a voice note offers Save voice message, and Return on it
/// reaches the same save handler as a file (the mock names the download).
#[test]
fn a_voice_note_offers_save_voice_message() {
    let mut rt = runtime(fx::media(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    rt.update(|s, tx| s.update(AppMsg::MessageMenu(Some("media-6".into())), tx));
    frame(&mut rt);
    assert!(
        rt.presented(MessageMenuItemKey::new("media-6-save-voice").as_str())
            .is_some(),
        "a voice note offers Save voice message"
    );
    assert!(
        rt.presented(MessageMenuItemKey::new("media-8-save-voice").as_str())
            .is_none(),
        "a file message does not offer the voice item"
    );

    let mut found = false;
    for _ in 0..30 {
        let label = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.label);
        if label.as_deref() == Some("Save voice message") {
            found = true;
            break;
        }
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        settle(&mut rt, 2);
    }
    assert!(found, "the arrows walk to Save voice message");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(&mut rt, 4);
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("booplet-voice-media-6")),
        "Save voice message reaches the handler: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

#[test]
fn my_own_message_offers_edit_and_delete_and_the_menu_aligns_trailing() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let (x, y) = centre(&rt, MessageBodyKey::new("react-4").as_str()).expect("body");
    secondary(&mut rt, x, y);
    assert_eq!(rt.state.menus.message.as_deref(), Some("react-4"));
    for item in ["edit", "delete"] {
        assert!(
            rt.presented(MessageMenuItemKey::new(format!("react-4-{item}")).as_str())
                .is_some(),
            "own message shows {item}"
        );
    }
    let menu = rect(&rt, MessageMenuKey::raw().as_str()).expect("menu");
    let bubble = rect(&rt, MessageBubbleKey::new("react-4").as_str()).expect("bubble");
    // Anchored to the bubble's side: the menu's right edge is at the bubble's.
    assert!(
        (menu[0] + menu[2] - (bubble[0] + bubble[2])).abs() <= 2.5,
        "menu {menu:?} aligns to bubble {bubble:?}"
    );
}

// ---------------------------------------------------------------------------
// 2. Copy text / Copy link
// ---------------------------------------------------------------------------

#[test]
fn copy_text_puts_exactly_the_bubble_body_on_the_clipboard() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let body = react_two(&rt).expect("react-2").body.clone();
    let (x, y) = centre(&rt, MessageBodyKey::new("react-2").as_str()).expect("body");
    secondary(&mut rt, x, y);
    assert!(click_key(
        &mut rt,
        MessageMenuItemKey::new("react-2-copy-text").as_str()
    ));
    assert_eq!(
        clipboard.text().map(|t| t.to_string()).as_deref(),
        Some(body.as_str())
    );
    assert!(rt.state.menus.message.is_none(), "copy closes the menu");
    assert!(rt.state.toasts.iter().any(|t| t.text == "Copied text"));
}

#[test]
fn copy_link_puts_exactly_the_first_url_on_the_clipboard() {
    let mut rt = runtime(fx::links(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let (id, url) = rt
        .state
        .timeline
        .iter()
        .find_map(|m| booplet_rune::timeline_menu::first_link(m).map(|u| (m.id.clone(), u)))
        .expect("a fixture with a link");
    let (x, y) = centre(&rt, MessageBodyKey::new(&id).as_str()).expect("body");
    secondary(&mut rt, x, y);
    assert!(
        rt.presented(MessageMenuItemKey::new(format!("{id}-copy-link")).as_str())
            .is_some(),
        "Copy link on a message with a URL"
    );
    assert!(click_key(
        &mut rt,
        MessageMenuItemKey::new(format!("{id}-copy-link")).as_str()
    ));
    assert_eq!(
        clipboard.text().map(|t| t.to_string()).as_deref(),
        Some(url.as_str())
    );
}

// ---------------------------------------------------------------------------
// 3. View source
// ---------------------------------------------------------------------------

#[test]
fn the_source_sheet_shows_valid_json_and_is_its_own_escape_layer() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    rt.state.update(
        AppMsg::ShowSource(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 8);
    let json = text_of(&rt, SourceTextKey::raw().as_str()).expect("source text");
    let value: serde_json::Value = serde_json::from_str(&json).expect("the sheet is JSON");
    assert_eq!(value["event_id"], "react-2");
    assert_eq!(value["body"], react_two(&rt).expect("react-2").body);
    assert_eq!(value["reactions"].as_array().map(Vec::len), Some(4));

    // A picker can be open underneath (a test opens both through messages); the
    // sheet is above it and one Escape takes only the sheet.
    rt.state.update(
        AppMsg::ReactionPicker(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 4);
    rt.state.update(
        AppMsg::ShowSource(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 4);
    assert_eq!(shortcuts::top_layer(&rt.state), Some(Layer::Source));
    escape(&mut rt);
    assert!(rt.state.menus.source.is_none(), "the sheet closed");
    assert!(rt.state.menus.picker.is_some(), "the picker stayed");
    escape(&mut rt);
    assert!(rt.state.menus.picker.is_none());
}

// ---------------------------------------------------------------------------
// 4. Reaction picker
// ---------------------------------------------------------------------------

#[test]
fn the_reaction_picker_is_anchored_above_its_bubble_and_grows_from_it() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    rt.state.update(
        AppMsg::ReactionPicker(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    // The first frame of the entrance: small, and still moving.
    frame(&mut rt);
    let first = rt
        .presented_pose(ReactionPickerKey::raw().as_str())
        .expect("picker pose");
    assert!(first.scale() < 0.99, "grows from a small scale");
    assert!(first.moving(), "the spring is running on the first frame");
    settle(&mut rt, 40);

    let picker = rect(&rt, ReactionPickerKey::raw().as_str()).expect("picker");
    let bubble = rect(&rt, MessageBubbleKey::new("react-2").as_str()).expect("bubble");
    let gap = bubble[1] - (picker[1] + picker[3]);
    assert!(
        (-1.0..=8.0).contains(&gap),
        "picker bottom is 6 pt above the bubble: picker {picker:?}, bubble {bubble:?}, gap {gap}"
    );
    assert!(
        (picker[0] - bubble[0]).abs() <= 2.5,
        "incoming picker aligns to the bubble's leading edge"
    );
    let pose = rt
        .presented_pose(ReactionPickerKey::raw().as_str())
        .expect("pose");
    assert!((pose.scale() - 1.0).abs() < 0.01);
    assert!(!pose.moving(), "the picker has settled");

    let body = react_two(&rt).expect("react-2");
    assert_eq!(body.reactions.len(), 4);
    assert!(click_key(
        &mut rt,
        ReactionPickerCellKey::new("react-2-😮").as_str()
    ));
    let body = react_two(&rt).expect("react-2");
    assert!(
        body.reactions
            .iter()
            .any(|r| r.emoji == "😮" && r.mine && r.count == 1),
        "the clicked emoji is the reaction"
    );
    assert!(rt.state.menus.picker.is_none(), "picking closes the picker");
}

#[test]
fn escape_closes_the_picker_as_one_layer() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    rt.state.update(
        AppMsg::ReactionPicker(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 8);
    assert_eq!(shortcuts::top_layer(&rt.state), Some(Layer::ReactionPicker));
    escape(&mut rt);
    assert!(rt.state.menus.picker.is_none());
    assert!(rt.state.menus.message.is_none());
    assert_eq!(shortcuts::top_layer(&rt.state), None);
}

// ---------------------------------------------------------------------------
// 5. Who reacted
// ---------------------------------------------------------------------------

#[test]
fn hovering_a_chip_lists_names_and_leaving_closes_it() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let chip = ReactionPillKey::new("react-1-❤️");
    let (x, y) = centre(&rt, chip.as_str()).expect("chip");
    rt.pointer_move(x, y);
    frame(&mut rt);
    settle(&mut rt, 10);
    assert_eq!(
        rt.state.menus.reactors.as_ref().map(|r| r.emoji.as_str()),
        Some("❤️")
    );
    assert!(rt.presented(ReactorsKey::raw().as_str()).is_some());
    let names: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        names.iter().any(|n| n == "You"),
        "the list names the account's own reaction: {names:?}"
    );
    let chat = rt
        .state
        .selected_chat()
        .map(|c| c.name.clone())
        .unwrap_or_default();
    let first = chat.split_whitespace().next().unwrap_or(&chat).to_string();
    assert!(
        names.iter().any(|n| n == &first),
        "a mock participant is named: {names:?}"
    );

    rt.pointer_move(2.0, 2.0);
    frame(&mut rt);
    settle(&mut rt, 8);
    assert!(
        rt.state.menus.reactors.is_none(),
        "pointer leave closed the hover list"
    );
}

#[test]
fn a_secondary_press_pins_the_reactor_list_until_escape() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let (x, y) = centre(&rt, ReactionPillKey::new("react-1-❤️").as_str()).expect("chip");
    secondary(&mut rt, x, y);
    assert!(
        rt.state.menus.reactors.as_ref().is_some_and(|r| r.pinned),
        "the secondary press pins the list"
    );
    rt.pointer_move(2.0, 2.0);
    frame(&mut rt);
    settle(&mut rt, 8);
    assert!(
        rt.state.menus.reactors.is_some(),
        "pinned survives pointer leave"
    );
    escape(&mut rt);
    assert!(rt.state.menus.reactors.is_none());
}

#[test]
fn the_reactor_list_shows_live_display_names() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    if let Some(msg) = rt.state.timeline.iter_mut().find(|m| m.id == "react-1") {
        msg.reactions[0].count = 3;
        msg.reactions[0].mine = true;
        msg.reactions[0].senders = vec!["You".into(), "Maya Chen".into(), "Priya Raman".into()];
    }
    let mut tx = rune::Tx::default();
    rt.state.update(
        AppMsg::OpenReactors {
            msg_id: "react-1".into(),
            emoji: "❤️".into(),
            pinned: true,
        },
        &mut tx,
    );
    rt.invalidate();
    settle(&mut rt, 10);
    assert!(rt.presented(ReactorsKey::raw().as_str()).is_some());
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        texts.iter().any(|t| t == "Maya Chen") && texts.iter().any(|t| t == "Priya Raman"),
        "the live mapper's display names are shown: {texts:?}"
    );
}

// ---------------------------------------------------------------------------
// 6. Typing (receive only)
// ---------------------------------------------------------------------------

#[test]
fn typing_shows_a_name_and_hides_without_asking_for_more_frames() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let until = rt.state.clock() + 0.6;
    rt.state
        .typing
        .show_until(vec!["Maya Chen".into(), "Tom Okafor".into()], until);
    rt.invalidate();
    settle(&mut rt, 10);
    assert!(rt.presented(TypingKey::raw().as_str()).is_some());
    let label = rt
        .elements()
        .into_iter()
        .find(|e| e.label.as_deref() == Some("Maya and Tom are typing"))
        .map(|e| e.label)
        .flatten();
    assert_eq!(label.as_deref(), Some("Maya and Tom are typing"));

    // Past the expiry: the row clears, and the state asks for no wake.
    settle(&mut rt, 60);
    assert!(rt.state.typing.is_empty(), "the stale list expired");
    assert_eq!(rt.state.typing.wake_at(), None);
    assert!(
        rt.presented(TypingKey::raw().as_str()).is_none(),
        "the row left the tree"
    );
    // And it stays gone: another second of frames changes nothing.
    let before = rt.state.timeline.len();
    settle(&mut rt, 60);
    assert_eq!(rt.state.timeline.len(), before);
    assert!(rt.state.typing.is_empty());
}

#[test]
fn a_typing_event_only_shows_for_the_open_chat() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    let open = rt.state.selected.clone();
    rt.state.update(
        AppMsg::Typing {
            chat_id: "some-other-chat".into(),
            names: vec!["Maya".into()],
        },
        &mut Default::default(),
    );
    assert!(rt.state.typing.is_empty(), "another room's list is ignored");
    rt.state.update(
        AppMsg::Typing {
            chat_id: open.clone(),
            names: vec!["Maya Chen".into()],
        },
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 6);
    assert!(rt.presented(TypingKey::raw().as_str()).is_some());
    // An empty list is the "stopped typing" event.
    rt.state.update(
        AppMsg::Typing {
            chat_id: open,
            names: Vec::new(),
        },
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 60);
    assert!(rt.presented(TypingKey::raw().as_str()).is_none());
}

#[test]
fn switching_chats_closes_the_popovers_and_the_typing_row() {
    let mut rt = runtime(fx::reactions(1_763_251_200), (1000.0, 800.0));
    settle(&mut rt, 20);
    rt.state.update(
        AppMsg::MessageMenu(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.state.typing.show_until(vec!["Maya".into()], 99.0);
    rt.invalidate();
    settle(&mut rt, 4);
    assert!(rt.state.menus.message.is_some());
    let other = rt
        .state
        .chats
        .iter()
        .find(|c| c.id != rt.state.selected)
        .map(|c| c.id.clone())
        .expect("another chat");
    rt.state
        .update(AppMsg::Select(other), &mut Default::default());
    rt.invalidate();
    settle(&mut rt, 10);
    assert!(rt.state.menus.message.is_none());
    assert!(rt.state.typing.is_empty());
}

// ---------------------------------------------------------------------------
// 7. Read-only refusals
// ---------------------------------------------------------------------------

struct ReadOnlySource {
    chats: Vec<Chat>,
}

impl Backend for ReadOnlySource {
    fn label(&self) -> &str {
        "live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn can_send(&self) -> bool {
        false
    }
    fn chats(&self) -> Vec<Chat> {
        self.chats.clone()
    }
    fn open_chat(&self, _id: &str) -> Vec<Msg> {
        Vec::new()
    }
}

#[test]
fn a_live_account_refuses_reaction_edit_and_delete_with_a_toast() {
    let chat = Chat::empty("room", "Maya", booplet_ui_model::model::Network::WhatsApp);
    let mut state =
        AppState::with_backend_for_test(Rc::new(ReadOnlySource { chats: vec![chat] }), None);
    let mut msg = Msg::new("m1", "Maya", "hello", false, 10);
    msg.reactions = vec![Reaction {
        emoji: "❤️".into(),
        count: 1,
        mine: false,
        senders: vec!["Maya".into()],
    }];
    state.timeline = vec![msg];
    state.selected = "room".into();
    let mut rt = Runtime::new(state, root_view, (800.0, 700.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    rt.state.update(
        AppMsg::React {
            chat_id: "room".into(),
            msg_id: "m1".into(),
            emoji: "❤️".into(),
        },
        &mut Default::default(),
    );
    rt.state
        .update(AppMsg::EditMessage("m1".into()), &mut Default::default());
    rt.state
        .update(AppMsg::DeleteLocally("m1".into()), &mut Default::default());
    assert_eq!(
        rt.state.timeline[0].reactions[0].count, 1,
        "the reaction count never changed"
    );
    assert!(rt.state.mode.is_none(), "no edit mode opened");
    for text in [
        "reactions are disabled",
        "cannot edit",
        "deleting is disabled",
    ] {
        assert!(
            rt.state.toasts.iter().any(|t| t.text.contains(text)),
            "a toast says {text}: {:?}",
            rt.state
                .toasts
                .iter()
                .map(|t| t.text.clone())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn the_timeline_is_still_the_anchor_space_for_both_popovers() {
    // A regression guard: both overlays are mounted at the root, not inside the
    // scroll viewport, so their keys resolve even when the row is virtual.
    let mut rt = runtime(fx::reactions(1_763_251_200), (400.0, 720.0));
    settle(&mut rt, 20);
    let chat = rt.state.selected.clone();
    assert!(rt.presented(TimelineKey::new(&chat).as_str()).is_some());
    rt.state.update(
        AppMsg::ReactionPicker(Some("react-2".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 20);
    assert!(rt.presented(ReactionPickerKey::raw().as_str()).is_some());
    rt.state.update(
        AppMsg::MessageMenu(Some("react-4".into())),
        &mut Default::default(),
    );
    rt.invalidate();
    settle(&mut rt, 20);
    assert!(rt.presented(MessageMenuKey::raw().as_str()).is_some());
}

#[test]
fn a_live_read_only_account_greys_forward_with_the_standard_reason() {
    let chat = Chat::empty("room", "Maya", booplet_ui_model::model::Network::WhatsApp);
    let mut state =
        AppState::with_backend_for_test(Rc::new(ReadOnlySource { chats: vec![chat] }), None);
    state.timeline = vec![Msg::new("m1", "Maya", "hello", false, 10)];
    state.selected = "room".into();
    assert_eq!(
        state.forward_block(&state.timeline[0]),
        Some("This build cannot send"),
        "the menu item is greyed with the standard read-only reason"
    );
    state.update(
        AppMsg::Forward(booplet_rune::forward::ForwardMsg::Open("m1".into())),
        &mut Default::default(),
    );
    assert!(
        !state.forward.open,
        "a read-only build never opens the picker"
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|toast| toast.text == "This build cannot send"),
        "the handler says the same sentence"
    );
}
