#![cfg(not(feature = "live"))]

//! The timeline's visible behaviour, driven in process: cross-bubble selection,
//! reactions, edit/delete, reply jumps, the scrollbar, link cards, the tick
//! walk, gallery collapsing and the variable-height row measurement.
//!
//! Everything runs on the mock fixtures (`timeline_fixtures`) with no display,
//! no session and no network. Pointer input goes through the same path a real
//! window uses (`pointer_move`/`pointer_down`/`pointer_up`), so a press that a
//! person could not make cannot pass here either.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{
    LinkCardKey, MediaKey, MessageBodyKey, MessageBubbleKey, MessageRowKey, MsgActionKey,
    MsgActionsKey, ReactionPillKey, ReplyQuoteKey, ScrollThumbKey, ScrollTrackKey, TicksKey,
    TimelineKey, VoiceWaveKey,
};
use booplet_rune::timeline_fixtures as fx;
use booplet_rune::{view, view::view as root_view};
use booplet_ui_model::model::{Media, Msg, Tick};
use rune::{Env, Runtime};

const NOW: i64 = 1_763_251_200;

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

/// Apply a message the way a handler would: mutate, then commit the frame the
/// view is rebuilt in (a bare `state.update` would leave the last frame drawn).
fn apply(rt: &mut Runtime<AppState>, msg: AppMsg) {
    rt.update(|s, tx| s.update(msg, tx));
    rt.frame(1.0 / 60.0);
}

fn settle(rt: &mut Runtime<AppState>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 60.0);
    }
}

fn centre(rt: &Runtime<AppState>, key: &str) -> Option<(f32, f32)> {
    let (r, _) = rt.presented(key)?;
    Some((r[0] + r[2] * 0.5, r[1] + r[3] * 0.5))
}

/// A press at `(x, y)` that ends where it began: a click, not a drag.
fn click(rt: &mut Runtime<AppState>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

fn click_key(rt: &mut Runtime<AppState>, key: &str) -> bool {
    let Some((x, y)) = centre(rt, key) else {
        return false;
    };
    // A row scrolled under the composer is presented but covered; pressing its
    // centre would land on the composer, so the test waits it into view first.
    let chat = rt.state.selected.clone();
    let Some((viewport, _)) = rt.presented(TimelineKey::new(&chat).as_str()) else {
        return false;
    };
    if y < viewport[1] + 2.0 || y > viewport[1] + viewport[3] - 2.0 {
        return false;
    }
    click(rt, x, y);
    true
}

fn body_of(rt: &Runtime<AppState>, id: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(MessageBodyKey::new(id).as_str()))
        .and_then(|e| e.text)
}

/// What `key` is painted at: a hover-revealed bar is always mounted, so its
/// visibility is its opacity, never its presence.
fn opacity(rt: &Runtime<AppState>, key: &str) -> f32 {
    rt.elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .map_or(-1.0, |e| e.opacity)
}

