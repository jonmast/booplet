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

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{
    BackToLatestKey, ContextBannerKey, ContextNewerKey, FindAllKey, FindBarKey, FindCloseKey,
    FindCountKey, FindEmptyKey, FindHitKey, FindInputKey, FindMarkKey, FindMoreKey, FindNextKey,
    FindProgressKey, FindStopKey, LatestKey, MessageRowKey, SearchEmptyKey, SearchFilterKey,
    SearchInputKey, SearchKey, SearchRowKey, TimelineKey,
};
use booplet_rune::search_state::{ChatKind, HistoryState, Row, SearchMsg, TimeRange};
use booplet_rune::view::search::{FIND_ROWS, FIND_ROWS_SHORT};
use booplet_rune::{view, view::view as root_view};
use booplet_ui_model::backend::BackendEvent;
use booplet_ui_model::live_diff::TimelineChange;
use booplet_ui_model::model::{Msg, Network};
use booplet_ui_model::search_hits::Hit;
use rune::{Env, Key, KeyEvent, Mods, Runtime, Tx};

fn runtime(state: AppState, w: f32, h: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (w, h), Env::new(true, 1.0));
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

/// A chord the way the window reports it on this host: `cmd + ctrl` is Ctrl.
fn chord(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(1.0 / 60.0);
}

fn rect(rt: &Runtime<AppState>, key: &str) -> Option<[f32; 4]> {
    rt.presented(key).map(|p| p.0)
}

fn has_text(rt: &Runtime<AppState>, text: &str) -> bool {
    rt.elements()
        .into_iter()
        .any(|e| e.text.as_deref() == Some(text))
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

/// A needle that exists only in the fixture's archived history (one row in 37
/// once a message is older than a month), never in the loaded page.
const DEEP_NEEDLE: &str = "boiler serial";

/// Drive the mock's one-page-per-frame history walk until it ends. Returns false
/// if it is still running after the bound.
fn settle_history(rt: &mut Runtime<AppState>, frames: usize) -> bool {
    for _ in 0..frames {
        if rt.state.search.history.state != HistoryState::Running {
            return true;
        }
        rt.frame(1.0 / 60.0);
    }
    rt.state.search.history.state != HistoryState::Running
}

// ---------------------------------------------------------------------------
// The find bar
// ---------------------------------------------------------------------------

/// The hit rows the find card actually built, in order.
fn hit_rows(rt: &Runtime<AppState>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with("find-hit-"))
        .collect()
}

/// The "+ N more in this conversation" line, when the card draws one.
fn more_line(rt: &Runtime<AppState>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(FindMoreKey::raw().as_str()))
        .and_then(|e| e.text)
}

#[test]
fn the_more_line_counts_the_rows_the_card_hides_at_each_height() {
    // booplet-m3e: a short window draws three rows but the "+ N more" line used
    // to subtract the normal five, so it under-counted the hidden matches. The
    // cap is one function now, and this test reads both the drawn rows and the
    // line from the same frame.
    for (h, cap) in [(800.0, FIND_ROWS), (500.0, FIND_ROWS_SHORT)] {
        let mut rt = runtime(AppState::fixture(), 1000.0, h);
        search(&mut rt, SearchMsg::FindInChat);
        with_query(&mut rt, NEEDLE);
        settle(&mut rt, 20);
        let hits = rt.state.search.hits.len();
        assert!(
            hits > cap,
            "the fixture repeats the term ({hits} at {h} pt)"
        );

        let drawn = hit_rows(&rt).len();
        assert_eq!(drawn, cap, "the card draws its cap at {h} pt");
        let line = more_line(&rt).unwrap_or_else(|| panic!("a more line at {h} pt"));
        assert_eq!(
            line,
            format!("+ {} more in this conversation", hits - cap),
            "the line counts what the card does not draw at {h} pt"
        );
        // Every match is either one of the drawn rows or part of the count.
        let hidden: usize = line
            .trim_start_matches("+ ")
            .split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        assert_eq!(drawn + hidden, hits, "drawn + hidden = every match");
    }
}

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
    // Full-history search has already found the older page's hits, so the count
    // does not need to grow; what must not happen is losing the ones it had.
    assert!(
        rt.state.search.hits.len() >= before_count,
        "the older page did not drop hits: {before_count} → {}",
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
// Full history, not only the loaded page
// ---------------------------------------------------------------------------

#[test]
fn the_find_bar_finds_a_message_from_months_ago_beyond_the_loaded_page() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    let loaded_first = rt
        .state
        .timeline
        .first()
        .map(|m| m.ts)
        .expect("the fixture opens on a page");
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 6);
    with_query(&mut rt, DEEP_NEEDLE);

    // The walk starts on the page's own frame and pages backwards one chunk per
    // frame; it ends at the fixture's room start.
    assert_eq!(
        rt.state.search.history.state,
        HistoryState::Running,
        "a non-empty query starts a history walk"
    );
    assert!(
        settle_history(&mut rt, 400),
        "the walk reached its end within the bound"
    );
    assert_eq!(rt.state.search.history.state, HistoryState::Done);
    assert!(rt.state.search.history.scanned > 0, "it looked at history");
    assert!(
        rt.state.search.progress_label().contains("Searched"),
        "the bar says how far it looked: {}",
        rt.state.search.progress_label()
    );

    let deep = rt
        .state
        .search
        .hits
        .iter()
        .find(|h| h.snippet.contains(DEEP_NEEDLE))
        .cloned()
        .expect("the archived marker is a hit");
    assert!(
        deep.ts < loaded_first,
        "the hit is older than the loaded page ({} vs {loaded_first})",
        deep.ts
    );
    assert!(
        rt.state.timeline.iter().all(|m| m.id != deep.msg_id),
        "and it is not in the loaded timeline yet"
    );
    // Every hit is still the same message once, newest first: the list is built
    // from ids, and the loaded page and the walk overlap.
    let ids: Vec<&String> = rt.state.search.hits.iter().map(|h| &h.msg_id).collect();
    let unique: std::collections::HashSet<&String> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "no hit is listed twice");
    assert!(
        rt.state.search.hits.windows(2).all(|w| w[0].ts >= w[1].ts),
        "newest first"
    );
}

