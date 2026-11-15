//! P8: incremental live timeline changes reach the Rune timeline.
//!
//! The mapping itself is tested over recorded JSON in
//! `crates/ui-model/tests/live_mapping.rs`; this file proves the UI half: a
//! `TimelineReset` paints the first page and every later `TimelineChanges`
//! batch is applied in place, so a sync never rebuilds the list.

use beeper_lite_rune::AppState;
use beeper_lite_rune::app::AppMsg;
use beeper_lite_ui_model::backend::BackendEvent;
use beeper_lite_ui_model::live_diff::TimelineChange;
use beeper_lite_ui_model::model::{Media, MediaSpec, Msg, Tick};
use rune::Tx;

fn text(id: &str, body: &str, sender: &str, own: bool) -> Msg {
    let mut msg = Msg::new(id, sender, body, own, 1_750_000_000 + id.len() as i64);
    if own {
        msg.tick = Tick::Sent;
    }
    msg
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
