#![cfg(not(feature = "live"))]

//! P11 — in-chat search and the global search layer.
//!
//! The claims worth proving are the ones a screenshot cannot make:
//!
//! * a hit is *painted*: the term's range is a `TextHighlight` with a key, so it
//!   shows up as an element with a plausible rect inside the card;
//! * the current hit is held **by id**, so loading older pages while the bar is
//!   open re-derives the count and leaves the reader (and the hit) alone — that is
//!   `scroll_anchor` doing its job with a search on top of it;
//! * a jump glides: the target row moves over several frames into the viewport;
//! * a global result opens the right chat, loads history until the message is
//!   there, and rings it.

use beeper_lite_rune::app::{AppMsg, AppState};
use beeper_lite_rune::keys::{
    FindAllKey, FindBarKey, FindCloseKey, FindCountKey, FindEmptyKey, FindHitKey, FindInputKey,
    FindMarkKey, FindNextKey, MessageRowKey, SearchEmptyKey, SearchInputKey, SearchKey,
    SearchRowKey, TimelineKey,
};
use beeper_lite_rune::search_state::{Row, SearchMsg};
use beeper_lite_rune::{view, view::view as root_view};
use beeper_lite_ui_model::model::Msg;
use rune::{Env, Key, KeyEvent, Mods, Runtime, Tx};

fn runtime(state: AppState, w: f32, h: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (w, h), Env::new(true, 1.0));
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

fn apply(rt: &mut Runtime<AppState>, msg: AppMsg) {
    rt.update(|s, tx| s.update(msg, tx));
    rt.frame(1.0 / 60.0);
}

fn search(rt: &mut Runtime<AppState>, msg: SearchMsg) {
    apply(rt, AppMsg::Search(msg));
}

fn key(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn rect(rt: &Runtime<AppState>, key: &str) -> Option<[f32; 4]> {
    rt.presented(key).map(|p| p.0)
}

fn click(rt: &mut Runtime<AppState>, key: &str) -> bool {
    let Some([x, y, w, h]) = rect(rt, key) else {
        return false;
    };
    let (cx, cy) = (x + w * 0.5, y + h * 0.5);
    rt.pointer_move(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    true
}

/// A query the fixture's curated page really contains (it repeats it many times).
const NEEDLE: &str = "the";

fn with_query(rt: &mut Runtime<AppState>, q: &str) {
    rt.update(|s, _| {
        s.search.query.text = q.to_string();
        s.search.query.focus = q.len();
        s.search.query.anchor = q.len();
    });
    apply(rt, AppMsg::Search(SearchMsg::Changed));
}

// ---------------------------------------------------------------------------
// The find bar
// ---------------------------------------------------------------------------

#[test]
fn the_find_bar_mounts_with_its_own_keys_and_escape_returns_to_the_composer() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    assert!(rect(&rt, FindBarKey::raw().as_str()).is_none());
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 20);

    let keys: Vec<String> = vec![
        FindBarKey::raw().into(),
        FindInputKey::raw().into(),
        FindCountKey::raw().into(),
        FindCloseKey::raw().into(),
        FindAllKey::raw().into(),
        FindNextKey::raw().into(),
    ];
    for key in keys {
        assert!(rect(&rt, &key).is_some(), "{key} resolves");
    }
    assert!(rt.state.search.find);
    assert!(!rt.state.composer.focused, "typing goes to the query");

    key(&mut rt, Key::Escape);
    settle(&mut rt, 40);
    assert!(!rt.state.search.find, "Escape closes the bar");
    assert!(
        rt.state.composer.focused,
        "and the composer has the keyboard"
    );
    assert!(rect(&rt, FindBarKey::raw().as_str()).is_none());
}

#[test]
fn typing_filters_the_hit_list_and_the_count_says_where_you_are() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    key(&mut rt, Key::Text(NEEDLE.to_string()));
    settle(&mut rt, 4);

    assert_eq!(rt.state.search.query.text, NEEDLE, "the field holds it");
    let hits = rt.state.search.hits.len();
    assert!(hits >= 2, "the curated page repeats the term ({hits})");
    assert!(
        rt.state
            .search
            .hits
            .iter()
            .all(|h| h.snippet.to_lowercase().contains(NEEDLE)),
        "every row actually contains the term"
    );
    let label = rt.state.search.count_label();
    assert!(
        label.contains(&format!(" of {hits}")),
        "the readout names the position: {label}"
    );

    // A query that cannot match: the card says so instead of showing an empty box.
    with_query(&mut rt, "zzzzz");
    settle(&mut rt, 4);
    assert!(rt.state.search.hits.is_empty());
    assert!(rect(&rt, FindEmptyKey::raw().as_str()).is_some());
}

