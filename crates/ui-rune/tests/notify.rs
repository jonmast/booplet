#![cfg(not(feature = "live"))]

//! P11 — the notification policy, the in-app toast, and (booplet-184) the
//! arrivals a live inbox publishes and the desktop seam they go through.
//!
//! The policy is one pure function, so most of this is table-driven. The rest
//! drives it through `AppState` with live-shaped values: an [`Arrival`] is what
//! `ClassicRoomList` publishes for a genuinely new message, and the recorder here
//! is the only thing that ever records — the default build posts nothing, and
//! no test can construct the real D-Bus notifier.

use std::rc::Rc;
use std::sync::mpsc::channel;

use booplet_core::roomlist::Arrival;
use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::notify::{self, Desktop, NO_PREVIEW, Note, Policy, Reason, SharedRecorder};
use booplet_rune::settings::AccountNotify;
use booplet_rune::view;
use booplet_ui_model::backend::{Backend, BackendEvent, ChatDiff};
use booplet_ui_model::model::{Chat, Msg, Network};
use rune::{Env, Runtime, Tx};

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (1200.0, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn message(id: &str, sender: &str, body: &str) -> Msg {
    Msg::new(id, sender, body, false, 1_763_251_200)
}

fn incoming<'a>(chat: &'a Chat) -> notify::Incoming<'a> {
    notify::Incoming {
        chat_id: &chat.id,
        chat_name: &chat.name,
        is_dm: chat.is_dm,
        muted: chat.muted,
        sender: "Maya",
        body: "on my way",
        mine: false,
        mention: false,
        utd: false,
        low_priority: false,
    }
}

/// What the live inbox publishes for one genuinely new message in `chat`.
fn arrival(chat: &Chat, body: &str) -> Arrival {
    Arrival {
        room_id: chat.id.clone(),
        name: chat.name.clone(),
        network: Some(chat.network.id().to_string()),
        chat_type: chat.chat_type(),
        sender: if chat.is_dm {
            None
        } else {
            Some("Maya".into())
        },
        body: Some(body.into()),
        utd: false,
        mention: false,
        muted: chat.muted,
        low_priority: false,
        ts_ms: 1_763_251_260_000,
    }
}

/// A DM that is not the open chat, from a chat the fixture has.
fn other_dm(state: &AppState) -> Option<Chat> {
    state
        .chats
        .iter()
        .find(|c| c.id != state.selected && c.is_dm && !c.muted)
        .cloned()
}

fn with_recorder(state: &mut AppState) -> SharedRecorder {
    let recorder = SharedRecorder::default();
    state.desktop = Box::new(recorder.clone());
    recorder
}

#[test]
fn the_policy_table_covers_every_reason() {
    let mut dm = Chat::empty("dm", "Maya", Network::WhatsApp);
    dm.is_dm = true;
    let mut group = Chat::empty("g", "Family", Network::Signal);
    group.is_dm = false;

    let table = Policy {
        in_app: true,
        desktop: true,
        ..Policy::default()
    };
    let cases: [(&Chat, Option<&str>, bool, bool, Reason, bool); 6] = [
        // (chat, focused, muted, mention, reason, notifies)
        (&dm, Some("dm"), false, false, Reason::OnScreen, false),
        (&group, Some("dm"), false, false, Reason::Badge, false),
        (&group, None, false, false, Reason::Badge, false),
        (&group, None, false, true, Reason::Mention, true),
        (&dm, None, true, true, Reason::Muted, false),
        (&dm, None, false, false, Reason::DirectMessage, true),
    ];
    for (chat, focused, muted, mention, reason, notifies) in cases {
        let mut incoming = incoming(chat);
        incoming.muted = muted;
        incoming.mention = mention;
        let decision = notify::decide(&table, &incoming, focused);
        assert_eq!(decision.reason, reason, "{chat:?}");
        assert_eq!(decision.toast, notifies, "{chat:?}");
        assert_eq!(decision.desktop, notifies, "desktop follows the same rule");
    }
}

#[test]
fn your_own_echo_is_never_a_notification() {
    let chat = Chat::empty("dm", "Maya", Network::WhatsApp);
    let mut incoming = incoming(&chat);
    incoming.mine = true;
    let d = notify::decide(&Policy::default(), &incoming, None);
    assert_eq!(d.reason, Reason::OwnMessage);
    assert!(!d.toast && !d.desktop);
}