/// Move the pointer to the centre of `key` and draw the frame that follows.
fn hover_key(rt: &mut Runtime<AppState>, key: &str) {
    let r = rt
        .presented(key)
        .unwrap_or_else(|| panic!("{key} is not on screen"))
        .0;
    rt.pointer_move(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_drag_selects_across_two_bubbles_and_copies_both() {
    let mut rt = runtime(fx::text_block(NOW), (1000.0, 800.0));
    let first = rt
        .presented(MessageBodyKey::new("sel-1").as_str())
        .expect("the first body is mounted")
        .0;
    let third = rt
        .presented(MessageBodyKey::new("sel-3").as_str())
        .expect("the third body is mounted")
        .0;

    // Drag from inside the first bubble's text to the end of the third one.
    let (x0, y0) = (first[0] + 1.0, first[1] + first[3] * 0.5);
    let (x1, y1) = (third[0] + third[2] - 1.0, third[1] + third[3] * 0.5);
    rt.pointer_move(x0, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x0, y0);
    for k in 1..=6 {
        let t = k as f32 / 6.0;
        rt.pointer_move(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x1, y1);
    rt.frame(1.0 / 60.0);

    let text = rt.selected_text().unwrap_or_default();
    assert!(
        text.contains("first bubble text"),
        "the selection starts in the first bubble: {text:?}"
    );
    assert!(
        text.contains("third bubble text"),
        "the selection crosses into the third bubble: {text:?}"
    );
    assert!(
        text.lines().count() >= 3,
        "a group selection joins the bubbles with newlines: {text:?}"
    );
    // The middle bubble is selected whole, so its body is in the copy too.
    assert!(
        text.contains("radiator"),
        "the middle bubble is inside the range"
    );
}

#[test]
fn a_reaction_toggles_its_count_and_stays_mounted() {
    let mut rt = runtime(fx::reactions(NOW), (1000.0, 800.0));
    let key = ReactionPillKey::new("react-1-❤️");
    assert!(
        rt.presented(key.as_str()).is_some(),
        "the seeded reaction is drawn"
    );
    let msg = |rt: &Runtime<AppState>| {
        rt.state
            .timeline
            .iter()
            .find(|m| m.id == "react-1")
            .and_then(|m| m.reactions.first().cloned())
    };
    assert_eq!(msg(&rt).map(|r| (r.count, r.mine)), Some((3, true)));

    assert!(click_key(&mut rt, key.as_str()));
    settle(&mut rt, 10);
    assert_eq!(
        msg(&rt).map(|r| (r.count, r.mine)),
        Some((2, false)),
        "pressing my own reaction removes it"
    );
    assert!(
        rt.presented(key.as_str()).is_some(),
        "the pill stays mounted at its new count"
    );

    assert!(click_key(&mut rt, key.as_str()));
    settle(&mut rt, 10);
    assert_eq!(msg(&rt).map(|r| (r.count, r.mine)), Some((3, true)));
}

#[test]
fn the_reaction_overflow_chip_expands_and_folds() {
    let mut rt = runtime(fx::reactions(NOW), (1000.0, 800.0));
    let more = booplet_rune::keys::ReactionMoreKey::new("react-3");
    let hidden = ReactionPillKey::new("react-3-🚀"); // the seventh pill
    assert!(
        rt.presented(hidden.as_str()).is_none(),
        "only four pills are drawn before expanding"
    );
    assert!(click_key(&mut rt, more.as_str()));
    settle(&mut rt, 10);
    assert!(
        rt.presented(hidden.as_str()).is_some(),
        "the chip reveals the rest"
    );
    assert!(click_key(&mut rt, more.as_str()));
    settle(&mut rt, 60);
    assert!(
        !rt.elements()
            .into_iter()
            .any(|e| { e.key.as_deref() == Some(hidden.as_str()) && !e.exiting }),
        "and folds them back"
    );
}

#[test]
fn an_edit_updates_the_body_and_marks_it() {
    let mut rt = runtime(fx::text_block(NOW), (1000.0, 800.0));
    apply(&mut rt, AppMsg::EditMessage("sel-2".into()));
    assert!(
        rt.state.mode.is_some(),
        "the composer is in edit mode for that message"
    );
    rt.state.composer.text = "the kitchen is smaller than I remembered".into();
    apply(&mut rt, AppMsg::Submit);
    settle(&mut rt, 10);

    let msg = rt
        .state
        .timeline
        .iter()
        .find(|m| m.id == "sel-2")
        .cloned()
        .expect("the row is still there");
    assert_eq!(msg.body, "the kitchen is smaller than I remembered");
    assert!(msg.edited, "the edited label is set");
    assert!(rt.state.mode.is_none(), "edit mode ended");
    assert_eq!(
        body_of(&rt, "sel-2").as_deref(),
        Some("the kitchen is smaller than I remembered"),
        "the bubble draws the new body"
    );
    // The other rows are untouched: an id lookup can never edit the wrong one.
    assert_eq!(body_of(&rt, "sel-1").as_deref(), Some("first bubble text"));
}

#[test]
fn deleting_a_message_locally_keeps_its_slot_and_loses_its_content() {
    let mut rt = runtime(fx::text_block(NOW), (1000.0, 800.0));
    let before = rt
        .presented(MessageRowKey::new("sel-2").as_str())
        .map(|p| p.0[3]);
    apply(&mut rt, AppMsg::DeleteLocally("sel-2".into()));
    settle(&mut rt, 24);

    let msg = rt
        .state
        .timeline
        .iter()
        .find(|m| m.id == "sel-2")
        .cloned()
        .expect("the row keeps its place in the timeline");
    assert!(msg.redacted);
    assert!(msg.body.is_empty(), "the body is gone");
    assert!(
        !rt.elements().into_iter().any(|e| {
            e.key.as_deref() == Some(MessageBodyKey::new("sel-2").as_str()) && !e.exiting
        }),
        "no selectable body is drawn for a deleted message"
    );
    let after = rt
        .presented(MessageRowKey::new("sel-2").as_str())
        .map(|p| p.0[3]);
    assert!(
        after.is_some() && after < before,
        "the row shrinks: {before:?} -> {after:?}"
    );
    let placeholder = rt.elements().into_iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t.contains("deleted a message"))
    });
    assert!(placeholder, "the placeholder says who deleted it");
    // A missing id is a no-op, not a different row's delete.
    apply(&mut rt, AppMsg::DeleteLocally("nope".into()));
    assert_eq!(rt.state.timeline.len(), 3);
}