#[test]
fn the_current_hit_is_painted_with_a_measurable_mark() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 6);

    // A text highlight is not a layout box, so `presented` has no rect for it; the
    // element itself carries one, which is what proves the mark is drawn and where.
    let Some(mark) = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(FindMarkKey::raw().as_str()))
        .map(|e| e.rect)
    else {
        panic!("the current hit's first range is a keyed TextHighlight");
    };
    let bar = rect(&rt, FindBarKey::raw().as_str()).expect("bar");
    assert!(
        mark[0] >= bar[0] && mark[0] + mark[2] <= bar[0] + bar[2],
        "the mark is inside the card ({mark:?} in {bar:?})"
    );
    assert!(
        mark[2] > 4.0 && mark[2] < 200.0,
        "and as wide as the term, not the row: {mark:?}"
    );
    assert!(
        mark[3] > 6.0 && mark[3] < 30.0,
        "one text line tall: {mark:?}"
    );

    // The hit rows themselves are keyed by message id, so a click can name one.
    let first = rt.state.search.hits.first().map(|h| h.msg_id.clone());
    if let Some(id) = first {
        assert!(
            rect(&rt, FindHitKey::new(&id).as_str()).is_some(),
            "hit row {id}"
        );
    }
}

#[test]
fn a_jump_glides_to_the_row_and_rings_it() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 4);

    // A hit near the top of the loaded page, so centring it has to move the list:
    // the newest hit is already on screen and would not travel.
    let target = rt.state.search.hits.last().map(|h| h.msg_id.clone());
    let Some(target) = target else { return };
    let key = MessageRowKey::new(&target);
    search(&mut rt, SearchMsg::Jump(target.clone()));

    let mut ys = Vec::new();
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
        if let Some([_, y, _, _]) = rect(&rt, key.as_str()) {
            ys.push(y);
        }
    }
    assert!(!ys.is_empty(), "the jumped-to row is mounted");
    assert!(
        ys.windows(2).any(|w| (w[0] - w[1]).abs() > 0.5),
        "the row travelled over several frames, not one: {ys:?}"
    );
    let chat = rt.state.selected.clone();
    let viewport = rect(&rt, TimelineKey::new(&chat).as_str()).expect("timeline");
    let y = *ys.last().unwrap_or(&-999.0);
    assert!(
        y >= viewport[1] - 1.0 && y + 20.0 <= viewport[1] + viewport[3],
        "it settled inside the viewport ({y} in {viewport:?})"
    );
    assert_eq!(
        rt.state.flash.as_deref(),
        Some(target.as_str()),
        "the landing row wears the ring"
    );
    assert_eq!(rt.state.search.current.as_deref(), Some(target.as_str()));
}

#[test]
fn next_and_previous_walk_the_hits_and_wrap() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 4);
    let first = rt.state.search.current.clone();
    let n = rt.state.search.hits.len();
    assert!(n >= 2);

    let seen: Vec<Option<String>> = (0..n)
        .map(|_| {
            search(&mut rt, SearchMsg::Next);
            rt.state.search.current.clone()
        })
        .collect();
    let unique: std::collections::HashSet<&String> = seen.iter().flatten().collect();
    assert_eq!(unique.len(), n, "every hit is visited once per walk");
    assert_eq!(
        rt.state.search.current, first,
        "and the walk wraps back to where it started"
    );

    search(&mut rt, SearchMsg::Prev);
    assert_eq!(
        rt.state.search.current,
        rt.state.search.hits.last().map(|h| h.msg_id.clone()),
        "previous from the top wraps to the end"
    );
}