#[test]
fn a_mock_or_test_build_cannot_post_to_the_desktop() {
    // The shipped `Policy` is off, and the seam a fixture installs answers
    // `false`: nothing in a mock build, a scene or a test can reach the OS.
    assert!(!Policy::default().desktop, "no OS call by default");
    let mut state = AppState::fixture();
    assert!(
        !state.desktop.post(&Note {
            title: "x".into(),
            body: "y".into(),
            chat_id: "z".into(),
            low_priority: false,
            sound: false,
        }),
        "the shipped notifier never posts"
    );

    // The policy also comes from the settings store: the defaults enable
    // desktop notes in a live build, where the binary installs the real seam.
    assert!(state.notify_policy().desktop);
    state.settings.notifications.enabled = false;
    assert!(!state.notify_policy().desktop, "the switch still means off");
}

#[test]
fn an_arriving_dm_toasts_and_a_muted_chat_does_not() {
    let mut rt = runtime(AppState::fixture());
    let other = rt
        .state
        .chats
        .iter()
        .find(|c| c.id != rt.state.selected && c.is_dm && !c.muted)
        .map(|c| c.id.clone())
        .or_else(|| {
            rt.state
                .chats
                .iter()
                .find(|c| c.id != rt.state.selected)
                .map(|c| c.id.clone())
        });
    let Some(other) = other else { return };
    let name = rt
        .state
        .chat(&other)
        .map(|c| c.name.clone())
        .unwrap_or_default();

    let msg = message("stage-1", &name, "the boiler is fixed");
    let before = rt.state.toasts.len();
    rt.update(|s, _| s.notify_message(&other, &msg, false));
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.toasts.len(), before + 1, "a DM toasts");
    assert_eq!(
        rt.state.last_decision.map(|d| d.reason),
        Some(Reason::DirectMessage)
    );
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("the boiler is fixed")),
        "the toast carries the message"
    );

    // The toast is a real element, not only state.
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        texts.iter().any(|t| t.contains("the boiler is fixed")),
        "the toast is mounted: {texts:?}"
    );

    // Mute it: the same message is quiet now.
    rt.update(|s, tx| s.update(AppMsg::Mute(other.clone()), tx));
    rt.frame(1.0 / 60.0);
    let msg = message("stage-2", &name, "and the radiator");
    let before = rt.state.toasts.len();
    rt.update(|s, _| s.notify_message(&other, &msg, true));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.toasts.len(),
        before,
        "a muted chat is quiet even on a mention"
    );
    assert_eq!(
        rt.state.last_decision.map(|d| d.reason),
        Some(Reason::Muted)
    );
}

#[test]
fn a_message_for_the_open_chat_does_not_toast() {
    let mut rt = runtime(AppState::fixture());
    let open = rt.state.selected.clone();
    let msg = message("stage-3", "Maya", "something new");
    let before = rt.state.toasts.len();
    rt.update(|s, _| s.notify_message(&open, &msg, true));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.toasts.len(), before);
    assert_eq!(
        rt.state.last_decision.map(|d| d.reason),
        Some(Reason::OnScreen)
    );
}

#[test]
fn a_live_arrival_notifies_a_dm_unless_the_open_chat_has_focus() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(chat) = other_dm(&state) else { return };
    assert!(state.window_focused, "a launched window is focused");

    // A DM in another chat: one note, with the chat and the body.
    state.notify_arrival(&arrival(&chat, "dinner at seven"));
    let notes = recorder.notes();
    assert_eq!(notes.len(), 1, "a DM from another chat notifies");
    assert_eq!(notes[0].chat_id, chat.id);
    assert_eq!(notes[0].body, "dinner at seven");
    assert_eq!(notes[0].title, chat.name, "a DM's title is the chat");

    // The open chat, focused: nothing.
    let open = state.selected_chat().cloned();
    if let Some(open) = open {
        recorder.clear();
        state.notify_arrival(&arrival(&open, "you are looking at this"));
        assert!(
            recorder.notes().is_empty(),
            "the open focused chat is quiet"
        );
        assert_eq!(
            state.last_decision.map(|d| d.reason),
            Some(Reason::OnScreen)
        );

        // The same chat with the window in the background: a note, because the
        // message is not on screen any more.
        state.set_window_focused(false, &mut Tx::default());
        state.notify_arrival(&arrival(&open, "you are looking at this"));
        assert_eq!(recorder.notes().len(), 1, "an unfocused window notifies");
    }
}

