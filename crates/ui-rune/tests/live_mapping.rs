#![cfg(not(feature = "live"))]

//! P8: incremental live timeline changes reach the Rune timeline.
//!
//! The mapping itself is tested over recorded JSON in
//! `crates/ui-model/tests/live_mapping.rs`; this file proves the UI half: a
//! `TimelineReset` paints the first page and every later `TimelineChanges`
//! batch is applied in place, so a sync never rebuilds the list.

use booplet_rune::AppState;
use booplet_rune::app::AppMsg;
use booplet_rune::timeline_rows;
use booplet_ui_model::backend::BackendEvent;
use booplet_ui_model::live_diff::{SourceDiff, TimelineChange, TimelineWindow};
use booplet_ui_model::live_map::{EventInput, Kind, MapContext, SendState};
use booplet_ui_model::model::{Media, MediaSpec, Msg, Network, Tick};
use rune::Tx;

fn text(id: &str, body: &str, sender: &str, own: bool) -> Msg {
    let mut msg = Msg::new(id, sender, body, own, 1_750_000_000 + id.len() as i64);
    if own {
        msg.tick = Tick::Sent;
    }
    msg
}

/// A plain message input at an explicit second, for the ordering test.
fn timed(id: &str, ts: i64) -> EventInput {
    EventInput {
        event_id: id.into(),
        sender_id: "@maya:beeper.com".into(),
        sender_name: Some("Maya".into()),
        avatar_url: None,
        own: false,
        timestamp_ms: ts * 1_000,
        kind: Kind::Message {
            content: serde_json::json!({"msgtype": "m.text", "body": id}),
            edited: false,
        },
        send_state: SendState::Sent,
        read_by_others: false,
        reactions: Vec::new(),
        reply: None,
    }
}

#[test]
fn app_state_applies_incremental_changes_without_rebuilding() {
    let mut state = AppState::fixture();
    let chat_id = state.selected.clone();
    let mut tx = Tx::default();

    let first = vec![
        text("$a", "hello", "Maya", false),
        text("$b", "hi", "You", true),
        text("$c", "how are you", "Maya", false),
    ];
    state.update(
        AppMsg::Backend(BackendEvent::TimelineReset {
            chat_id: chat_id.clone(),
            rows: first,
        }),
        &mut tx,
    );
    assert_eq!(state.timeline.len(), 3);

    // A sync batch: a new row, an edited body, a delivered tick and a removal.
    let mut edited = state.timeline[0].clone();
    edited.body = "hello again".into();
    edited.edited = true;
    let mut photo = text("$d", "", "Maya", false);
    photo.media = Media::Image;
    photo.media_spec = Some(MediaSpec::avatar("mxc://beeper.com/p"));
    state.update(
        AppMsg::Backend(BackendEvent::TimelineChanges {
            chat_id: chat_id.clone(),
            changes: vec![
                TimelineChange::Insert {
                    at: 3,
                    rows: vec![photo],
                },
                TimelineChange::Update { at: 0, msg: edited },
                TimelineChange::Tick {
                    event_id: "$b".into(),
                    tick: Tick::Delivered,
                },
                TimelineChange::Remove { at: 2, len: 1 },
            ],
        }),
        &mut tx,
    );

    let ids: Vec<&str> = state.timeline.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["$a", "$b", "$d"]);
    assert_eq!(state.timeline[0].body, "hello again");
    assert!(state.timeline[0].edited);
    assert_eq!(state.timeline[1].tick, Tick::Delivered);
    assert_eq!(state.timeline[2].media, Media::Image);
    assert!(state.timeline[2].media_spec.is_some());

    // A repair (a cleared event cache) replaces the list in one change.
    state.update(
        AppMsg::Backend(BackendEvent::TimelineChanges {
            chat_id,
            changes: vec![TimelineChange::Replace(vec![text(
                "$new",
                "after the repair",
                "Maya",
                false,
            )])],
        }),
        &mut tx,
    );
    assert_eq!(state.timeline.len(), 1);
    assert_eq!(state.timeline[0].id, "$new");
}