/// The anchor test: a held page load must not move the reader, and the find bar's
/// current hit must survive it by id.
#[test]
fn loading_older_pages_while_searching_keeps_the_reader_and_the_hit() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 4);

    let Some(target) = rt.state.search.hits.get(1).map(|h| h.msg_id.clone()) else {
        return;
    };
    search(&mut rt, SearchMsg::Jump(target.clone()));
    settle(&mut rt, 45);
    let before = rect(&rt, MessageRowKey::new(&target).as_str()).map(|r| r[1]);
    let Some(before_y) = before else { return };
    let before_count = rt.state.search.hits.len();
    let before_len = rt.state.timeline.len();

    apply(&mut rt, AppMsg::LoadOlder);
    settle(&mut rt, 20);
    apply(&mut rt, AppMsg::LoadOlder);
    settle(&mut rt, 20);

    assert!(
        rt.state.timeline.len() > before_len,
        "history was prepended"
    );
    assert!(
        rt.state.search.hits.len() > before_count,
        "the older page added hits: {before_count} → {}",
        rt.state.search.hits.len()
    );
    assert_eq!(
        rt.state.search.current.as_deref(),
        Some(target.as_str()),
        "the same message is still the current hit"
    );
    let after_y = rect(&rt, MessageRowKey::new(&target).as_str()).map(|r| r[1]);
    let Some(after_y) = after_y else { return };
    assert!(
        (after_y - before_y).abs() < 3.0,
        "scroll_anchor kept the row where it was ({before_y} → {after_y})"
    );
    assert!(
        rt.state.search.position().is_some(),
        "and the readout can still place it in the list"
    );
}

#[test]
fn the_bar_follows_a_chat_switch_without_losing_its_query() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 4);
    let other = rt.state.chats.iter().nth(2).map(|c| c.id.clone());
    let Some(other) = other else { return };

    apply(&mut rt, AppMsg::Select(other.clone()));
    settle(&mut rt, 10);
    assert_eq!(rt.state.search.query.text, NEEDLE, "the query stays");
    assert!(
        rt.state.search.hits.iter().all(|h| h.chat_id == other),
        "the hits are the new chat's"
    );
    assert!(rt.state.search.find, "the bar stays open");
}

// ---------------------------------------------------------------------------
// The global layer
// ---------------------------------------------------------------------------

#[test]
fn the_global_layer_mounts_over_everything_and_escape_closes_it() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 20);
    assert!(rect(&rt, SearchKey::raw().as_str()).is_some());
    assert!(rect(&rt, SearchInputKey::raw().as_str()).is_some());
    assert!(
        rect(&rt, SearchEmptyKey::raw().as_str()).is_some(),
        "empty query"
    );
    key(&mut rt, Key::Escape);
    settle(&mut rt, 40);
    assert!(!rt.state.search.open, "the layer's own modal dismiss ran");
    assert!(rect(&rt, SearchKey::raw().as_str()).is_none());
}

#[test]
fn results_cover_chats_and_messages_and_a_chat_row_opens_the_chat() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 10);
    let name = rt
        .state
        .chats
        .first()
        .map(|c| c.name.clone())
        .unwrap_or_default();
    let first_word = name.split(' ').next().unwrap_or("a").to_string();
    with_query(&mut rt, &first_word);
    settle(&mut rt, 6);

    assert!(
        !rt.state.search.rows.is_empty(),
        "{} matched nothing",
        first_word
    );
    let chat_row = rt
        .state
        .search
        .rows
        .iter()
        .position(|r| matches!(r, Row::Chat(_)));
    assert!(
        chat_row.is_some(),
        "a chat name result: {:?}",
        rt.state.search.rows
    );
    let chat_id = match rt.state.search.rows.get(chat_row.unwrap_or(0)) {
        Some(Row::Chat(hit)) => hit.chat_id.clone(),
        _ => return,
    };
    assert!(
        rect(&rt, SearchRowKey::new(format!("chat-{chat_id}")).as_str()).is_some(),
        "the row is a keyed element"
    );

    // Enter opens the selected row.
    rt.state.search.active = chat_row.unwrap_or(0);
    search(&mut rt, SearchMsg::Accept);
    settle(&mut rt, 10);
    assert_eq!(rt.state.selected, chat_id);
    assert!(!rt.state.search.open, "the layer closes behind it");
}