#[test]
fn rows_are_measured_from_their_content_not_a_fixed_height() {
    let rows = fx::text_block(NOW);
    let mut wide = runtime(rows.clone(), (1200.0, 900.0));
    settle(&mut wide, 4);
    let body = |rt: &Runtime<AppState>, id: &str| {
        rt.presented(MessageBodyKey::new(id).as_str())
            .expect("a body is mounted")
            .0
    };
    let short = body(&wide, "sel-1")[3];
    let long = body(&wide, "sel-2")[3];
    assert!(
        long > short + 20.0,
        "the paragraph measures taller than the one-liner: {long} vs {short}"
    );
    assert_eq!(short, long / (long / short), "sanity");

    // Narrower means more wraps: the same text measures taller.
    let mut narrow = runtime(rows, (420.0, 900.0));
    settle(&mut narrow, 4);
    let long_narrow = body(&narrow, "sel-2")[3];
    assert!(
        long_narrow > long + 8.0,
        "the narrow layout rewraps taller: {long_narrow} vs {long}"
    );
    // The rows themselves follow their content.
    let row_narrow = narrow
        .presented(MessageRowKey::new("sel-2").as_str())
        .expect("long row")
        .0[3];
    let row_wide = wide
        .presented(MessageRowKey::new("sel-2").as_str())
        .expect("long row")
        .0[3];
    assert!(row_narrow > row_wide);

    // A media row reserves its picture's box, so it is taller than text.
    let mut media = runtime(fx::media(NOW), (1000.0, 900.0));
    settle(&mut media, 4);
    let image = media
        .presented(booplet_rune::keys::MatchedPhotoKey::new("media-9").as_str())
        .expect("the portrait tile")
        .0[3];
    assert!(image > 120.0, "an image tile reserves its height: {image}");
}

#[test]
fn a_reply_quote_jumps_to_its_original_and_rings_it() {
    use booplet_ui_model::model::ReplyRef;
    // Forty rows above the reply, so the original is far outside the mounted
    // window while the replying row sits at the bottom, where the timeline opens.
    let mut rows = Vec::new();
    for k in 0..40 {
        rows.push(Msg::new(
            format!("before-{k}"),
            "Tom Okafor",
            format!("older message {k}"),
            false,
            NOW - 3_600 - 60 * (40 - k),
        ));
    }
    let mut answer = Msg::new("answer", "You", "got it", true, NOW);
    answer.reply = Some(ReplyRef {
        sender: "Tom Okafor".into(),
        excerpt: "older message 0".into(),
        event_id: Some("before-0".into()),
    });
    rows.push(answer);

    let mut rt = runtime(rows, (1000.0, 600.0));
    settle(&mut rt, 6);
    let viewport = rt
        .presented(TimelineKey::new(&rt.state.selected).as_str())
        .expect("the timeline viewport")
        .0;
    let before = rt
        .presented(MessageRowKey::new("before-0").as_str())
        .map(|p| p.0);
    assert!(
        before.is_none_or(|r| r[1] + r[3] < viewport[1] + 1.0),
        "the original is above the viewport before the jump: {before:?} in {viewport:?}"
    );

    assert!(click_key(&mut rt, ReplyQuoteKey::new("answer").as_str()));
    settle(&mut rt, 30);
    assert_eq!(
        rt.state.flash.as_deref(),
        Some("before-0"),
        "the jumped-to message is the one that rings"
    );
    let row = rt
        .presented(MessageRowKey::new("before-0").as_str())
        .expect("the original is mounted after the jump")
        .0;
    let viewport = rt
        .presented(TimelineKey::new(&rt.state.selected).as_str())
        .expect("the timeline viewport")
        .0;
    assert!(
        row[1] >= viewport[1] - 1.0 && row[1] + row[3] <= viewport[1] + viewport[3] + 1.0,
        "the original lands inside the viewport: row {row:?} in {viewport:?}"
    );
    // The ring fades on its own.
    settle(&mut rt, 120);
    assert_eq!(rt.state.flash, None, "the ring clears after a moment");
}

#[test]
fn a_reply_to_something_unloaded_toasts_instead_of_jumping_wrong() {
    let mut rt = runtime(fx::replies(NOW), (1000.0, 800.0));
    // A quote whose excerpt matches nothing in the loaded page.
    let mut orphan = Msg::new("orphan", "You", "reply to the void", true, NOW);
    orphan.reply = Some(booplet_ui_model::model::ReplyRef {
        sender: "Nobody".into(),
        excerpt: "not in this page".into(),
        event_id: None,
    });
    rt.state.timeline.push(orphan);
    rt.invalidate();
    settle(&mut rt, 40);
    assert!(click_key(&mut rt, ReplyQuoteKey::new("orphan").as_str()));
    settle(&mut rt, 6);
    assert_eq!(rt.state.flash, None, "nothing was jumped to");
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("not in the loaded history")),
        "the reader is told why: {:?}",
        rt.state.toasts
    );
}

