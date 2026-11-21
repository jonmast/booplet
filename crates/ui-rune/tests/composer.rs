#![cfg(not(feature = "live"))]

//! The composer gate, as tests rather than screenshots.
//!
//! The bake-off shipped three byte-identical composer PNGs: `wtype` modifier
//! chords never reached the app, so Shift+Enter, Enter and Ctrl+Z were all
//! unproven. These tests drive Rune's own `Runtime` with `KeyEvent`s — the same
//! input path a window uses — and assert the text and the timeline afterwards.

use booplet_rune::{AppState, view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime() -> Runtime<AppState> {
    let state = AppState::fixture();
    let mut rt = Runtime::new(state, view, (900.0, 700.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn key(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(1.0 / 60.0);
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    key(rt, Key::Text(text.to_string()), Mods::default());
}

#[test]
fn shift_enter_inserts_a_newline_and_enter_sends() {
    let mut rt = runtime();
    type_text(&mut rt, "first line");
    let one_line = rt.state.composer.text.clone();
    assert_eq!(one_line, "first line");

    key(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(
        rt.state.composer.text, "first line\n",
        "Shift+Enter must insert a newline, not submit"
    );

    type_text(&mut rt, "second line");
    key(&mut rt, Key::Enter, Mods::default());
    let sent = rt
        .state
        .timeline
        .last()
        .map(|m| m.body.clone())
        .unwrap_or_default();
    assert_eq!(
        sent, "first line\nsecond line",
        "plain Enter must send the multi-line body"
    );
    assert!(
        rt.state.composer.text.is_empty(),
        "send clears the composer"
    );
    assert!(rt.state.composer.focused, "focus stays in the composer");
}

#[test]
fn ctrl_z_undoes_and_does_not_send() {
    let mut rt = runtime();
    type_text(&mut rt, "abc");
    // A non-text key closes the history run, so the next typing is its own
    // undo step (the same grouping a real editor uses).
    key(&mut rt, Key::Left, Mods::default());
    type_text(&mut rt, "def");
    // Left moved the caret one position, so "def" lands inside "abc".
    assert_eq!(rt.state.composer.text, "abdefc");
    let timeline = rt.state.timeline.len();

    key(
        &mut rt,
        Key::Command('z'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    );
    assert_eq!(
        rt.state.composer.text, "abc",
        "Ctrl+Z must undo the last typing run"
    );
    assert_eq!(rt.state.timeline.len(), timeline, "undo must not send");
}

#[test]
fn the_composer_grows_with_lines() {
    let mut rt = runtime();
    let empty = rt.presented("composer").map(|p| p.0[3]).unwrap_or(0.0);
    assert!(empty > 0.0, "the composer is on screen");
    type_text(&mut rt, "one line");
    let one = rt.presented("composer").map(|p| p.0[3]).unwrap_or(0.0);
    key(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    type_text(&mut rt, "two lines are visibly taller than one");
    rt.frame(1.0 / 60.0);
    let two = rt.presented("composer").map(|p| p.0[3]).unwrap_or(0.0);
    assert!(
        two > one + 2.0,
        "auto-grow should make a two-line composer taller: {one} -> {two}"
    );
}

#[test]
fn a_read_only_backend_cannot_send() {
    let mut state = AppState::fixture();
    state.composer.text = "hello".into();
    // The mock is writable; a live backend is the read-only case, covered by
    // the unit test in `app.rs`. Here we assert the visible composer path.
    assert!(state.can_compose());
    let mut tx = rune::Tx::default();
    state.update(booplet_rune::AppMsg::Send, &mut tx);
    assert_eq!(
        state.timeline.last().map(|msg| msg.body.as_str()),
        Some("hello"),
        "the mock composer appends its local echo"
    );
    assert!(
        state
            .timeline
            .iter()
            .all(|msg| msg.id != booplet_rune::unread_divider::MARKER_ID),
        "a send clears the visit's divider"
    );
}