#[test]
fn a_jump_to_an_unloaded_hit_loads_the_chat_back_to_it() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 6);
    with_query(&mut rt, DEEP_NEEDLE);
    assert!(settle_history(&mut rt, 400));
    let target = rt
        .state
        .search
        .hits
        .iter()
        .find(|h| h.snippet.contains(DEEP_NEEDLE))
        .map(|h| h.msg_id.clone())
        .expect("a deep hit");
    assert!(rt.state.timeline.iter().all(|m| m.id != target));

    search(&mut rt, SearchMsg::Jump(target.clone()));
    settle(&mut rt, 60);

    assert!(
        rt.state.timeline.iter().any(|m| m.id == target),
        "the jump paged the history until the hit was loaded"
    );
    assert_eq!(
        rt.state.flash.as_deref(),
        Some(target.as_str()),
        "and rang it"
    );
    assert_eq!(rt.state.search.current.as_deref(), Some(target.as_str()));
    assert!(
        rect(&rt, MessageRowKey::new(&target).as_str()).is_some(),
        "the hit's row is mounted and on screen"
    );
    // Jumping is not scrolling: the scroll budget is untouched.
    assert_eq!(rt.state.pages, 0, "the jump did not spend the scroll pages");
}

/// A deep hit stays current when older pages are prepended above it: hits are
/// kept by id, and the walk already found everything, so a prepend adds rows
/// without renumbering or duplicating the list.
#[test]
fn a_deep_hit_stays_current_when_older_pages_are_prepended() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 6);
    with_query(&mut rt, DEEP_NEEDLE);
    assert!(settle_history(&mut rt, 400));
    let target = rt
        .state
        .search
        .hits
        .iter()
        .find(|h| h.snippet.contains(DEEP_NEEDLE))
        .map(|h| h.msg_id.clone())
        .expect("a deep hit");
    search(&mut rt, SearchMsg::Jump(target.clone()));
    settle(&mut rt, 60);

    let before_len = rt.state.timeline.len();
    let before_hits = rt.state.search.hits.len();
    let before_position = rt.state.search.position();
    apply(&mut rt, AppMsg::LoadOlder);
    settle(&mut rt, 20);
    apply(&mut rt, AppMsg::LoadOlder);
    settle(&mut rt, 20);

    assert!(
        rt.state.timeline.len() > before_len,
        "history was prepended"
    );
    assert_eq!(
        rt.state.search.hits.len(),
        before_hits,
        "the walk had already found the older hits; a prepend only re-derives the page's"
    );
    let ids: std::collections::HashSet<&String> =
        rt.state.search.hits.iter().map(|h| &h.msg_id).collect();
    assert_eq!(ids.len(), before_hits, "no duplicates after the prepend");
    assert_eq!(
        rt.state.search.current.as_deref(),
        Some(target.as_str()),
        "the same message is still current"
    );
    assert_eq!(
        rt.state.search.position(),
        before_position,
        "and its place in the list did not move"
    );
}

#[test]
fn stopping_the_history_walk_keeps_its_hits_and_pages_no_further() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 6);
    // A pool word: it appears in history often enough to have hits after a page
    // and rarely enough not to hit the cap before Stop.
    with_query(&mut rt, "train");
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.search.history.state,
        HistoryState::Running,
        "still walking"
    );
    assert!(
        rt.state.search.searching(),
        "the bar offers Stop while it walks"
    );
    assert!(
        rect(&rt, FindProgressKey::raw().as_str()).is_some(),
        "and shows progress"
    );
    assert!(
        rect(&rt, FindStopKey::raw().as_str()).is_some(),
        "the Stop control is mounted"
    );
    let scanned = rt.state.search.history.scanned;
    let hits = rt.state.search.hits.len();
    assert!(scanned > 0);

    search(&mut rt, SearchMsg::Stop);
    assert_eq!(rt.state.search.history.state, HistoryState::Stopped);
    assert!(!rt.state.search.searching());
    assert_eq!(
        rt.state.search.hits.len(),
        hits,
        "stopping keeps what it found"
    );
    assert!(
        rt.state.search.progress_label().contains("stopped"),
        "{}",
        rt.state.search.progress_label()
    );

    // No page is walked after Stop, even as frames keep arriving.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.search.history.scanned, scanned);
    assert_eq!(rt.state.search.hits.len(), hits);
    assert_eq!(rt.state.search.history.state, HistoryState::Stopped);
}

