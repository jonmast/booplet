#![cfg(not(feature = "live"))]

//! booplet-bt5: `com.beeper.room_features` gates the UI.
//!
//! The mock's SMS chats mirror `mautrix/gmessages`' `smsCaps` (no replies,
//! edits, redactions or typing; partial reactions; captions on every media type
//! except voice), while every other mock network is fully capable. These tests
//! read the drawn menu/attach items and drive the handlers, so a greyed action
//! is both visible in the view and refused before it can write.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::compose_mode::{AttachKind, Staged};
use booplet_rune::keys::{MessageMenuItemKey, MessageMenuKey, MsgActionKey, StagedSizeKey};
use booplet_rune::view::view as root_view;
use booplet_ui_model::model::{Chat, Msg, Network};
use rune::{Env, Runtime};

/// A mock chat of `network` from the deterministic 400-chat fixture, so the
/// capability mapping in `ui-model::mock` is what these tests exercise.
fn mock_chat(network: Network) -> Chat {
    AppState::with_mock(400)
        .chats
        .into_iter()
        .find(|chat| chat.network == network && !chat.archived)
        .unwrap_or_else(|| panic!("the mock has a {network:?} chat"))
}

fn now() -> i64 {
    booplet_rune::util::now_secs()
}

/// One open chat with a single own message and no chats behind it.
fn state_with(chat: Chat, rows: Vec<Msg>) -> AppState {
    let mut state = AppState::with_mock(0);
    state.selected = chat.id.clone();
    state.chats = vec![chat];
    state.timeline = rows;
    state.composer.focused = false;
    state
}

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, root_view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn label(rt: &Runtime<AppState>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
}

fn drawn_text(rt: &Runtime<AppState>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.text)
}

#[test]
fn the_mock_maps_networks_to_their_bridge_capabilities() {
    let sms = mock_chat(Network::Sms);
    assert!(!sms.caps.reply, "smsCaps has no reply");
    assert!(!sms.caps.edit, "smsCaps has no edit");
    assert!(!sms.caps.delete, "smsCaps has no delete");
    assert!(sms.caps.react, "smsCaps advertises partial reactions");
    assert!(sms.caps.files.image.caption, "SMS/MMS captions");

    let whatsapp = mock_chat(Network::WhatsApp);
    assert!(
        whatsapp.caps.reply
            && whatsapp.caps.edit
            && whatsapp.caps.delete
            && whatsapp.caps.react
            && whatsapp.caps.files.image.caption
    );
}

#[test]
fn an_sms_menu_greys_reply_and_drops_edit_and_delete() {
    let chat = mock_chat(Network::Sms);
    let mut state = state_with(chat, vec![Msg::new("$m", "You", "hello", true, now())]);
    state.menus.message = Some("$m".into());
    state.actions_msg = Some("$m".into());
    let rt = runtime(state);
    assert!(
        rt.presented(MessageMenuKey::raw().as_str()).is_some(),
        "the menu is drawn"
    );
    // Reply stays visible (so the user learns why) but names its reason.
    let item = label(&rt, MessageMenuItemKey::new("$m-reply").as_str())
        .expect("the reply item is drawn, greyed rather than hidden");
    assert!(
        item.contains("Replies are not supported in this chat"),
        "the label explains why: {item}"
    );
    // A network that cannot edit or delete at all offers neither, in the menu
    // or on the hover bar.
    for name in ["edit", "delete"] {
        assert!(
            rt.presented(MessageMenuItemKey::new(format!("$m-{name}")).as_str())
                .is_none(),
            "the menu has no {name} item"
        );
        assert!(
            rt.presented(MsgActionKey::new(format!("$m-{name}")).as_str())
                .is_none(),
            "the bar has no {name} control"
        );
    }
}

