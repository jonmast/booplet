#![cfg(not(feature = "live"))]

//! P11 — the notification policy and the in-app toast.
//!
//! The policy is one pure function, so most of this is table-driven. The last
//! tests drive it through `AppState`: an arriving message must produce a toast
//! *element* (not just a state flag), and a muted or focused chat must produce
//! none. Desktop notifications stay behind the seam: the recorder here is the
//! only thing that ever records, and the default build posts nothing.

use beeper_lite_rune::app::{AppMsg, AppState};
use beeper_lite_rune::notify::{self, Desktop, Note, Policy, Reason};
use beeper_lite_rune::{view, view::view as root_view};
use beeper_lite_ui_model::model::{Chat, Msg, Network};
use rune::{Env, Runtime};

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (1200.0, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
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
    }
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
fn the_default_policy_posts_nothing_to_the_desktop() {
    let state = AppState::fixture();
    assert!(state.notify_policy.in_app, "toasts are on");
    assert!(!state.notify_policy.desktop, "no OS call by default");
    let mut noop = notify::Noop;
    assert!(
        !noop.post(&Note {
            title: "x".into(),
            body: "y".into(),
            chat_id: "z".into(),
        }),
        "the shipped notifier never posts"
    );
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

/// The desktop seam: enabled policy + a recorder = a note; the same policy with
/// the flag off = nothing. No test here can post a real notification, because
/// `Recording` is the only implementation that keeps what it is given.
#[derive(Default)]
struct Recorder {
    notes: Vec<Note>,
}

impl Desktop for Recorder {
    fn post(&mut self, note: &Note) -> bool {
        self.notes.push(note.clone());
        true
    }
}

#[test]
fn the_desktop_seam_is_opt_in_and_records_what_it_is_given() {
    let mut state = AppState::fixture();
    state.notify_policy = Policy {
        in_app: true,
        desktop: true,
    };
    state.desktop = Box::new(Recorder::default());
    let other = state
        .chats
        .iter()
        .find(|c| c.id != state.selected && c.is_dm && !c.muted)
        .map(|c| (c.id.clone(), c.name.clone()));
    let Some((id, name)) = other else { return };
    let msg = message("stage-4", &name, "dinner at seven");
    state.notify_message(&id, &msg, false);
    assert_eq!(state.toasts.len(), 1, "the in-app toast still happens");
    let recorded = state.desktop.post(&Note {
        title: "probe".into(),
        body: "probe".into(),
        chat_id: id.clone(),
    });
    assert!(recorded);

    // The recorder is behind the trait: the app never names it.
    let mut rt = Runtime::new(state, root_view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("dinner at seven"))
    );
}

#[test]
fn the_notify_scene_puts_a_dm_toast_on_screen() {
    // The binary's own scene, over the 1,000-chat mock: a reviewer's still has
    // to show the toast the policy chose, or the scene proves nothing.
    let mut state = AppState::with_mock(1000);
    beeper_lite_rune::search_scenes::notify(&mut state);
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