#[test]
fn changing_the_query_cancels_the_previous_walk() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 6);
    with_query(&mut rt, "train");
    let first_id = rt.state.search.history.id;
    rt.frame(1.0 / 60.0);
    with_query(&mut rt, "photo");
    assert_ne!(
        rt.state.search.history.id, first_id,
        "a new query is a new session id"
    );
    let ids: std::collections::HashSet<&String> =
        rt.state.search.hits.iter().map(|h| &h.msg_id).collect();
    assert_eq!(ids.len(), rt.state.search.hits.len());
    assert!(
        rt.state
            .search
            .hits
            .iter()
            .all(|h| h.snippet.to_lowercase().contains("photo")),
        "no stale hits from the previous needle"
    );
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
        SearchMsg::Scope(booplet_rune::search_state::Scope::Messages),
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
        SearchMsg::Scope(booplet_rune::search_state::Scope::Chats),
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
    // The mock index is what fills message results in a mock build; a live
    // backend without a local index (its indexer has not opened, or the feature
    // is off) has no body store, so the layer shows none rather than inventing
    // them. `a_live_index_answer_*` below covers the backend that does answer.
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
    assert!(
        !live_like.backend.can_search_messages(),
        "this fake has no index"
    );
    let fabricated = live_like
        .search
        .rows
        .iter()
        .filter(|r| matches!(r, Row::Message(_)))
        .count();
    assert_eq!(fabricated, 0, "the fake live room has no loaded messages");
}

/// A live jump into old history answers with a context window (the SDK's
/// `/context`): the conversation says it is not the live tail, is read-only, and
/// a single control returns to the newest messages.
#[test]
fn a_context_window_shows_a_back_to_latest_banner_and_is_read_only() {
    let (tx, rx) = std::sync::mpsc::channel();
    let backend = Rc::new(fake_live());
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    let chat = rt.state.selected.clone();
    assert!(!chat.is_empty(), "the fake live account has one chat");
    let rows = vec![
        Msg::new("$old", "Maya", "the radiator is fixed", false, 10),
        Msg::new("$target", "Maya", "we booked the table for 8", false, 20),
    ];
    tx.send(BackendEvent::TimelineContext {
        chat_id: chat,
        target: "$target".into(),
        rows,
    })
    .expect("the event channel is open");
    settle(&mut rt, 10);

    assert_eq!(rt.state.context_hit.as_deref(), Some("$target"));
    assert_eq!(rt.state.timeline.len(), 2, "the context rows are shown");
    assert!(
        rect(&rt, ContextBannerKey::raw().as_str()).is_some(),
        "the banner is mounted"
    );
    assert!(
        rect(&rt, ContextNewerKey::raw().as_str()).is_some(),
        "the window offers a forward page (booplet-38b)"
    );
    assert_eq!(
        rt.state.flash.as_deref(),
        Some("$target"),
        "the target is rung"
    );

    // The context-window rule is independent of the write build: a mock state
    // (which can normally send) is read-only while a context window is up.
    let mut mock = AppState::fixture();
    assert!(mock.can_compose());
    mock.context_hit = Some("$target".into());
    assert!(
        !mock.can_compose(),
        "a context window is read-only even on a writable backend"
    );
    mock.context_hit = None;
    assert!(mock.can_compose());

    apply(&mut rt, AppMsg::BackToLatest);
    settle(&mut rt, 6);
    assert!(rt.state.context_hit.is_none(), "back to the live tail");
    assert!(rect(&rt, ContextBannerKey::raw().as_str()).is_none());
    assert!(rect(&rt, BackToLatestKey::raw().as_str()).is_none());
}

/// The booplet-38b acceptance, at the state-machine level: returning from a
/// context window puts the caret back in a writable composer. The mock is the
/// writable backend here (a `live` build without `live-write` is read-only
/// everywhere, which is why the live half is the user's manual check).
#[test]
fn back_to_latest_restores_a_writable_composer() {
    let mut rt = runtime(AppState::fixture(), 1000.0, 800.0);
    rt.state.context_hit = Some("$target".into());
    rt.state.composer.focused = false;
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.can_compose(), "the window is read-only");

    apply(&mut rt, AppMsg::BackToLatest);
    settle(&mut rt, 4);
    assert!(rt.state.context_hit.is_none());
    assert!(rt.state.can_compose(), "the composer is writable again");
    assert!(rt.state.composer.focused, "and the caret is back in it");
}