#[test]
fn the_scrollbar_thumb_is_proportional_and_drags() {
    // Enough rows to overflow a short window.
    let mut rows = fx::text_block(NOW);
    for k in 0..20 {
        rows.push(Msg::new(
            format!("pad-{k}"),
            "Maya Chen",
            format!("padding line {k}"),
            false,
            NOW + 10 + k,
        ));
    }
    let mut rt = runtime(rows, (1000.0, 420.0));
    settle(&mut rt, 6);

    let track = rt
        .presented(ScrollTrackKey::raw().as_str())
        .expect("the scrollbar gutter is mounted")
        .0;
    let thumb = rt
        .presented(ScrollThumbKey::raw().as_str())
        .expect("the thumb is mounted")
        .0;
    assert!(
        thumb[3] > 8.0,
        "the thumb has a grabbable height: {thumb:?}"
    );
    assert!(
        thumb[3] < track[3],
        "the thumb is a fraction of the track: {} of {}",
        thumb[3],
        track[3]
    );

    // The timeline opens at its end, so the offset starts at its maximum.
    let at_end = rt.state.scroll_at.get()[0];
    assert!(at_end > 100.0, "the list opens at its end: {at_end}");
    let x = track[0] + track[2] * 0.5;
    // A drag from the top of the gutter to the bottom walks the list back up
    // and down again; each step is a `scroll_to_instant` on the viewport.
    let y0 = track[1] + 2.0;
    rt.pointer_move(x, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y0);
    settle(&mut rt, 2);
    let at_top = rt.state.scroll_at.get()[0];
    assert!(
        at_top < at_end * 0.5,
        "pressing the top of the bar scrolls to the start: {at_end} -> {at_top}"
    );
    let thumb_top = rt
        .presented(ScrollThumbKey::raw().as_str())
        .expect("the thumb is still mounted")
        .0;
    assert!(
        thumb_top[1] < thumb[1] - 4.0,
        "the thumb follows the offset up: {} -> {}",
        thumb[1],
        thumb_top[1]
    );

    let bottom = track[1] + track[3] - 2.0;
    for k in 1..=6 {
        rt.pointer_move(x, y0 + (bottom - y0) * k as f32 / 6.0);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x, bottom);
    settle(&mut rt, 4);
    let back = rt.state.scroll_at.get()[0];
    assert!(
        back > at_end * 0.9,
        "dragging to the bottom returns to the end: {back} of {at_end}"
    );
}

#[test]
fn a_link_card_and_an_inline_link_ask_the_system_to_open_the_url() {
    let mut rt = runtime(fx::links(NOW), (1000.0, 800.0));
    // The card.
    assert!(click_key(&mut rt, LinkCardKey::new("link-1").as_str()));
    let opened = rt.take_url_requests();
    assert_eq!(
        opened,
        vec!["https://example.com/balcony-guide".to_string()],
        "the card opens its canonical URL"
    );

    // The inline link in the third bubble's body.
    let body = rt
        .presented(MessageBodyKey::new("link-3").as_str())
        .expect("the body with a bare URL")
        .0;
    // The URL sits at the end of the line; press its last few points.
    click(&mut rt, body[0] + body[2] - 30.0, body[1] + body[3] * 0.5);
    let opened = rt.take_url_requests();
    assert!(
        opened.iter().any(|u| u == "https://example.com/plain"),
        "an inline link opens too: {opened:?}"
    );
}

#[test]
fn hovering_a_message_reveals_its_bar_without_a_press() {
    let mut rt = runtime(fx::group(NOW), (1000.0, 800.0));
    settle(&mut rt, 12);
    let bar = MsgActionsKey::new("group-1");
    assert_eq!(opacity(&rt, bar.as_str()), 0.0, "the bar rests hidden");
    assert_eq!(rt.state.actions_msg, None, "and no state says otherwise");

    // Hover is paint-only and out of flow: showing the bar must not re-flow the
    // list, which is what made a press or a selection drag land on the wrong
    // message when the bar mounted in flow.
    let below = rt
        .presented(MessageRowKey::new("group-2").as_str())
        .expect("the next row")
        .0;
    let commits = rt.stats.commits;
    hover_key(&mut rt, MessageBodyKey::new("group-1").as_str());
    assert_eq!(
        rt.stats.commits, commits,
        "hovering a message must not commit the view"
    );
    assert_eq!(
        opacity(&rt, bar.as_str()),
        1.0,
        "hover shows the bar with no press"
    );
    assert_eq!(
        rt.state.actions_msg, None,
        "a hover reveal is paint, not state"
    );
    assert_eq!(
        rt.presented(MessageRowKey::new("group-2").as_str())
            .expect("the next row")
            .0,
        below,
        "the bar takes no layout space: nothing below it moves"
    );

    // Moving away hides it again, and the window comes to rest drawing nothing.
    rt.pointer_move(160.0, 400.0);
    settle(&mut rt, 12);
    assert!(
        opacity(&rt, bar.as_str()) <= 0.01,
        "leaving hides the bar: {}",
        opacity(&rt, bar.as_str())
    );
    assert!(!rt.animating, "and it comes to rest");
}

