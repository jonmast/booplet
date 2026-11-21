#![cfg(not(feature = "live"))]

//! The responsive shell: one rule, no persisted mode.
//!
//! `WIDE_AT = sidebar min + chat min`. Above it the sidebar mounts; below it the
//! chat takes the width and Ctrl+K switches. Resizing back and forth must not
//! leave the layout in a narrow state — the GTK app shipped a stale "compact"
//! pin that did exactly that (8fcbd17).

use booplet_rune::app::WIDE_AT;
use booplet_rune::keys::{ChatListKey, ChatRowKey, CompactBackKey, SwitcherCardKey, TimelineKey};
use booplet_rune::view::switcher::{SWITCHER_MARGIN, SWITCHER_MAX_W};
use booplet_rune::{AppState, view};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime(w: f32, h: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, h), Env::new(true, 1.0));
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

fn click_key(rt: &mut Runtime<AppState>, key: &str) {
    let r = rt
        .presented(key)
        .unwrap_or_else(|| panic!("{key} is not on screen"))
        .0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn press(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    settle(rt, 40);
}

fn cmd() -> Mods {
    Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    }
}

fn focused_key(rt: &Runtime<AppState>, key: &str) -> bool {
    rt.elements()
        .into_iter()
        .any(|e| e.key.as_deref() == Some(key) && e.focused)
}