/// Escape is one layer per press, and the context window sits under the find
/// bar and the message menus: find bar → menu → context window → shell.
#[test]
fn escape_leaves_the_context_window_one_layer_at_a_time() {
    let (tx, rx) = std::sync::mpsc::channel();
    let backend = Rc::new(fake_live());
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    let chat = rt.state.selected.clone();
    tx.send(BackendEvent::TimelineContext {
        chat_id: chat.clone(),
        target: "$target".into(),
        rows: vec![Msg::new(
            "$target",
            "Maya",
            "we booked the table",
            false,
            20,
        )],
    })
    .expect("the event channel is open");
    settle(&mut rt, 6);
    assert_eq!(rt.state.context_hit.as_deref(), Some("$target"));

    // The find bar opens over the window: Escape closes the bar only.
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 4);
    assert!(rt.state.search.find, "the find bar is open");
    key(&mut rt, Key::Escape);
    settle(&mut rt, 2);
    assert!(!rt.state.search.find, "Escape closed the find bar");
    assert_eq!(
        rt.state.context_hit.as_deref(),
        Some("$target"),
        "and left the context window open"
    );

    // A message menu over the window: Escape closes the menu only.
    apply(&mut rt, AppMsg::MessageMenu(Some("$target".into())));
    settle(&mut rt, 4);
    assert!(rt.state.menus.message.is_some(), "the menu is open");
    key(&mut rt, Key::Escape);
    settle(&mut rt, 2);
    assert!(rt.state.menus.message.is_none(), "Escape closed the menu");
    assert_eq!(
        rt.state.context_hit.as_deref(),
        Some("$target"),
        "and left the context window open"
    );

    // The next Escape leaves the window for the live tail; the one after that
    // has nothing left to close.
    key(&mut rt, Key::Escape);
    settle(&mut rt, 4);
    assert!(rt.state.context_hit.is_none(), "the window closed");
    assert!(rt.state.pending_context.is_none());
    key(&mut rt, Key::Escape);
    settle(&mut rt, 2);
    assert!(rt.state.context_hit.is_none(), "nothing else was open");
}

/// A forward page of a context window (booplet-38b): the chord asks the
/// backend once per page, the rows append, and the answer at the tail retires
/// the affordance and says there is nothing newer.
#[test]
fn forward_paging_from_a_context_window_reaches_the_tail() {
    let (tx, rx) = std::sync::mpsc::channel();
    let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Rc::new(ForwardingLive {
        newer: calls.clone(),
    });
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    let chat = rt.state.selected.clone();
    tx.send(BackendEvent::TimelineContext {
        chat_id: chat.clone(),
        target: "$target".into(),
        rows: vec![Msg::new(
            "$target",
            "Maya",
            "we booked the table",
            false,
            20,
        )],
    })
    .expect("the event channel is open");
    settle(&mut rt, 6);
    assert_eq!(rt.state.context_hit.as_deref(), Some("$target"));

    // Ctrl+Shift+N pages forward; a second press while the page is in flight
    // does not ask again.
    chord(&mut rt, Key::Command('N'));
    assert_eq!(calls.borrow().len(), 1, "the backend was asked once");
    assert_eq!(calls.borrow()[0].0, chat);
    assert!(rt.state.loading_newer);
    chord(&mut rt, Key::Command('N'));
    assert_eq!(calls.borrow().len(), 1, "one page in flight at a time");

    // The page lands as an ordinary append and clears the in-flight state.
    tx.send(BackendEvent::TimelineChanges {
        chat_id: chat.clone(),
        changes: vec![TimelineChange::Insert {
            at: 1,
            rows: vec![Msg::new("$newer", "Maya", "see you at 8", false, 30)],
        }],
    })
    .expect("the event channel is open");
    settle(&mut rt, 4);
    assert!(!rt.state.loading_newer, "the page answered the request");
    assert!(
        rt.state.timeline.iter().any(|m| m.id == "$newer"),
        "the newer row is in the window"
    );

    // The backend says the window now holds the room's newest event: the
    // affordance retires and the chord answers instead of paging nothing.
    tx.send(BackendEvent::TimelineEnd {
        chat_id: chat,
        at_end: true,
    })
    .expect("the event channel is open");
    settle(&mut rt, 4);
    assert!(rt.state.context_at_end);
    // The button leaves the tree through Rune's exit presence (~0.5 s); the
    // state is what decides, and the drawn control is gone once it lands.
    settle(&mut rt, 40);
    assert!(
        rect(&rt, ContextNewerKey::raw().as_str()).is_none(),
        "no Newer button at the tail"
    );
    chord(&mut rt, Key::Command('N'));
    assert_eq!(calls.borrow().len(), 1, "nothing newer left to ask for");
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("newest messages")),
        "the key says why it did nothing"
    );
}