#[test]
fn the_bar_stays_shown_while_the_pointer_moves_onto_it() {
    let mut rt = runtime(fx::group(NOW), (1000.0, 800.0));
    settle(&mut rt, 12);
    let bar = MsgActionsKey::new("group-1");
    hover_key(&mut rt, MessageBodyKey::new("group-1").as_str());
    settle(&mut rt, 2);
    assert_eq!(opacity(&rt, bar.as_str()), 1.0, "the hover shows it");

    // The bar floats inside its own row's box, so moving onto it is not a leave.
    hover_key(&mut rt, bar.as_str());
    settle(&mut rt, 2);
    assert_eq!(
        opacity(&rt, bar.as_str()),
        1.0,
        "the pointer on the bar keeps its message hovered"
    );
    assert_eq!(rt.state.actions_msg, None, "still no state involved");
}

#[test]
fn a_press_on_a_bubble_pins_its_actions_and_reply_starts_the_composer_mode() {
    let mut rt = runtime(fx::group(NOW), (1000.0, 800.0));
    let (x, y) = centre(&rt, MessageBodyKey::new("group-1").as_str()).expect("the body");
    click(&mut rt, x, y);
    assert_eq!(
        rt.state.actions_msg.as_deref(),
        Some("group-1"),
        "a click on a bubble pins its actions"
    );
    let bar = MsgActionsKey::new("group-1");
    settle(&mut rt, 6);
    assert_eq!(
        opacity(&rt, bar.as_str()),
        1.0,
        "the pinned bar rests shown"
    );
    assert!(
        rt.presented(MsgActionKey::new("group-1-reply").as_str())
            .is_some(),
        "the reply affordance is mounted"
    );

    assert!(click_key(
        &mut rt,
        MsgActionKey::new("group-1-reply").as_str()
    ));
    settle(&mut rt, 6);
    let mode = rt.state.mode.clone().expect("reply mode");
    assert_eq!(mode.label(), "Replying to");
    assert_eq!(mode.headline(), "Maya Chen");
    assert!(mode.detail().contains("we're outside"));

    // A second click on the bubble unpins it; a pinned bar is state, so it
    // stays shown wherever the pointer goes until it is dismissed.
    let (x, y) = centre(&rt, MessageBodyKey::new("group-1").as_str()).expect("the body");
    click(&mut rt, x, y);
    assert_eq!(rt.state.actions_msg, None);
    rt.pointer_move(160.0, 400.0);
    // Taking `group_opacity` back on is a rest change on the element's own
    // motion (a spring), so it settles well after the 0.1 s hover fade.
    settle(&mut rt, 60);
    assert!(
        opacity(&rt, bar.as_str()) <= 0.01,
        "and it rests hidden: {}",
        opacity(&rt, bar.as_str())
    );
}

#[test]
fn an_unseen_bar_takes_no_press() {
    // The bar rests at zero opacity. A press that arrives without a hover (the
    // pointer resting elsewhere, as after a scroll) must reach the row or the
    // bubble, never an invisible button.
    let mut rt = runtime(fx::group(NOW), (1000.0, 800.0));
    settle(&mut rt, 12);
    rt.pointer_move(160.0, 400.0);
    settle(&mut rt, 12);
    let bar = MsgActionsKey::new("group-1");
    assert!(opacity(&rt, bar.as_str()) <= 0.01, "the bar rests hidden");
    let (x, y) =
        centre(&rt, MsgActionKey::new("group-1-reply").as_str()).expect("the reply button");
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.mode.is_none(),
        "an unseen reply button must not start a reply"
    );
}

#[test]
fn a_hovered_bar_sits_on_its_bubble_and_never_covers_the_text() {
    // The bar rides the bubble's top-right corner: attached to the bubble, but
    // above the body's first line, so hovering a message cannot take a
    // selection drag's endpoint. A long bubble reaches its cap here, which is
    // the tight case, and the group fixture has short bubbles on both sides.
    let mut rows = fx::text_block(NOW);
    rows.extend(fx::group(NOW));
    let rt = runtime(rows, (1000.0, 1200.0));
    for id in ["sel-1", "sel-2", "sel-3", "group-1", "group-2", "group-7"] {
        let body = rt
            .presented(MessageBodyKey::new(id).as_str())
            .unwrap_or_else(|| panic!("{id} body"))
            .0;
        let bubble = rt
            .presented(MessageBubbleKey::new(id).as_str())
            .unwrap_or_else(|| panic!("{id} bubble"))
            .0;
        let bar = rt
            .presented(MsgActionsKey::new(id).as_str())
            .unwrap_or_else(|| panic!("{id} bar"))
            .0;
        assert!(
            bar[1] + bar[3] <= body[1] + 0.5,
            "{id}: the bar {bar:?} covers the body {body:?}"
        );
        assert!(
            bar[1] < bubble[1] && bar[1] + bar[3] > bubble[1],
            "{id}: the bar {bar:?} straddles the bubble's top edge {bubble:?}"
        );
        let right = bubble[0] + bubble[2];
        assert!(
            bar[0] + bar[2] <= right && bar[0] + bar[2] >= right - 16.0,
            "{id}: the bar {bar:?} hangs off the bubble's right corner {bubble:?}"
        );
    }
}