#[test]
fn an_sms_handler_refuses_reply_edit_and_delete() {
    let chat = mock_chat(Network::Sms);
    let mut state = state_with(chat, vec![Msg::new("$mine", "You", "hello", true, now())]);
    let mut tx = rune::Tx::default();

    state.update(
        AppMsg::ReplyTo {
            sender: "Maya".into(),
            excerpt: "hello".into(),
            msg_id: Some("$mine".into()),
        },
        &mut tx,
    );
    assert!(state.mode.is_none(), "no reply mode on an SMS chat");

    state.update(AppMsg::EditMessage("$mine".into()), &mut tx);
    assert!(state.mode.is_none(), "no edit mode on an SMS chat");

    state.update(AppMsg::DeleteLocally("$mine".into()), &mut tx);
    assert!(
        state
            .timeline
            .iter()
            .all(|msg| !msg.redacted && !msg.body.is_empty()),
        "the message is still there: an SMS redaction is not sent"
    );

    for expected in [
        "Replies are not supported in this chat",
        "Editing is not supported in this chat",
        "Deleting is not supported in this chat",
    ] {
        assert!(
            state.toasts.iter().any(|toast| toast.text == expected),
            "a toast says {expected}: {:?}",
            state
                .toasts
                .iter()
                .map(|t| t.text.clone())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_network_without_reactions_refuses_the_toggle() {
    let mut chat = Chat::empty("quiet", "Quiet", Network::WhatsApp);
    chat.caps.react = false;
    let mut msg = Msg::new("$r", "Maya", "hello", false, now());
    msg.reactions = vec![booplet_ui_model::model::Reaction::new("👍", 1, false)];
    let mut state = state_with(chat, vec![msg]);

    assert!(!state.can_react(), "the network gate closes the picker");
    state.update(
        AppMsg::React {
            chat_id: "quiet".into(),
            msg_id: "$r".into(),
            emoji: "👍".into(),
        },
        &mut rune::Tx::default(),
    );
    assert_eq!(
        state.timeline[0].reactions[0].count, 1,
        "the tally did not change"
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.text == "Reactions are not supported in this chat")
    );
    state.update(
        AppMsg::ReactionPicker(Some("$r".into())),
        &mut rune::Tx::default(),
    );
    assert!(state.menus.picker.is_none(), "no picker is opened");
}

#[test]
fn the_attach_menu_greys_the_kind_the_network_lacks() {
    let mut chat = Chat::empty("no-files", "No files", Network::WhatsApp);
    chat.caps.files.file.send = false;
    let mut state = state_with(chat, Vec::new());
    state.attach_menu = true;
    let mut rt = runtime(state);

    // The File row is drawn, explains itself, and is inert.
    let file_row = label(&rt, booplet_rune::keys::AttachOptionKey::new("1").as_str())
        .expect("the File option is drawn");
    assert!(
        file_row.contains("does not accept that attachment"),
        "the reason is in the label: {file_row}"
    );
    assert!(
        rt.elements().into_iter().any(|e| {
            e.key.is_none() && e.text.as_deref() == Some("Not supported in this chat")
        }),
        "the row's hint says why it is greyed"
    );
    // Clicking it stages nothing: the handler refuses before the picker runs.
    let (x, y) = {
        let (rect, _) = rt
            .presented(booplet_rune::keys::AttachOptionKey::new("1").as_str())
            .expect("presented");
        (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0)
    };
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.staged.is_none(), "nothing was staged");

    // And a direct request for that kind is refused with a toast too.
    rt.state.update(
        AppMsg::StageAttach(AttachKind::File),
        &mut rune::Tx::default(),
    );
    assert!(rt.state.staged.is_none());
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text == "This chat does not accept that attachment")
    );
}

#[test]
fn a_fully_capable_chat_keeps_every_action() {
    let chat = mock_chat(Network::WhatsApp);
    let state = state_with(chat, vec![Msg::new("$m", "You", "hello", true, now())]);
    assert!(state.reply_block().is_none());
    assert!(state.edit_block(&state.timeline[0]).is_none());
    assert!(state.delete_block(&state.timeline[0]).is_none());
    assert!(state.can_attach_any());
    assert!(state.caption_supported(AttachKind::Photo));
}

#[test]
fn the_bridges_max_ages_grey_out_old_edits_and_deletes() {
    let mut chat = Chat::empty("whatsapp", "Maya", Network::WhatsApp);
    chat.caps.edit_max_age_secs = Some(15 * 60);
    chat.caps.delete_max_age_secs = Some(2 * 24 * 60 * 60);
    let old = Msg::new("$old", "You", "hello", true, now() - 3_600);
    let fresh = Msg::new("$fresh", "You", "hello", true, now());
    let ancient = Msg::new("$ancient", "You", "hello", true, now() - 3 * 86_400);
    let state = state_with(chat, vec![old, fresh, ancient]);

    assert_eq!(
        state.edit_block(&state.timeline[0]),
        Some("This message is too old to edit")
    );
    assert!(state.edit_block(&state.timeline[1]).is_none());
    // The delete age is two days: the hour-old message is fine, three days is
    // past the bridge's limit even though the edit age already refused it.
    assert!(state.delete_block(&state.timeline[0]).is_none());
    assert_eq!(
        state.delete_block(&state.timeline[2]),
        Some("This message is too old to delete")
    );
}

#[test]
fn the_staged_row_says_when_the_caption_will_follow_separately() {
    let mut chat = Chat::empty("rcs", "Phone", Network::Sms);
    chat.caps.files.image.caption = false;
    let mut state = state_with(chat, Vec::new());
    state.composer.replace_text("on the beach");
    state.staged = Some(Staged {
        kind: AttachKind::Photo,
        name: "holiday.png".into(),
        size: 2048,
        path: None,
        bytes: None,
        photo: None,
        preview: None,
    });
    assert!(!state.caption_supported(AttachKind::Photo));
    let rt = runtime(state);
    let detail = drawn_text(&rt, StagedSizeKey::raw().as_str()).expect("the staged detail");
    assert!(
        detail.contains("caption follows as its own message"),
        "the row warns instead of promising one event: {detail}"
    );
}