/// booplet-us9: a context window's floating pill names the window's newest
/// ("Newest here", not the live tail's "Latest") and, pressed at the window's
/// bottom, asks for the next forward page. The live timeline keeps "Latest".
#[test]
fn the_context_pill_says_newest_here_and_pages_forward_at_the_bottom() {
    let (tx, rx) = std::sync::mpsc::channel();
    let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
    let backend = Rc::new(ForwardingLive {
        newer: calls.clone(),
    });
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    let chat = rt.state.selected.clone();
    tx.send(BackendEvent::TimelineContext {
        chat_id: chat.clone(),
        target: "$target".into(),
        rows: vec![Msg::new(
            "$target",
            "Maya",
            "we booked the table",
            false,
            20,
        )],
    })
    .expect("the event channel is open");
    settle(&mut rt, 6);

    // At the window's bottom (`show_latest` false) the pill is still mounted
    // because a newer page exists, and it names this window's newest message.
    rt.state.show_latest = false;
    rt.invalidate();
    settle(&mut rt, 2);
    assert!(
        rect(&rt, LatestKey::raw().as_str()).is_some(),
        "the context pill stays at the window's bottom"
    );
    assert!(has_text(&rt, "Newest here"), "the pill names the window");
    assert!(!has_text(&rt, "Latest"), "not the live tail's label");

    assert!(
        click(&mut rt, LatestKey::raw().as_str()),
        "the pill is pressable"
    );
    settle(&mut rt, 2);
    assert_eq!(
        calls.borrow().len(),
        1,
        "pressing it at the bottom pages forward"
    );
    assert_eq!(calls.borrow()[0].0, chat);

    // Once the window holds the room's newest event there is nothing newer to
    // ask for, so the pill retires at the bottom.
    tx.send(BackendEvent::TimelineEnd {
        chat_id: chat,
        at_end: true,
    })
    .expect("the event channel is open");
    settle(&mut rt, 40);
    assert!(
        rect(&rt, LatestKey::raw().as_str()).is_none(),
        "no pill at the window's tail"
    );

    // A normal timeline keeps the existing label and behaviour: the helper is
    // the one source for both, and at rest (no context, not scrolled up) no
    // pill is mounted.
    assert_eq!(
        booplet_rune::view::timeline::latest_pill_text(false),
        "Latest"
    );
    assert_eq!(
        booplet_rune::view::timeline::latest_pill_text(true),
        "Newest here"
    );
    let normal = runtime(AppState::fixture(), 1000.0, 800.0);
    assert!(!has_text(&normal, "Newest here"));
}

/// A live-like backend that records forward-page requests (the fake is the
/// context window's transport; the UI never needs a real Matrix client).
struct ForwardingLive {
    newer: Rc<std::cell::RefCell<Vec<(String, usize)>>>,
}