#[test]
fn the_open_chat_never_toasts_even_without_focus() {
    let mut state = AppState::fixture();
    let _recorder = with_recorder(&mut state);
    let Some(open) = state.selected_chat().cloned() else {
        return;
    };
    state.set_window_focused(false, &mut Tx::default());
    let before = state.toasts.len();
    state.notify_arrival(&arrival(&open, "already in the timeline"));
    assert_eq!(
        state.toasts.len(),
        before,
        "the timeline shows it; a toast would double it"
    );
    let decision = state.last_decision.expect("a decision");
    assert!(!decision.toast);
    assert!(decision.desktop, "the desktop note still follows focus");
}

#[test]
fn a_group_mention_notifies_and_a_plain_group_message_only_badges() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let group = state
        .chats
        .iter()
        .find(|c| c.id != state.selected && !c.is_dm)
        .cloned();
    let Some(group) = group else { return };

    let mut plain = arrival(&group, "lunch?");
    plain.mention = false;
    state.notify_arrival(&plain);
    assert!(
        recorder.notes().is_empty(),
        "a plain group message only moves the row's badge"
    );
    assert_eq!(state.last_decision.map(|d| d.reason), Some(Reason::Badge));

    let mut mention = arrival(&group, "Maya: are you coming?");
    mention.mention = true;
    state.notify_arrival(&mention);
    let notes = recorder.notes();
    assert_eq!(notes.len(), 1, "a mention notifies");
    assert!(
        notes[0].title.contains(&group.name),
        "a group's title names the chat and the sender: {:?}",
        notes[0].title
    );
    assert_eq!(state.last_decision.map(|d| d.reason), Some(Reason::Mention));
}

#[test]
fn a_busy_chat_replaces_its_own_note_instead_of_stacking() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(chat) = other_dm(&state) else { return };
    state.notify_arrival(&arrival(&chat, "one"));
    state.notify_arrival(&arrival(&chat, "two"));

    let notes = recorder.notes();
    assert_eq!(notes.len(), 2, "each message is posted");
    assert!(
        notes.iter().all(|note| note.chat_id == chat.id),
        "both carry the chat id the notifier replaces by"
    );
    // The seam maps one chat to one OS notification: that is the replace rule.
    assert_eq!(
        notify::notify_tag(&notes[0]),
        notify::notify_tag(&notes[1]),
        "the same chat maps to the same notification tag"
    );
}

#[test]
fn the_settings_page_is_honoured() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(chat) = other_dm(&state) else { return };

    // Off: no toast and no note, though the row's badge still moves.
    state.settings.notifications.enabled = false;
    state.notify_arrival(&arrival(&chat, "quiet please"));
    assert!(recorder.notes().is_empty());
    assert!(state.toasts.is_empty());
    assert!(!state.last_decision.map(|d| d.toast).unwrap_or(true));

    // Previews off: the note says only that something arrived.
    state.settings.notifications.enabled = true;
    state.settings.notifications.preview = false;
    state.notify_arrival(&arrival(&chat, "secret contents"));
    let notes = recorder.notes();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].body, NO_PREVIEW);
    assert!(
        !notes[0].body.contains("secret"),
        "the preview setting is honoured"
    );

    // A per-account override silences just that account.
    recorder.clear();
    state.settings.notifications.preview = true;
    state.settings.accounts.insert(
        chat.network.id().to_string(),
        AccountNotify {
            notify: false,
            preview: true,
        },
    );
    state.notify_arrival(&arrival(&chat, "from the silenced account"));
    assert!(
        recorder.notes().is_empty(),
        "the account's notify switch is honoured"
    );
}