#[test]
fn the_bars_react_control_opens_the_picker_instead_of_sending_a_heart() {
    let mut rt = runtime(fx::group(NOW), (1000.0, 800.0));
    rt.state.actions_msg = Some("group-1".into());
    rt.invalidate();
    settle(&mut rt, 6);
    let before = rt
        .state
        .timeline
        .iter()
        .find(|m| m.id == "group-1")
        .map(|m| m.reactions.clone());
    assert!(click_key(
        &mut rt,
        MsgActionKey::new("group-1-react").as_str()
    ));
    settle(&mut rt, 6);
    assert_eq!(rt.state.menus.picker.as_deref(), Some("group-1"));
    assert_eq!(
        rt.state
            .timeline
            .iter()
            .find(|m| m.id == "group-1")
            .map(|m| m.reactions.clone()),
        before,
        "opening the picker reacts with nothing"
    );
}

#[test]
fn a_failed_send_offers_a_retry_that_walks_the_ticks_again() {
    let mut rt = runtime(fx::states(NOW), (1000.0, 800.0));
    let failed = |rt: &Runtime<AppState>| {
        rt.state
            .timeline
            .iter()
            .find(|m| m.id == "state-8")
            .map(|m| m.tick)
    };
    assert_eq!(failed(&rt), Some(Tick::Failed));
    assert!(click_key(&mut rt, TicksKey::new("state-8").as_str()));
    settle(&mut rt, 4);
    assert_eq!(
        failed(&rt),
        Some(Tick::Sending),
        "the retry restarts at the pending clock"
    );
    settle(&mut rt, 20);
    assert_eq!(failed(&rt), Some(Tick::Sent), "then the sent check");
    settle(&mut rt, 40);
    assert_eq!(failed(&rt), Some(Tick::Delivered));
    settle(&mut rt, 60);
    assert_eq!(failed(&rt), Some(Tick::Read));
}

#[test]
fn a_heic_row_reserves_its_container_aspect() {
    let mut rt = runtime(fx::heic(NOW), (1000.0, 1200.0));
    settle(&mut rt, 6);
    let tile = rt
        .presented(booplet_rune::keys::MatchedPhotoKey::new("heic-2").as_str())
        .expect("the HEIC tile is mounted")
        .0;
    let aspect = tile[3] / tile[2];
    let want = 3024.0 / 4032.0;
    assert!(
        (aspect - want).abs() < 0.05,
        "the placeholder keeps the photo's aspect: {aspect} vs {want}"
    );
    // The container probe reads the same size from the fixture's own bytes.
    let probe = booplet_rune::timeline_heic::probe(include_bytes!("fixtures/tiny.heic"))
        .expect("the fixture probes");
    assert_eq!((probe.width, probe.height), (24, 16));
}

#[test]
fn a_gallery_draws_one_grid_and_collapses_its_members() {
    let mut rt = runtime(fx::media(NOW), (1000.0, 900.0));
    settle(&mut rt, 6);
    let leader = rt
        .presented(MediaKey::new("media-2-0").as_str())
        .expect("the gallery leader draws its first tile")
        .0;
    assert!(leader[2] > 40.0 && leader[3] > 40.0);
    // The two collapsed members keep their virtual row (so the list's indices
    // stay stable) but draw no height of their own.
    for id in ["media-3", "media-4"] {
        let row = rt
            .presented(MessageRowKey::new(id).as_str())
            .expect("the collapsed row still exists");
        assert!(
            row.0[3] < 1.0,
            "{id} is drawn by the leader's grid, not as its own bubble: {}",
            row.0[3]
        );
    }
    // The grid still has one pressable tile per message, each keyed by its own
    // id and its place in the grid.
    assert!(
        rt.presented(MediaKey::new("media-3-1").as_str()).is_some(),
        "the collapsed member's tile is drawn inside the grid"
    );
    assert!(
        rt.presented(MediaKey::new("media-4-2").as_str()).is_some(),
        "and the third cell is the third message"
    );
}

#[test]
fn a_media_row_is_never_a_stray_bubble_for_a_voice_note() {
    let mut rt = runtime(fx::media(NOW), (1000.0, 900.0));
    settle(&mut rt, 6);
    let voice = rt
        .state
        .timeline
        .iter()
        .find(|m| m.media == Media::Voice)
        .map(|m| m.id.clone())
        .expect("the fixture has a voice note");
    assert!(
        rt.presented(booplet_rune::keys::VoiceWaveKey::new(&voice).as_str())
            .is_some(),
        "the waveform is drawn"
    );
    // A voice note has no photo tile, so neither tile key may claim it.
    assert!(
        rt.presented(booplet_rune::keys::MatchedPhotoKey::new(&voice).as_str())
            .is_none()
    );
    assert!(
        rt.presented(MediaKey::new(format!("{voice}-0")).as_str())
            .is_none()
    );
}