impl booplet_ui_model::backend::Backend for ForwardingLive {
    fn label(&self) -> &str {
        "live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn chats(&self) -> Vec<booplet_ui_model::model::Chat> {
        vec![booplet_ui_model::model::Chat::empty(
            "live-1",
            "Maya Chen",
            booplet_ui_model::model::Network::WhatsApp,
        )]
    }
    fn open_chat(&self, _id: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn request_newer(&self, chat_id: &str, limit: usize) {
        self.newer.borrow_mut().push((chat_id.to_string(), limit));
    }
}

fn fake_live() -> impl booplet_ui_model::backend::Backend {
    struct Live;
    impl booplet_ui_model::backend::Backend for Live {
        fn label(&self) -> &str {
            "live"
        }
        fn is_live(&self) -> bool {
            true
        }
        fn chats(&self) -> Vec<booplet_ui_model::model::Chat> {
            vec![booplet_ui_model::model::Chat::empty(
                "live-1",
                "Maya Chen",
                booplet_ui_model::model::Network::WhatsApp,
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
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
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

// ---------------------------------------------------------------------------
// Global message search over a backend's local index (booplet-2th)
// ---------------------------------------------------------------------------

/// What a scripted indexed backend saw.
#[derive(Default)]
struct IndexScript {
    requests: Vec<booplet_ui_model::global_search::Request>,
    contexts: Vec<(String, String)>,
    /// Every `set_search_active` call, in order (booplet-8id).
    search_active: Vec<bool>,
}

/// A live-like backend whose global message search is answered by the test:
/// `search_messages` records the request, and the test feeds the batch back
/// through the event channel, so the whole UI path (request, merge, jump) is
/// exercised without a homeserver.
struct IndexedLive {
    script: Rc<std::cell::RefCell<IndexScript>>,
}

impl booplet_ui_model::backend::Backend for IndexedLive {
    fn label(&self) -> &str {
        "live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn chats(&self) -> Vec<booplet_ui_model::model::Chat> {
        use booplet_ui_model::model::{Chat, Network};
        vec![
            Chat::empty("live-1", "Maya Chen", Network::WhatsApp),
            Chat::empty("live-2", "Family", Network::Signal),
        ]
    }
    fn open_chat(&self, _id: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn can_search_messages(&self) -> bool {
        true
    }
    fn search_messages(&self, request: booplet_ui_model::global_search::Request) {
        self.script.borrow_mut().requests.push(request);
    }
    fn set_search_active(&self, active: bool) {
        self.script.borrow_mut().search_active.push(active);
    }
    fn request_context(&self, chat_id: &str, msg_id: &str) {
        self.script
            .borrow_mut()
            .contexts
            .push((chat_id.to_string(), msg_id.to_string()));
    }
}

fn indexed_hit(chat_id: &str, chat_name: &str, msg_id: &str, ts: i64, body: &str) -> Hit {
    Hit {
        msg_id: msg_id.to_string(),
        chat_id: chat_id.to_string(),
        chat_name: chat_name.to_string(),
        sender: "Maya".to_string(),
        snippet: body.to_string(),
        ranges: std::iter::once(0..8).collect(),
        ts,
    }
}

fn message_ids(rt: &Runtime<AppState>) -> Vec<String> {
    rt.state
        .search
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Message(hit) => Some(hit.msg_id.clone()),
            _ => None,
        })
        .collect()
}

fn batch(
    generation: u64,
    hits: Vec<Hit>,
    more: bool,
    next: Option<booplet_ui_model::global_search::Cursor>,
) -> BackendEvent {
    BackendEvent::MessageSearch(booplet_ui_model::global_search::Batch {
        generation,
        needle: "radiator".to_string(),
        hits,
        scanned: 400,
        more,
        next,
    })
}

#[test]
fn a_live_index_answer_fills_the_global_list_and_a_click_jumps_across_chats() {
    let script = Rc::new(std::cell::RefCell::new(IndexScript::default()));
    let backend = Rc::new(IndexedLive {
        script: Rc::clone(&script),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 4);
    with_query(&mut rt, "radiator");
    settle(&mut rt, 4);

    let request = script
        .borrow()
        .requests
        .first()
        .cloned()
        .expect("typing asks the index");
    assert_eq!(request.needle, "radiator");
    assert_eq!(
        request.after, None,
        "the first page starts at the newest row"
    );

    let cursor = booplet_ui_model::global_search::Cursor {
        ts: 200_000,
        event_id: "$new".to_string(),
    };
    tx.send(batch(
        request.generation,
        vec![indexed_hit(
            "live-2",
            "Family",
            "$new",
            200,
            "the radiator hums",
        )],
        true,
        Some(cursor.clone()),
    ))
    .expect("the event channel is open");
    settle(&mut rt, 6);

    assert_eq!(message_ids(&rt), vec!["$new"], "the index rows are shown");
    assert!(
        rt.state
            .search
            .rows
            .iter()
            .any(|row| matches!(row, Row::Older)),
        "a bounded scan with more rows offers 'search older'"
    );

    // A batch for a superseded query is dropped.
    tx.send(batch(
        999,
        vec![indexed_hit(
            "live-2",
            "Family",
            "$stale",
            300,
            "radiator stale",
        )],
        false,
        None,
    ))
    .expect("the event channel is open");
    settle(&mut rt, 3);
    assert_eq!(message_ids(&rt), vec!["$new"]);

    // "Search older" continues from the cursor and appends the older hit.
    search(&mut rt, SearchMsg::Older);
    settle(&mut rt, 3);
    let continuation = script
        .borrow()
        .requests
        .last()
        .cloned()
        .expect("a continuation request");
    assert_eq!(continuation.after, Some(cursor));
    assert_eq!(continuation.generation, request.generation);
    tx.send(batch(
        continuation.generation,
        vec![indexed_hit(
            "live-2",
            "Family",
            "$old",
            100,
            "the radiator again",
        )],
        false,
        None,
    ))
    .expect("the event channel is open");
    settle(&mut rt, 6);
    assert_eq!(
        message_ids(&rt),
        vec!["$new", "$old"],
        "older results append, newest first"
    );
    assert!(
        !rt.state
            .search
            .rows
            .iter()
            .any(|row| matches!(row, Row::Older)),
        "no continuation row once the scan reached the end"
    );

    // Clicking a hit in a chat that was never opened switches to it and asks for
    // the SDK's context window (the qcv jump for an unloaded hit).
    let index = rt
        .state
        .search
        .rows
        .iter()
        .position(|row| matches!(row, Row::Message(hit) if hit.msg_id == "$old"))
        .unwrap_or(0);
    search(&mut rt, SearchMsg::Pick(index));
    settle(&mut rt, 6);
    assert_eq!(rt.state.selected, "live-2");
    assert!(!rt.state.search.open);
    assert_eq!(rt.state.pending_context.as_deref(), Some("$old"));
    assert!(
        script
            .borrow()
            .contexts
            .iter()
            .any(|(chat, msg)| chat == "live-2" && msg == "$old"),
        "the jump asks for a context window in the hit's chat"
    );
}

#[test]
fn a_live_index_answer_is_ignored_for_a_different_needle() {
    let script = Rc::new(std::cell::RefCell::new(IndexScript::default()));
    let backend = Rc::new(IndexedLive {
        script: Rc::clone(&script),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    search(&mut rt, SearchMsg::Open);
    with_query(&mut rt, "radiator");
    settle(&mut rt, 3);
    let generation = script.borrow().requests[0].generation;
    with_query(&mut rt, "boiler");
    settle(&mut rt, 3);

    let mut stale = batch(
        generation,
        vec![indexed_hit("live-2", "Family", "$new", 200, "the radiator")],
        false,
        None,
    );
    if let BackendEvent::MessageSearch(ref mut b) = stale {
        b.needle = "radiator".to_string();
    }
    tx.send(stale).expect("the event channel is open");
    settle(&mut rt, 3);
    assert_eq!(
        message_ids(&rt),
        Vec::<String>::new(),
        "a batch for the previous needle cannot land in the new list"
    );

    // The new needle's own request is the one that fills it.
    let latest = script.borrow().requests.last().cloned().expect("a request");
    assert_eq!(latest.needle, "boiler");
    tx.send(BackendEvent::MessageSearch(
        booplet_ui_model::global_search::Batch {
            generation: latest.generation,
            needle: "boiler".to_string(),
            hits: vec![indexed_hit(
                "live-2",
                "Family",
                "$b",
                200,
                "the boiler serial",
            )],
            scanned: 10,
            more: false,
            next: None,
        },
    ))
    .expect("the event channel is open");
    settle(&mut rt, 3);
    assert_eq!(message_ids(&rt), vec!["$b"]);
}

// ---------------------------------------------------------------------------
// Filter chips over the global results (booplet-cup)
// ---------------------------------------------------------------------------

/// Every row's chat, when the UI still knows it.
fn row_chats(rt: &Runtime<AppState>) -> Vec<&booplet_ui_model::model::Chat> {
    rt.state
        .search
        .rows
        .iter()
        .filter_map(|row| match row {
            Row::Chat(hit) => rt.state.chat(&hit.chat_id),
            Row::Message(hit) => rt.state.chat(&hit.chat_id),
            Row::Older => None,
        })
        .collect()
}

#[test]
fn network_and_kind_chips_narrow_the_chat_and_message_lists() {
    let mut rt = runtime(AppState::fixture(), 1200.0, 900.0);
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 10);
    with_query(&mut rt, NEEDLE);
    settle(&mut rt, 6);

    // The filter row is drawn: a network choice, a DM/group choice and a time
    // window, each a named button (a Tab stop and a press).
    for key in [
        SearchFilterKey::new("network-any"),
        SearchFilterKey::new("kind-dms"),
        SearchFilterKey::new("kind-groups"),
        SearchFilterKey::new("time-day"),
        SearchFilterKey::new("time-year"),
    ] {
        assert!(
            rect(&rt, key.as_str()).is_some(),
            "{} is mounted",
            key.as_str()
        );
    }
    assert!(
        !rt.state.search.rows.is_empty(),
        "the unfiltered list has rows to narrow"
    );

    // One network: every remaining row belongs to a chat on it. The network is
    // taken from the list itself, so the chosen filter must keep at least the
    // row it came from.
    let network = row_chats(&rt)
        .first()
        .map(|chat| chat.network)
        .expect("the unfiltered list has rows");
    search(&mut rt, SearchMsg::FilterNetwork(Some(network)));
    settle(&mut rt, 4);
    assert_eq!(rt.state.search.network, Some(network));
    assert!(
        !row_chats(&rt).is_empty(),
        "the chosen network keeps its own row"
    );
    assert!(
        row_chats(&rt).iter().all(|chat| chat.network == network),
        "every row is on the chosen network"
    );

    // DMs only, on the same network. Empty is fine; a row that is there must be
    // a DM.
    search(&mut rt, SearchMsg::FilterKind(ChatKind::Dms));
    settle(&mut rt, 4);
    assert!(
        row_chats(&rt).iter().all(|chat| chat.is_dm),
        "a DM filter never shows a group"
    );
    search(&mut rt, SearchMsg::FilterKind(ChatKind::Groups));
    settle(&mut rt, 4);
    assert!(
        row_chats(&rt).iter().all(|chat| !chat.is_dm),
        "a group filter never shows a DM"
    );

    // A second press on the active chip clears that filter; clearing the network
    // chip too leaves everything (the chip is its own off switch).
    search(&mut rt, SearchMsg::FilterKind(ChatKind::Groups));
    search(&mut rt, SearchMsg::FilterNetwork(None));
    settle(&mut rt, 4);
    assert_eq!(rt.state.search.kind, ChatKind::Any);
    assert_eq!(rt.state.search.network, None);
    assert!(!rt.state.search.rows.is_empty());
}

#[test]
fn a_time_chip_bounds_message_rows_by_their_own_timestamp() {
    let mut rt = runtime(AppState::fixture(), 1200.0, 900.0);
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 10);

    // A row the mock history does not have: an archived radiator mention ten
    // days old, in a chat the index already holds. Only the time filter can
    // decide whether it is a hit.
    let now = rt.state.now;
    let selected = rt.state.selected.clone();
    let mut old = rt
        .state
        .search
        .index
        .iter()
        .find(|row| row.chat_id != selected)
        .cloned()
        .expect("the mock index has a row in another chat");
    old.msg_id = "$archived-radiator".to_string();
    old.body = "archived radiator note".to_string();
    old.ts = now - 10 * 86_400;
    rt.state.search.index.push(old);
    with_query(&mut rt, "archived radiator");
    settle(&mut rt, 4);
    assert_eq!(
        message_ids(&rt),
        vec!["$archived-radiator"],
        "the old row is found with no window"
    );

    search(&mut rt, SearchMsg::FilterTime(TimeRange::Day));
    settle(&mut rt, 4);
    assert!(
        message_ids(&rt).is_empty(),
        "a ten-day-old row is outside 'past day'"
    );
    assert!(
        rect(&rt, SearchEmptyKey::raw().as_str()).is_some(),
        "the empty state replaces the list"
    );

    // Past year includes it again: the filter is a window, not a switch-off.
    search(&mut rt, SearchMsg::FilterTime(TimeRange::Year));
    settle(&mut rt, 4);
    assert_eq!(message_ids(&rt), vec!["$archived-radiator"]);

    // A chat whose newest activity is older than the window is not a chat row.
    let target = rt
        .state
        .chats
        .iter_mut()
        .find(|chat| !chat.archived)
        .expect("a chat");
    let name = target.name.clone();
    target.ts = now - 10 * 86_400;
    with_query(&mut rt, &name);
    settle(&mut rt, 4);
    search(&mut rt, SearchMsg::FilterTime(TimeRange::Day));
    settle(&mut rt, 4);
    assert!(
        !rt.state
            .search
            .rows
            .iter()
            .any(|row| matches!(row, Row::Chat(hit) if hit.name == name)),
        "a chat older than the window has no chat row"
    );
}

#[test]
fn a_filter_change_asks_the_index_and_the_continuation_keeps_it() {
    let script = Rc::new(std::cell::RefCell::new(IndexScript::default()));
    let backend = Rc::new(IndexedLive {
        script: Rc::clone(&script),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 4);
    with_query(&mut rt, "radiator");
    settle(&mut rt, 4);

    let first = script
        .borrow()
        .requests
        .first()
        .cloned()
        .expect("the first page");
    assert_eq!(
        first.filters,
        booplet_ui_model::global_search::Filters::default()
    );

    // A chip is a new query: a new generation, no cursor, the filter attached.
    search(&mut rt, SearchMsg::FilterNetwork(Some(Network::Signal)));
    settle(&mut rt, 4);
    let filtered = script
        .borrow()
        .requests
        .last()
        .cloned()
        .expect("the filtered page");
    assert_ne!(filtered.generation, first.generation);
    assert_eq!(filtered.after, None);
    assert_eq!(filtered.filters.network, Some(Network::Signal));

    search(&mut rt, SearchMsg::FilterTime(TimeRange::Week));
    settle(&mut rt, 4);
    let timed = script
        .borrow()
        .requests
        .last()
        .cloned()
        .expect("the timed page");
    assert!(timed.filters.since_ts.is_some());
    assert_eq!(timed.filters.network, Some(Network::Signal));

    // The answer offers a continuation; "search older" repeats the same filters
    // and generation instead of asking with the chips' current state.
    let cursor = booplet_ui_model::global_search::Cursor {
        ts: 200_000,
        event_id: "$new".to_string(),
    };
    tx.send(batch(
        timed.generation,
        vec![indexed_hit(
            "live-2",
            "Family",
            "$new",
            200,
            "the radiator hums",
        )],
        true,
        Some(cursor.clone()),
    ))
    .expect("the event channel is open");
    settle(&mut rt, 4);
    search(&mut rt, SearchMsg::Older);
    settle(&mut rt, 3);
    let continuation = script
        .borrow()
        .requests
        .last()
        .cloned()
        .expect("the continuation");
    assert_eq!(continuation.after, Some(cursor));
    assert_eq!(continuation.generation, timed.generation);
    assert_eq!(continuation.filters, timed.filters);
}

#[test]
fn the_live_backend_is_told_when_the_global_layer_opens_and_closes() {
    // booplet-8id: the indexer's /messages backfill pauses between pages while
    // the layer is up. The UI is the one that knows, so it tells the backend.
    let script = Rc::new(std::cell::RefCell::new(IndexScript::default()));
    let backend = Rc::new(IndexedLive {
        script: Rc::clone(&script),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let mut rt = runtime(
        AppState::with_backend_for_test(backend, Some(rx)),
        1000.0,
        800.0,
    );
    let _tx = tx;

    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 3);
    assert_eq!(
        script.borrow().search_active.last().copied(),
        Some(true),
        "opening the layer pauses the backfill"
    );

    search(&mut rt, SearchMsg::Close);
    settle(&mut rt, 3);
    assert_eq!(
        script.borrow().search_active.last().copied(),
        Some(false),
        "closing it resumes"
    );

    // Opening the find bar closes the global layer too (the two share a corner),
    // so it also clears the flag.
    search(&mut rt, SearchMsg::Open);
    settle(&mut rt, 3);
    search(&mut rt, SearchMsg::FindInChat);
    settle(&mut rt, 3);
    assert_eq!(
        script.borrow().search_active.last().copied(),
        Some(false),
        "the find bar is not a global search"
    );
}