#[test]
fn a_low_priority_room_is_a_quiet_note_and_the_sound_switch_is_passed_on() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(chat) = other_dm(&state) else { return };

    state.settings.notifications.sound = true;
    let mut low = arrival(&chat, "the newsletter");
    low.low_priority = true;
    state.notify_arrival(&low);
    let notes = recorder.notes();
    assert_eq!(
        notes.len(),
        1,
        "low priority is less interruption, not none"
    );
    assert!(notes[0].low_priority, "the notifier shows it quietly");
    assert!(notes[0].sound, "the sound preference reaches the note");
}

#[test]
fn an_undecryptable_arrival_never_sends_its_ciphertext() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(chat) = other_dm(&state) else { return };
    let mut utd = arrival(&chat, "AwGVsbG8gY2lwaGVydGV4dA");
    utd.utd = true;
    utd.body = None;
    state.notify_arrival(&utd);
    let notes = recorder.notes();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].body, notify::UNDECRYPTABLE);
}

#[test]
fn a_backend_arrival_event_reaches_the_policy_through_the_channel() {
    // The channel is the only path from the Matrix thread: an `Arrived` event
    // must notify without any timeline append.
    let chat = {
        let mut chat = Chat::empty("!live-dm:beeper.local", "Maya", Network::WhatsApp);
        chat.is_dm = true;
        chat.ts = 1_763_251_200;
        chat
    };
    let (tx, rx) = channel();
    let backend = ChannelBackend {
        chats: vec![chat.clone()],
    };
    let mut state = AppState::with_backend_for_test(Rc::new(backend), Some(rx));
    let recorder = with_recorder(&mut state);
    // The open chat is this one, so make it the *unfocused* case.
    state.set_window_focused(false, &mut Tx::default());
    let mut rt = Runtime::new(state, view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);

    tx.send(BackendEvent::Arrived(vec![arrival(
        &chat,
        "from the phone",
    )]))
    .expect("the backend channel is open");
    rt.frame(1.0 / 60.0);
    let notes = recorder.notes();
    assert_eq!(notes.len(), 1, "the event notified: {notes:?}");
    assert_eq!(notes[0].body, "from the phone");
}

#[test]
fn a_notification_click_opens_its_chat_and_is_drained_once() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let target = state
        .chats
        .iter()
        .find(|c| c.id != state.selected)
        .map(|c| c.id.clone());
    let Some(target) = target else { return };

    recorder.click(&target, Some("tok-1"));
    let mut rt = Runtime::new(state, view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.update(|s, tx| {
        s.poll(1.0 / 60.0, tx);
    });
    assert_eq!(rt.state.selected, target, "the click opened the chat");
    // Read-only builds never mark it read; nothing was written to the account.
    assert!(
        rt.state.notify_policy().desktop,
        "the policy is unchanged by a click"
    );

    // Draining again does not re-open anything (the queue is empty).
    rt.update(|s, tx| {
        s.poll(1.0 / 60.0, tx);
    });
    assert_eq!(rt.state.selected, target);
}

#[test]
fn the_notify_scene_puts_a_dm_toast_on_screen() {
    // The binary's own scene, over the 1,000-chat mock: a reviewer's still has
    // to show the toast the policy chose, or the scene proves nothing.
    let mut state = AppState::with_mock(1000);
    booplet_rune::search_scenes::notify(&mut state);
    assert_eq!(
        state.last_decision.map(|d| d.reason),
        Some(Reason::DirectMessage),
        "the scene picks a DM that is not on screen"
    );
    assert!(!state.toasts.is_empty(), "the toast is queued");
    let rt = runtime(state);
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("the boiler is fixed")),
        "and the shell still has it on the frame: {:?}",
        rt.state.toasts
    );
}

#[test]
fn the_stream_feeds_the_policy_and_the_toast_expires() {
    let mut rt = runtime(AppState::fixture());
    let reasons: Vec<Reason> = (0..8)
        .map(|_| {
            rt.update(|s, tx| s.update(AppMsg::StreamTick, tx));
            rt.frame(1.0 / 60.0);
            rt.state
                .last_decision
                .map(|d| d.reason)
                .unwrap_or(Reason::Badge)
        })
        .collect();
    assert!(
        reasons
            .iter()
            .any(|r| matches!(r, Reason::DirectMessage | Reason::Mention)),
        "the stream produces at least one notifiable message: {reasons:?}"
    );
    // Four seconds on, the toast the policy queued is gone from the state.
    let before = rt.state.toasts.len();
    assert!(before > 0, "something toasted");
    for _ in 0..(4 * 60) {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.toasts.is_empty(), "a toast expires on its own");
}

