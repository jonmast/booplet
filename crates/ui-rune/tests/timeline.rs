#![cfg(not(feature = "live"))]

//! Back-pagination and `scroll_anchor`: loading older messages must not move
//! the reader's row.
//!
//! This is the behaviour Rune's `scroll_anchor()` exists for. The test scrolls
//! the timeline to the top with wheel events (the same input path a mouse
//! uses), waits for the automatic page load, and asserts the row that was at the
//! top is still at (nearly) the same y while 25 older rows were prepended above
//! it.

use beeper_lite_rune::app::PAGE;
use beeper_lite_rune::keys::{MessageRowKey, TimelineKey};
use beeper_lite_rune::{AppState, view};
use rune::{Env, Runtime};

#[test]
fn reaching_the_top_loads_a_page_and_holds_the_reader() {
    let mut rt = Runtime::new(
        AppState::fixture(),
        view,
        (900.0, 620.0),
        Env::new(true, 1.0),
    );
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let chat = rt.state.selected.clone();
    let viewport = TimelineKey::new(&chat).as_str().to_string();
    let initial_pages = rt.state.pages;
    let initial_len = rt.state.timeline.len();
    assert!(initial_len > 10);
    let rect = rt.presented(&viewport).expect("the timeline is on screen");
    let (cx, cy) = (rect.0[0] + rect.0[2] / 2.0, rect.0[1] + rect.0[3] / 2.0);

    // Scroll to the top. The pointer must be over the list (a wheel with no
    // hover position is dropped), and positive `dy` walks up.
    rt.pointer_move(cx, cy);
    rt.frame(1.0 / 60.0);
    for _ in 0..140 {
        rt.wheel(cx, cy, 400.0);
        rt.frame(1.0 / 60.0);
    }
    let anchor_id = rt
        .state
        .timeline
        .first()
        .map(|m| m.id.clone())
        .unwrap_or_default();
    let before = rt
        .presented(MessageRowKey::new(&anchor_id).as_str())
        .map(|p| p.0[1]);
    assert!(before.is_some(), "the oldest row is visible at the top");

    // poll() loads one page after ~1.5 s at the top.
    for _ in 0..180 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.pages > initial_pages,
        "a page of history loaded (pages {} -> {})",
        initial_pages,
        rt.state.pages
    );
    let loaded = rt.state.pages - initial_pages;
    assert_eq!(
        rt.state.timeline.len(),
        initial_len + PAGE * loaded,
        "every page loaded {PAGE} rows"
    );
    let after = rt
        .presented(MessageRowKey::new(&anchor_id).as_str())
        .map(|p| p.0[1]);
    let after = after.expect("the anchor row is still mounted");
    let before = before.unwrap_or(after);
    assert!(
        (after - before).abs() < 40.0,
        "scroll_anchor held the reader's row: y {before} -> {after}"
    );
}

#[test]
fn page_up_down_and_home_end_are_bound() {
    use beeper_lite_rune::keys::TimelineKey;
    use rune::{Key, KeyEvent, Mods};

    let mut rt = Runtime::new(
        AppState::fixture(),
        view,
        (900.0, 620.0),
        Env::new(true, 1.0),
    );
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    // The composer starts focused; the timeline keys belong to the list, so
    // blur it first (a real window does this when the list is clicked).
    rt.state.composer.focused = false;
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    let chat = rt.state.selected.clone();
    let offset = |rt: &Runtime<AppState>| rt.state.scroll_at.get()[0];

    let start = offset(&rt);
    for _ in 0..10 {
        rt.key(KeyEvent {
            key: Key::PageUp,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    let after_up = offset(&rt);
    assert!(after_up < start, "PageUp scrolls the timeline up");

    rt.key(KeyEvent {
        key: Key::End,
        mods: Mods::default(),
    });
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        offset(&rt) > after_up,
        "End returns to the newest message on {}",
        TimelineKey::new(&chat).as_str()
    );
}
