//! The responsive shell: one rule, no persisted mode.
//!
//! `WIDE_AT = sidebar min + chat min`. Above it the sidebar mounts; below it the
//! chat takes the width and Ctrl+K switches. Resizing back and forth must not
//! leave the layout in a narrow state — the GTK app shipped a stale "compact"
//! pin that did exactly that (8fcbd17).

use beeper_lite_rune::app::WIDE_AT;
use beeper_lite_rune::keys::TimelineKey;
use beeper_lite_rune::{AppState, view};
use rune::{Env, Runtime};

fn runtime(w: f32, h: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, h), Env::new(true, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn settle(rt: &mut Runtime<AppState>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn wide_shows_the_sidebar_and_compact_does_not() {
    let mut rt = runtime(1200.0, 800.0);
    assert!(rt.presented("sidebar").is_some(), "wide: sidebar is present");
    assert!(rt.presented("chat-list").is_some());

    rt.set_viewport((400.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(
        rt.presented("sidebar").is_none(),
        "compact: the sidebar left through its presence exit"
    );
    assert!(rt.presented("composer").is_some(), "the chat stays usable");
    let chat = rt.state.selected.clone();
    assert!(
        rt.presented(TimelineKey::new(&chat).as_str()).is_some(),
        "the compact view is the open chat, full width"
    );
}

#[test]
fn crossing_back_restores_the_sidebar() {
    let mut rt = runtime(400.0, 800.0);
    assert!(rt.presented("sidebar").is_none());
    rt.set_viewport((1200.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(rt.presented("sidebar").is_some());
    // There is no persisted "compact pin": the width alone decides.
    rt.set_viewport((WIDE_AT, 800.0), 1.0);
    settle(&mut rt, 30);
    assert!(rt.presented("sidebar").is_some(), ">= the breakpoint is wide");
    rt.set_viewport((WIDE_AT - 1.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(rt.presented("sidebar").is_none(), "< the breakpoint is compact");
}

#[test]
fn compact_has_no_inbox_rail_but_switcher_reaches_every_chat() {
    let mut rt = runtime(400.0, 800.0);
    // The 48 pt icon rail stays; the 320 pt sidebar does not.
    assert!(rt.presented("rail").is_some());
    assert!(rt.presented("chat-list").is_none());
    let mut tx = rune::Tx::default();
    rt.state.update(beeper_lite_rune::AppMsg::OpenSwitcher, &mut tx);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("switcher").is_some());
    assert!(rt.state.matches().len() > 1);
}