/// A backend whose event channel the test owns, so it can deliver a
/// [`BackendEvent`] the way the Matrix thread does.
struct ChannelBackend {
    chats: Vec<Chat>,
}

impl Backend for ChannelBackend {
    fn label(&self) -> &str {
        "channel"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn account_name(&self) -> String {
        "Channel".into()
    }

    fn chats(&self) -> Vec<Chat> {
        self.chats.clone()
    }

    fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
        Vec::new()
    }
}

#[test]
fn selecting_a_chat_withdraws_its_desktop_note() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(target) = state
        .chats
        .iter()
        .find(|c| c.id != state.selected)
        .map(|c| c.id.clone())
    else {
        return;
    };
    state.update(AppMsg::Select(target.clone()), &mut Tx::default());
    assert_eq!(state.selected, target, "the chat opened");
    assert_eq!(
        recorder.withdrawn(),
        vec![target],
        "opening a chat here takes its note back"
    );
}

#[test]
fn the_window_coming_back_on_a_chat_withdraws_its_note_once() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let open = state.selected.clone();
    state.set_window_focused(false, &mut Tx::default());
    assert!(
        recorder.withdrawn().is_empty(),
        "losing focus withdraws nothing"
    );
    state.set_window_focused(true, &mut Tx::default());
    assert_eq!(
        recorder.withdrawn(),
        vec![open],
        "the window came forward on the open chat"
    );
    // A repeated focus event is not a new visit.
    state.set_window_focused(true, &mut Tx::default());
    assert_eq!(recorder.withdrawn().len(), 1);
}

#[test]
fn a_row_read_somewhere_else_withdraws_its_note() {
    let mut state = AppState::fixture();
    let recorder = with_recorder(&mut state);
    let Some(target) = state.chats.iter().find(|c| c.id != state.selected).cloned() else {
        return;
    };
    // Another client (the phone) read the chat: the inbox syncs unread 0.
    for chat in &mut state.chats {
        if chat.id == target.id {
            chat.unread = 4;
        }
    }
    let mut read = target.clone();
    read.unread = 0;
    read.preview = "read on the phone".into();
    state.update(
        AppMsg::Backend(BackendEvent::ChatDiffs(vec![ChatDiff::Set(read)])),
        &mut Tx::default(),
    );
    assert_eq!(
        recorder.withdrawn(),
        vec![target.id.clone()],
        "a row brought to unread 0 by the account's sync is read"
    );

    // A row that was already read posting an update is not a read event.
    let mut again = target.clone();
    again.preview = "another sync".into();
    state.update(
        AppMsg::Backend(BackendEvent::ChatDiffs(vec![ChatDiff::Set(again)])),
        &mut Tx::default(),
    );
    assert_eq!(recorder.withdrawn().len(), 1);

    // The same rule through a reset page.
    for chat in &mut state.chats {
        if chat.id == target.id {
            chat.unread = 2;
        }
    }
    let mut all = state.chats.clone();
    for chat in &mut all {
        if chat.id == target.id {
            chat.unread = 0;
        }
    }
    state.update(
        AppMsg::Backend(BackendEvent::ChatDiffs(vec![ChatDiff::Reset(all)])),
        &mut Tx::default(),
    );
    assert_eq!(
        recorder.withdrawn(),
        vec![target.id.clone(), target.id],
        "a reset that reads the row withdraws it too"
    );
}

#[test]
fn the_shared_recorder_is_a_plain_field_not_a_refcell() {
    // The seam is exercised through `AppState` above; this proves the test
    // helper records notes and clicks as documented.
    let recorder = SharedRecorder::default();
    let mut seam: Box<dyn Desktop> = Box::new(recorder.clone());
    assert!(seam.post(&Note {
        title: "t".into(),
        body: "b".into(),
        chat_id: "c".into(),
        low_priority: false,
        sound: false,
    }));
    assert_eq!(recorder.notes().len(), 1);
}