#[test]
fn compact_reaches_the_inbox_and_a_chat_both_ways() {
    let mut rt = runtime(400.0, 800.0);
    // The fixture opens on a chat: the compact shell shows it over the inbox.
    assert!(rt.presented("composer").is_some());
    assert!(rt.presented("sidebar").is_none());

    // Escape pops the compact chat page: the inbox list is the root page.
    press(&mut rt, Key::Escape, Mods::default());
    assert!(
        rt.presented("sidebar").is_some() && rt.presented("chat-list").is_some(),
        "the inbox list is the compact root page"
    );
    assert!(rt.presented("composer").is_none());
    assert!(
        focused_key(&rt, ChatListKey::raw().as_str()),
        "the list takes focus"
    );

    // Clicking a row pushes the chat back over it.
    let id = rt
        .state
        .visible_ids()
        .first()
        .cloned()
        .expect("the fixture has chats");
    click_key(&mut rt, ChatRowKey::new(&id).as_str());
    settle(&mut rt, 40);
    assert_eq!(rt.state.selected, id, "the row opened its chat");
    assert!(
        rt.presented("composer").is_some(),
        "the chat covers the inbox"
    );
    assert!(rt.presented("sidebar").is_none());
    assert!(
        rt.presented(CompactBackKey::raw().as_str()).is_some(),
        "the compact chat header has a back button"
    );

    // The header's back button returns, and Alt+Left does the same.
    click_key(&mut rt, CompactBackKey::raw().as_str());
    settle(&mut rt, 40);
    assert!(rt.presented("sidebar").is_some(), "the back button works");
    click_key(&mut rt, ChatRowKey::new(&id).as_str());
    settle(&mut rt, 40);
    press(
        &mut rt,
        Key::Left,
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    assert!(rt.presented("sidebar").is_some(), "Alt+Left goes back");
    assert!(rt.presented("composer").is_none());
}

#[test]
fn ctrl_zero_returns_to_the_inbox_from_a_compact_chat() {
    let mut rt = runtime(400.0, 800.0);
    assert!(rt.presented("composer").is_some());
    press(&mut rt, Key::Command('0'), cmd());
    assert!(rt.presented("sidebar").is_some(), "the inbox page is back");
    assert!(
        focused_key(&rt, ChatListKey::raw().as_str()),
        "↑/↓ now walk the chats"
    );
}

#[test]
fn the_compact_page_survives_a_resize_across_the_breakpoint() {
    let mut rt = runtime(400.0, 800.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(rt.presented("sidebar").is_some());

    // Wide shows both panes; narrowing again comes back to the list the reader
    // left, not to a stale chat.
    rt.set_viewport((1200.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(rt.presented("sidebar").is_some());
    assert!(rt.presented("composer").is_some());
    rt.set_viewport((400.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(rt.presented("sidebar").is_some(), "still the inbox page");
    assert!(rt.presented("composer").is_none());

    // Opening a chat again is remembered too.
    let id = rt
        .state
        .visible_ids()
        .first()
        .cloned()
        .expect("the fixture has chats");
    click_key(&mut rt, ChatRowKey::new(&id).as_str());
    settle(&mut rt, 40);
    assert_eq!(rt.state.selected, id);
    rt.set_viewport((1200.0, 800.0), 1.0);
    settle(&mut rt, 40);
    rt.set_viewport((400.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(rt.presented("composer").is_some(), "still the chat page");
    assert!(rt.presented("sidebar").is_none());
}

#[test]
fn compact_chat_keeps_the_timeline_keys() {
    let mut rt = runtime(400.0, 800.0);
    rt.state.composer.focused = false;
    rt.invalidate();
    settle(&mut rt, 4);
    press(&mut rt, Key::ContextMenu, Mods::default());
    assert!(
        rt.state.menus.message.is_some(),
        "the message menu opens from the compact chat; CompactChat is a page, not a modal"
    );
}

#[test]
fn wide_has_no_compact_page_and_escape_leaves_the_shell_alone() {
    let mut rt = runtime(1200.0, 800.0);
    assert!(rt.presented(CompactBackKey::raw().as_str()).is_none());
    assert!(!rt.state.compact_back_available());
    press(&mut rt, Key::Escape, Mods::default());
    // Escape with nothing open is the editor's blur, never a page change.
    assert!(rt.presented("sidebar").is_some());
    assert!(rt.presented("composer").is_some());
}

#[test]
fn wide_shows_the_sidebar_and_compact_does_not() {
    let mut rt = runtime(1200.0, 800.0);
    assert!(
        rt.presented("sidebar").is_some(),
        "wide: sidebar is present"
    );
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
    assert!(
        rt.presented("sidebar").is_some(),
        ">= the breakpoint is wide"
    );
    rt.set_viewport((WIDE_AT - 1.0, 800.0), 1.0);
    settle(&mut rt, 40);
    assert!(
        rt.presented("sidebar").is_none(),
        "< the breakpoint is compact"
    );
}

#[test]
fn compact_has_no_rail_and_the_switcher_reaches_every_chat() {
    let mut rt = runtime(400.0, 800.0);
    // There is no icon rail at any width; the compact root page is the inbox.
    assert!(rt.presented("rail").is_none());
    assert!(rt.presented("chat-list").is_none());
    let mut tx = rune::Tx::default();
    rt.state.update(booplet_rune::AppMsg::OpenSwitcher, &mut tx);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("switcher").is_some());
    assert!(rt.state.matches().len() > 1);
}

#[test]
fn the_switcher_card_fits_the_minimum_window_width() {
    // booplet-3te: the card was a fixed 480 pt, so at the 360 pt window minimum
    // it was clipped on both sides. It must clamp to the window, keep a margin,
    // stay centred, and leave every row inside its own width so names and
    // previews ellipsize instead of running off the card.
    let (w, h) = (360.0, 480.0);
    let mut rt = runtime(w, h);
    let mut tx = rune::Tx::default();
    rt.state.update(booplet_rune::AppMsg::OpenSwitcher, &mut tx);
    rt.invalidate();
    settle(&mut rt, 20);
    assert!(rt.state.matches().len() > 1, "the switcher has rows");

    let card = rt
        .presented(SwitcherCardKey::raw().as_str())
        .expect("the switcher card is mounted")
        .0;
    assert!(
        card[0] >= SWITCHER_MARGIN - 0.5,
        "the card's left edge is inside its margin: {card:?}"
    );
    assert!(
        card[0] + card[2] <= w - SWITCHER_MARGIN + 0.5,
        "the card's right edge is inside its margin: {card:?}"
    );
    assert!(
        (card[2] - (w - SWITCHER_MARGIN * 2.0)).abs() <= 0.5,
        "at 360 pt the card takes the clamped width: {card:?}"
    );
    let left = card[0];
    let right = w - (card[0] + card[2]);
    assert!(
        (left - right).abs() <= 1.0,
        "the card stays centred: {left} vs {right}"
    );
    assert!(
        card[2] < SWITCHER_MAX_W,
        "the card is not the desktop width"
    );

    let rows: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("switcher-row-"))
        })
        .collect();
    assert!(!rows.is_empty(), "the result rows are mounted");
    for row in rows {
        assert!(
            row.rect[0] >= card[0] - 0.5 && row.rect[0] + row.rect[2] <= card[0] + card[2] + 0.5,
            "a switcher row escapes the card: row {:?} card {card:?}",
            row.rect
        );
    }
}

#[test]
fn the_wide_shell_also_has_no_rail() {
    let rt = runtime(1200.0, 800.0);
    assert!(rt.presented("rail").is_none());
    // The sidebar is the first column now: no rail, no rule in front of it.
    let sidebar = rt.presented("sidebar").expect("the sidebar is mounted").0;
    assert_eq!(sidebar[0], 0.0, "the inbox starts at the window's edge");
}