#[test]
fn every_key_the_timeline_creates_resolves() {
    let mut rt = runtime(fx::media(NOW), (1000.0, 900.0));
    rt.state.actions_msg = Some("media-6".into());
    rt.invalidate();
    settle(&mut rt, 6);
    let keys = [
        ScrollTrackKey::raw().to_string(),
        ScrollThumbKey::raw().to_string(),
        MsgActionsKey::new("media-6").to_string(),
        MsgActionKey::new("media-6-react").to_string(),
        MsgActionKey::new("media-6-reply").to_string(),
        booplet_rune::keys::MatchedPhotoKey::new("media-9").to_string(),
        VoiceWaveKey::new("media-6").to_string(),
    ];
    for key in keys {
        assert!(
            rt.presented(key.as_str()).is_some(),
            "the timeline key {key} has no element"
        );
    }
}

#[test]
fn a_chat_with_no_messages_draws_the_empty_state_not_a_blank_list() {
    let mut rt = runtime(Vec::new(), (1000.0, 800.0));
    settle(&mut rt, 4);
    let empty = rt
        .elements()
        .into_iter()
        .any(|e| e.text.as_deref().is_some_and(|t| t == "No messages yet"));
    assert!(empty, "the empty state explains the blank timeline");
}

#[test]
fn a_live_row_without_a_texture_still_reserves_a_tile() {
    // No `photo`, a live spec: the bubble must not collapse to nothing.
    let mut rows = vec![Msg::new("live-1", "Maya Chen", "", false, NOW)];
    if let Some(row) = rows.first_mut() {
        row.media = Media::Image;
        let mut spec = booplet_ui_model::model::MediaSpec::avatar("mxc://mock/x");
        spec.avatar = false;
        spec.aspect = 0.6;
        row.media_spec = Some(spec);
    }
    let mut rt = runtime(rows, (1000.0, 800.0));
    settle(&mut rt, 4);
    let tile = rt
        .presented(booplet_rune::keys::MatchedPhotoKey::new("live-1").as_str())
        .expect("the placeholder tile is mounted")
        .0;
    let aspect = tile[3] / tile[2];
    assert!(
        (aspect - 0.6).abs() < 0.08,
        "the live aspect is honoured: {aspect}"
    );
}

// `view::view` is the root function; this import is what keeps the test using
// the same view the binary ships (and fails to compile if it is renamed).
#[allow(dead_code)]
fn _same_view_as_the_binary(s: &AppState, cx: &mut rune::Cx<AppState>) -> rune::El {
    view(s, cx)
}

// ---------------------------------------------------------------------------
// Live-smoke regressions (docs/qa/rune-live-smoke.md, P2 items)
// ---------------------------------------------------------------------------

#[test]
fn a_page_that_was_already_there_does_not_animate_in() {
    // Every row of the fixture claims to be "fresh", as a live page's newest
    // rows do; a chat that just opened must still paint them still.
    let mut rows = fx::media(NOW);
    for row in rows.iter_mut() {
        row.fresh = true;
    }
    let mut rt = runtime(rows, (1000.0, 800.0));
    settle(&mut rt, 8);
    let moving: Vec<String> = rt
        .elements()
        .into_iter()
        .filter(|e| e.moving && !e.exiting)
        .filter_map(|e| e.key)
        .collect();
    assert!(
        moving.is_empty(),
        "nothing animates after a chat opens: {moving:?}"
    );

    // A message that really does arrive later still pops in.
    let mut late = Msg::new("late", "Maya Chen", "just landed", false, NOW + 30);
    late.fresh = true;
    rt.state.timeline.push(late);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    let popped = rt
        .presented_pose(MessageRowKey::new("late").as_str())
        .map(|p| p.moving());
    assert_eq!(popped, Some(true), "a new message springs in");
}

#[test]
fn a_notice_does_not_split_a_day_into_two_dividers() {
    let mut rt = runtime(fx::states(NOW), (1000.0, 800.0));
    settle(&mut rt, 6);
    let labels: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.text)
        .filter(|t| t == "Yesterday" || t == "Today" || t == "Fri")
        .collect();
    let mut counted = std::collections::HashMap::new();
    for label in labels {
        *counted.entry(label).or_insert(0) += 1;
    }
    assert!(
        counted.values().all(|n| *n == 1),
        "each day label appears once: {counted:?}"
    );

    // The same holds with the live "New messages" marker between them.
    let mut rows = fx::states(NOW);
    let mut marker = Msg::new("marker", "", "New messages", false, NOW - 900);
    marker.notice = true;
    marker.day = 0;
    rows.insert(rows.len().saturating_sub(4), marker);
    // Tall enough that the older day's divider is still mounted (a stroked-out
    // virtual row is not evidence either way).
    let mut rt = runtime(rows, (1000.0, 1400.0));
    settle(&mut rt, 6);
    // The fixture's clock is frozen, so the older day is the weekday label
    // (the same "Fri" the first half of the test counts).
    let yesterday = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.text)
        .filter(|t| t == "Fri")
        .count();
    assert_eq!(yesterday, 1, "one divider around the marker, not two");
}