/// A bridge replay delivers yesterday's row after today's: it must join
/// yesterday's block, not start a second day section below today's messages.
#[test]
fn a_bridge_late_row_from_yesterday_joins_its_section() {
    let day = 1_700_006_400_i64.div_euclid(86_400);
    let ctx = MapContext::new("@me:beeper.com", Network::WhatsApp);
    let (mut window, first) = TimelineWindow::from_inputs(
        ctx,
        vec![
            timed("$y1", day * 86_400),
            timed("$y2", day * 86_400 + 60),
            timed("$today", (day + 1) * 86_400),
        ],
    );

    let mut state = AppState::fixture();
    let chat_id = state.selected.clone();
    let mut tx = Tx::default();
    state.update(
        AppMsg::Backend(BackendEvent::TimelineReset {
            chat_id: chat_id.clone(),
            rows: first,
        }),
        &mut tx,
    );
    let changes = window.apply(SourceDiff::PushBack {
        value: timed("$late", day * 86_400 + 30),
    });
    assert!(!changes.is_empty());
    state.update(
        AppMsg::Backend(BackendEvent::TimelineChanges { chat_id, changes }),
        &mut tx,
    );

    let ids: Vec<&str> = state.timeline.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(
        ids,
        ["$y1", "$late", "$y2", "$today"],
        "the late row belongs above today's block"
    );
    let dividers: Vec<&str> = (0..state.timeline.len())
        .filter(|&index| timeline_rows::plan(&state.timeline, index).day)
        .map(|index| state.timeline[index].id.as_str())
        .collect();
    assert_eq!(
        dividers,
        ["$y1", "$today"],
        "one divider per local day, not a second Yesterday"
    );
    let ts: Vec<i64> = state.timeline.iter().map(|row| row.ts).collect();
    assert!(ts.windows(2).all(|pair| pair[0] <= pair[1]), "{ts:?}");
}

/// booplet-clu / booplet-jyi at the UI boundary: the model never emits a
/// divider row, and rows arriving while the chat is open are never new (the
/// visit decides its unread set at load). Sending clearing it is covered by
/// `unread_divider.rs`.
#[test]
fn the_new_messages_divider_never_covers_an_arrival() {
    let ctx = MapContext::new("@me:beeper.com", Network::WhatsApp);
    let mut marker = timed("marker", 0);
    marker.kind = Kind::ReadMarker;
    let mut status = timed("$status", 1_750_000_000);
    status.kind = Kind::SendStatus {
        target: "$a".into(),
        tick: Tick::Sent,
    };
    let mut own = timed("$m", 1_750_000_060);
    own.own = true;
    own.sender_id = "@me:beeper.com".into();

    let (mut window, first) =
        TimelineWindow::from_inputs(ctx, vec![timed("$a", 1_750_000_000), marker, status]);
    let mut state = AppState::fixture();
    let chat_id = state.selected.clone();
    let mut tx = Tx::default();
    state.update(
        AppMsg::Backend(BackendEvent::TimelineReset {
            chat_id: chat_id.clone(),
            rows: first,
        }),
        &mut tx,
    );
    let marker_rows = |state: &AppState| {
        state
            .timeline
            .iter()
            .filter(|row| row.body == "New messages")
            .count()
    };
    assert_eq!(marker_rows(&state), 0, "nothing visible below the marker");

    // The send appends the echo and then its delivery report after the
    // marker's source position. The divider must not appear below them.
    for value in [own, {
        let mut status = timed("$status2", 1_750_000_060);
        status.kind = Kind::SendStatus {
            target: "$m".into(),
            tick: Tick::Delivered,
        };
        status
    }] {
        let changes = window.apply(SourceDiff::PushBack { value });
        state.update(
            AppMsg::Backend(BackendEvent::TimelineChanges {
                chat_id: chat_id.clone(),
                changes,
            }),
            &mut tx,
        );
    }
    let ids: Vec<&str> = state.timeline.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["$a", "$m"]);
    assert_eq!(marker_rows(&state), 0);

    // A message that arrives while the chat is open is not new: the visit's
    // unread set was decided when the page loaded.
    let changes = window.apply(SourceDiff::PushBack {
        value: timed("$b", 1_750_000_120),
    });
    state.update(
        AppMsg::Backend(BackendEvent::TimelineChanges {
            chat_id: chat_id.clone(),
            changes,
        }),
        &mut tx,
    );
    let ids: Vec<&str> = state.timeline.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["$a", "$m", "$b"]);
    assert_eq!(marker_rows(&state), 0, "an arrival is never new");
    assert_eq!(state.timeline, window.rows());

    // Our own reply is read and still adds nothing.
    let changes = window.apply(SourceDiff::PushBack {
        value: {
            let mut reply = timed("$m2", 1_750_000_180);
            reply.own = true;
            reply.sender_id = "@me:beeper.com".into();
            reply
        },
    });
    state.update(
        AppMsg::Backend(BackendEvent::TimelineChanges { chat_id, changes }),
        &mut tx,
    );
    assert_eq!(marker_rows(&state), 0);
    assert_eq!(state.timeline, window.rows());
}

#[test]
fn changes_for_another_chat_are_ignored() {
    let mut state = AppState::fixture();
    let before = state.timeline.len();
    state.update(
        AppMsg::Backend(BackendEvent::TimelineChanges {
            chat_id: "!some-other-room:beeper.com".into(),
            changes: vec![TimelineChange::Replace(vec![text(
                "$x", "nope", "Maya", false,
            )])],
        }),
        &mut Tx::default(),
    );
    assert_eq!(state.timeline.len(), before);
}