#[test]
fn a_message_result_opens_its_chat_loads_history_and_rings_the_message() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 6);

    // A message in a chat that is *not* open: the jump has to switch, page back
    // until the row is loaded, and only then move.
    let open = rt.state.selected.clone();
    let target = rt.state.search.rows.iter().find_map(|row| match row {
        Row::Message(hit) if hit.chat_id != open => Some((hit.chat_id.clone(), hit.msg_id.clone())),
        _ => None,
    });
    let Some((chat_id, msg_id)) = target else {
        return;
    };
    let index = rt
        .state
        .search
        .rows
        .iter()
        .position(|row| matches!(row, Row::Message(hit) if hit.msg_id == msg_id))
        .unwrap_or(0);
    search(&mut rt, SearchMsg::Pick(index));
    settle(&mut rt, 45);

    assert_eq!(rt.state.selected, chat_id);
    assert!(!rt.state.search.open);
    assert!(
        rt.state.timeline.iter().any(|m| m.id == msg_id),
        "history loaded until the message was there"
    );
    assert_eq!(rt.state.flash.as_deref(), Some(msg_id.as_str()));
    assert!(rect(&rt, MessageRowKey::new(&msg_id).as_str()).is_some());
}

#[test]
fn messages_scope_hides_chats_and_a_chat_scope_hides_messages() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 6);

    search(
        &mut rt,
        SearchMsg::Scope(beeper_lite_rune::search_state::Scope::Messages),
    );
    settle(&mut rt, 4);
    assert!(
        rt.state
            .search
            .rows
            .iter()
            .all(|r| matches!(r, Row::Message(_))),
        "messages only"
    );

    search(
        &mut rt,
        SearchMsg::Scope(beeper_lite_rune::search_state::Scope::Chats),
    );
    settle(&mut rt, 4);
    assert!(
        rt.state
            .search
            .rows
            .iter()
            .all(|r| matches!(r, Row::Chat(_))),
        "chats only"
    );
}

#[test]
fn the_global_layer_never_fabricates_messages_for_a_live_account() {
    // The mock index is what fills message results; a live backend has no local
    // body store, so the layer must show none rather than invent them.
    let state = AppState::fixture();
    let mut live_like = AppState::with_backend_for_test(Rc::new(fake_live()), None);
    let _ = state;
    live_like.search.query.text = "hello".into();
    let mut tx = Tx::default();
    live_like.update(AppMsg::Search(SearchMsg::Open), &mut tx);
    live_like.update(AppMsg::Search(SearchMsg::Changed), &mut tx);
    assert!(
        live_like.search.index.is_empty(),
        "no generated index on live"
    );
    let fabricated = live_like
        .search
        .rows
        .iter()
        .filter(|r| matches!(r, Row::Message(_)))
        .count();
    assert_eq!(fabricated, 0, "the fake live room has no loaded messages");
}

fn fake_live() -> impl beeper_lite_ui_model::backend::Backend {
    struct Live;
    impl beeper_lite_ui_model::backend::Backend for Live {
        fn label(&self) -> &str {
            "live"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn chats(&self) -> Vec<beeper_lite_ui_model::model::Chat> {
            vec![beeper_lite_ui_model::model::Chat::empty(
                "live-1",
                "Maya Chen",
                beeper_lite_ui_model::model::Network::WhatsApp,
            )]
        }
        fn open_chat(&self, _id: &str) -> Vec<Msg> {
            Vec::new()
        }
    }
    Live
}

use std::rc::Rc;

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

#[test]
fn the_find_bar_keeps_the_query_field_focused_so_escape_and_typing_work() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    assert!(rt.state.search.query.focused);
    // Clicking a hit row must not steal focus from the field (the rows are not
    // focusable): a second query still filters.
    if let Some(id) = rt.state.search.hits.first().map(|h| h.msg_id.clone()) {
        let _ = click(&mut rt, FindHitKey::new(&id).as_str());
    }
    with_query(&mut rt, "the");
    key(&mut rt, Key::Text("x".to_string()));
    settle(&mut rt, 4);
    assert!(rt.state.search.query.text.ends_with('x'));
}

#[test]
fn the_root_view_still_renders_the_timeline_under_the_find_bar() {
    let mut rt = Runtime::new(
        AppState::fixture(),
        root_view,
        (1200.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 10);
    let chat = rt.state.selected.clone();
    assert!(rect(&rt, TimelineKey::new(&chat).as_str()).is_some());
    assert!(rect(&rt, FindNextKey::raw().as_str()).is_some());
    assert!(
        rect(&rt, FindMarkKey::raw().as_str()).is_none(),
        "no query, no mark"
    );
}