/// The avatar belongs to the group's first bubble. Reaction chips and the
/// action bar are drawn under it, so anchoring the avatar to the whole row
/// dropped it beside the chips (the live "avatar next to the reaction row"
/// report). The bubble's own row and the chip row are distinct rects now.
#[test]
fn the_avatar_hangs_off_the_first_bubble_not_its_chips() {
    let mut rt = runtime(fx::reactions(NOW), (1000.0, 800.0));
    settle(&mut rt, 6);
    let elements = rt.elements();
    let chip = elements
        .iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|key| key.starts_with("reaction-react-1-"))
        })
        .expect("the first bubble's reaction chip");
    // The 26 pt avatar's network badge sits at (11, 11) inside it, so the
    // avatar's bottom is the badge's y + 15. The badge is a real logo
    // (`network_marks`), an icon element, not a "TG" text run.
    let badges: Vec<_> = elements
        .iter()
        .filter(|e| e.role == "icon" && e.path.contains("msg-react-1"))
        .collect();
    assert_eq!(badges.len(), 1, "one logo in the avatar: {}", badges.len());
    let badge = badges[0];
    let avatar_bottom = badge.rect[1] + 15.0;
    assert!(
        avatar_bottom <= chip.rect[1] + 0.5,
        "the avatar ends at {avatar_bottom}, beside the chips at {}",
        chip.rect[1]
    );
}

#[test]
fn the_header_does_not_invent_presence() {
    let rt = runtime(fx::text_block(NOW), (1000.0, 800.0));
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        !texts.iter().any(|t| t.contains("online")),
        "the header claims no presence: {texts:?}"
    );
}

#[test]
fn a_sticker_with_no_bytes_yet_is_not_an_empty_bubble() {
    let mut rt = runtime(fx::media(NOW), (1000.0, 900.0));
    settle(&mut rt, 6);
    // The live sticker (an image with no texture) says what it is.
    let labelled = rt.elements().into_iter().any(|e| {
        e.text
            .as_deref()
            .is_some_and(|t| t == "STICKER" || t == "Sticker")
    });
    assert!(labelled, "a sticker placeholder names itself");
    // The mock sticker (an emoji body) draws its emoji bright and large.
    let emoji = rt
        .elements()
        .into_iter()
        .any(|e| e.text.as_deref() == Some("🎉") && e.rect[3] > 40.0);
    assert!(emoji, "an emoji sticker draws at sticker size");
}

#[test]
fn the_conversation_key_has_one_owner() {
    let rt = runtime(fx::text_block(NOW), (1000.0, 800.0));
    let owners = rt
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref() == Some(booplet_rune::keys::ConversationKey::raw().as_str()))
        .count();
    assert_eq!(owners, 1, "a key resolves to one element, not two");
}

#[test]
fn a_read_only_backend_opens_without_a_caret() {
    struct ReadOnly;
    impl booplet_ui_model::backend::Backend for ReadOnly {
        fn label(&self) -> &str {
            "test"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn chats(&self) -> Vec<booplet_ui_model::model::Chat> {
            vec![booplet_ui_model::model::Chat::empty(
                "ro",
                "Read only",
                booplet_ui_model::model::Network::Sms,
            )]
        }
        fn open_chat(&self, _: &str) -> Vec<Msg> {
            fx::text_block(NOW)
        }
    }
    let mut rt = Runtime::new(
        AppState::with_backend_for_test(std::rc::Rc::new(ReadOnly), None),
        view::view,
        (1000.0, 800.0),
        Env::new(true, 1.0),
    );
    // Before any frame: the constructor is what must not ask for the caret.
    // (Other layers' handlers — search restore, the settings sheet — may move
    // focus later; the read-only *look* of the field is the composer view's job.)
    assert!(
        !rt.state.composer.focused,
        "a read-only composer must not open on a caret"
    );
    assert!(!rt.state.can_compose());
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    // P3-2: the boot poll used to focus the field unconditionally, so the
    // element (not just the model) reported focus and Rune drew a caret over
    // the placeholder. Both halves are checked.
    let composer = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(booplet_rune::keys::ComposerKey::raw().as_str()))
        .expect("the composer is mounted");
    assert!(!composer.focused, "the read-only field must not take focus");
    assert!(
        composer.caret.is_none(),
        "the read-only field must not draw a caret"
    );
}
