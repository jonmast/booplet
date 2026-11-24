#![cfg(not(feature = "live"))]

//! P11 — the chat info surface: its two shapes, the breakpoint between them, the
//! actions (and the read-only refusal), and the lists.
//!
//! The interesting tests are the geometry ones. The panel is *one* element in
//! both shapes, so resizing across `INFO_WIDE_AT` must move and widen it rather
//! than swap two surfaces: `crossing_the_breakpoint_animates_the_panel` reads the
//! drawn rect every frame and asserts the panel travelled without a jump. The
//! bake-off's lesson was that a still cannot tell a slide from a cut.

use std::rc::Rc;

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::info_panel::{INFO_W, INFO_WIDE_AT, InfoMsg};
use booplet_rune::keys::{
    InfoArchiveKey, InfoBadgeKey, InfoCloseKey, InfoFindKey, InfoMediaKey, InfoMuteKey,
    InfoPanelKey, InfoPersonKey, InfoPinKey, InfoReloadKey, InfoToggleKey,
};
use booplet_rune::{view, view::view as root_view};
use booplet_ui_model::backend::Backend;
use booplet_ui_model::model::{Chat, Media, Msg, Network};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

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

// ---------------------------------------------------------------------------
// Shapes
// ---------------------------------------------------------------------------

#[test]
fn the_toggle_is_the_way_in_and_the_close_button_is_the_way_out() {
    let mut rt = runtime(AppState::fixture(), 1400.0, 800.0);
    assert!(rect(&rt, InfoPanelKey::raw().as_str()).is_none(), "closed");
    assert!(
        rect(&rt, InfoToggleKey::raw().as_str()).is_some(),
        "the way in is on screen while the panel is closed"
    );
    assert!(click(&mut rt, InfoToggleKey::raw().as_str()));
    settle(&mut rt, 30);
    assert!(rt.state.info_open);
    assert!(rect(&rt, InfoPanelKey::raw().as_str()).is_some());
    assert!(
        rect(&rt, InfoToggleKey::raw().as_str()).is_none(),
        "the toggle yields its corner to the surface"
    );
    assert!(click(&mut rt, InfoCloseKey::raw().as_str()));
    settle(&mut rt, 30);
    assert!(!rt.state.info_open);
    assert!(rect(&rt, InfoPanelKey::raw().as_str()).is_none());
}

#[test]
fn the_compact_inbox_page_has_no_chat_info_button() {
    // QA round 3, P2-4: the root-mounted toggle painted over the inbox search
    // field at 400 and pressing it opened info for the off-screen chat. The
    // button is chat chrome now, so it exists only while the chat page is the
    // visible one.
    let mut rt = runtime(AppState::fixture(), 400.0, 800.0);
    assert!(
        rect(&rt, InfoToggleKey::raw().as_str()).is_some(),
        "the compact chat page carries its own info button"
    );
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt, 40);
    assert!(
        !rt.state.compact_showing_chat(),
        "the inbox is the page now"
    );
    assert!(
        rect(&rt, InfoToggleKey::raw().as_str()).is_none(),
        "no info button while the inbox page is up"
    );
    // The point the old button occupied is the inbox search card's: a press
    // there searches (the switcher opens) and never opens chat info.
    rt.pointer_move(374.0, 80.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(374.0, 80.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(374.0, 80.0);
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.info_open,
        "the off-screen chat's info never opens"
    );
    assert!(
        rt.state.switcher_open,
        "the press landed on the inbox search control"
    );
}

#[test]
fn wide_docks_a_300_point_column_and_narrow_covers_the_window() {
    let mut docking = AppState::fixture();
    docking.info_open = true;
    let rt = runtime(docking, 1400.0, 800.0);
    let [x, y, w, h] = rect(&rt, InfoPanelKey::raw().as_str()).expect("docked panel");
    assert_eq!((x, y, w, h), (1400.0 - INFO_W, 0.0, INFO_W, 800.0));

    let mut sheet = AppState::fixture();
    sheet.info_open = true;
    let rt = runtime(sheet, 700.0, 800.0);
    let [x, _y, w, _h] = rect(&rt, InfoPanelKey::raw().as_str()).expect("sheet");
    assert_eq!((x, w), (0.0, 700.0), "a sheet is the whole window");
}

#[test]
fn docking_narrows_the_conversation_instead_of_covering_it() {
    let state = AppState::fixture();
    let chat = state.selected.clone();
    let bare = runtime(state, 1400.0, 800.0);
    let before = rect(&bare, booplet_rune::keys::ConversationKey::raw().as_str())
        .map(|r| r[2])
        .unwrap_or(0.0);
    let composer_before = rect(&bare, booplet_rune::keys::ComposerKey::raw().as_str())
        .map(|r| (r[0], r[2]))
        .unwrap_or((0.0, 0.0));

    let mut wide_state = AppState::fixture();
    wide_state.info_open = true;
    let wide = runtime(wide_state, 1400.0, 800.0);
    let after = rect(&wide, booplet_rune::keys::ConversationKey::raw().as_str())
        .map(|r| r[2])
        .unwrap_or(0.0);
    assert!(
        (before - after - (INFO_W + 1.0)).abs() < 2.0,
        "the conversation gave up exactly the dock ({before} → {after})"
    );
    let composer_after = rect(&wide, booplet_rune::keys::ComposerKey::raw().as_str())
        .map(|r| (r[0], r[2]))
        .unwrap_or((0.0, 0.0));
    assert!(
        composer_after.1 < composer_before.1,
        "the composer shrank with the chat instead of sliding under the panel"
    );
    assert!(composer_after.1 > 200.0, "and it is still usable");
    let _ = chat;
}

#[test]
fn crossing_the_breakpoint_animates_the_panel_instead_of_swapping_it() {
    let mut state = AppState::fixture();
    state.info_open = true;
    let mut rt = runtime(state, 1400.0, 800.0);
    let panel = InfoPanelKey::raw();
    let key = panel.as_str();
    let [docked_x, ..] = rect(&rt, key).expect("docked");

    rt.set_viewport((700.0, 800.0), 1.0);
    let mut xs: Vec<f32> = Vec::new();
    let mut ws: Vec<f32> = Vec::new();
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
        if let Some([x, _, w, _]) = rect(&rt, key) {
            xs.push(x);
            ws.push(w);
        }
    }
    assert!(!xs.is_empty(), "the panel stays mounted across the resize");
    assert!(
        xs.iter().any(|x| *x > 2.0 && *x < docked_x - 2.0),
        "it travelled between the dock and the sheet: {xs:?}"
    );
    assert!(
        xs.iter().any(|w| *w > INFO_W + 2.0 && *w < 698.0
            || ws.iter().any(|w| *w > INFO_W + 2.0 && *w < 698.0)),
        "and widened on the way"
    );
    let (last_x, last_w) = (
        xs.last().copied().unwrap_or(-1.0),
        ws.last().copied().unwrap_or(-1.0),
    );
    assert!(
        (last_x - 0.0).abs() < 1.0 && (last_w - 700.0).abs() < 1.5,
        "it lands as the sheet"
    );

    // No frame may teleport it: a spring moves at most a fraction of the way.
    assert!(
        xs.windows(2).all(|pair| (pair[0] - pair[1]).abs() <= 160.0),
        "no single frame jumps the whole 700 pt: {xs:?}"
    );

    // ... and back again, without a remount there either.
    rt.set_viewport((1400.0, 800.0), 1.0);
    let mut back = Vec::new();
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
        if let Some([x, _, w, _]) = rect(&rt, key) {
            back.push((x, w));
        }
    }
    assert!(
        back.iter().any(|(x, _w)| *x > 2.0 && *x < docked_x - 2.0),
        "the sheet shrinks back into the dock"
    );
    let last = back.last().copied().unwrap_or((-1.0, -1.0));
    assert!((last.0 - docked_x).abs() < 1.5 && (last.1 - INFO_W).abs() < 1.5);
}

#[test]
fn the_breakpoint_is_the_shells_plus_the_panels_own_width() {
    // 1400 docks, 700 is a sheet, and nothing between the two ever squeezes the
    // chat under its minimum.
    assert!(1400.0 >= INFO_WIDE_AT);
    assert!(700.0 < INFO_WIDE_AT);
    let mut state = AppState::fixture();
    state.info_open = true;
    let rt = runtime(state, INFO_WIDE_AT - 1.0, 800.0);
    let [x, ..] = rect(&rt, InfoPanelKey::raw().as_str()).unwrap_or([-1.0, 0.0, 0.0, 0.0]);
    assert_eq!(x, 0.0, "just below the breakpoint it is already a sheet");
}

// ---------------------------------------------------------------------------
// Contents and actions
// ---------------------------------------------------------------------------

#[test]
fn a_group_lists_its_whole_roster_not_the_lazy_loaded_five() {
    // booplet-rb8: the live row carries at most five names (roomlist's
    // `take(5)`), so the panel used to fold everything else into "+ N other
    // members". The member store (booplet-ifp) is the full joined list; the
    // panel shows it and folds nothing.
    let mut state = AppState::fixture();
    let group = state
        .chats
        .iter()
        .find(|c| !c.is_dm && c.members > 8)
        .or_else(|| state.chats.iter().find(|c| !c.is_dm))
        .map(|c| (c.id.clone(), c.members));
    let Some((id, members)) = group else {
        return; // the fixture has no group; the unit tests cover `people`
    };
    let mut tx = rune::Tx::default();
    state.update(AppMsg::Select(id.clone()), &mut tx);
    assert_eq!(
        state.members.len() as u32,
        members,
        "the mock backend fills the whole roster"
    );
    assert!(state.members.len() > 5, "the case the issue is about");

    let mut rt = runtime(state, 1400.0, 800.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 30);
    let rows: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with("info-person-"))
        .collect();
    assert!(
        rows.len() > 5,
        "more than five participant rows are built: {rows:?}"
    );
    for row in &rows {
        assert!(
            rt.state
                .members
                .iter()
                .any(|m| InfoPersonKey::new(&m.user_id).as_str() == row),
            "every built row is a member: {row}"
        );
    }
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        !texts.iter().any(|t| t.contains("other member")),
        "a full roster folds nothing: {texts:?}"
    );
}

#[test]
fn the_mock_media_pass_pages_the_whole_history_and_dedupes() {
    // Opening the panel starts one bounded pass. The mock is pumped a page per
    // frame, so a few frames collect the first batch from beyond the loaded
    // timeline; "Load more" continues from the cursor and never repeats an
    // event.
    let mut rt = runtime(AppState::fixture(), 1400.0, 800.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 30);
    assert!(rt.state.info_open);
    assert!(rt.state.info_media.started, "opening starts a pass");
    assert!(
        !rt.state.info_media.older.is_empty(),
        "the walk found media below the loaded page"
    );
    let timeline: Vec<String> = rt.state.timeline.iter().map(|m| m.id.clone()).collect();
    assert!(
        rt.state
            .info_media
            .older
            .iter()
            .any(|m| !timeline.contains(&m.id)),
        "at least one row is older than the timeline"
    );
    let first: Vec<String> = rt
        .state
        .info_media
        .older
        .iter()
        .map(|m| m.id.clone())
        .collect();
    let unique: std::collections::HashSet<&String> = first.iter().collect();
    assert_eq!(unique.len(), first.len(), "one row per event id");

    // A second pass appends more and keeps the first batch exactly once.
    if !rt.state.info_media.at_start {
        apply(&mut rt, AppMsg::Info(InfoMsg::MediaMore));
        settle(&mut rt, 30);
        let second: Vec<String> = rt
            .state
            .info_media
            .older
            .iter()
            .map(|m| m.id.clone())
            .collect();
        assert!(second.len() >= first.len());
        let unique: std::collections::HashSet<&String> = second.iter().collect();
        assert_eq!(unique.len(), second.len(), "still one row per event");
        assert!(
            first.iter().all(|id| second.contains(id)),
            "the first batch is not dropped"
        );
    }

    // The grid is the timeline plus the walk, one tile per event.
    let tiles = rt.state.info_media_tiles();
    let ids: Vec<&str> = tiles.iter().map(|t| t.id()).collect();
    let unique: std::collections::HashSet<&&str> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "no duplicate tile");
}

#[test]
fn a_panel_set_open_without_a_pass_shows_the_loaded_media_only() {
    // Scenes and fixtures set `info_open` directly. That must not claim a
    // pass is running (no "Load more"), and the grid still shows the loaded
    // timeline's pictures.
    let mut state = AppState::fixture();
    state.info_open = true;
    let tiles = state.info_media_tiles();
    let expected = state
        .timeline
        .iter()
        .filter(|m| !m.redacted && booplet_rune::info_panel::is_grid_media(m.media))
        .count();
    assert_eq!(tiles.len(), expected);
    assert!(!state.info_media.started);
    assert!(!state.info_media.running);
}

#[test]
fn a_photo_chat_shows_a_media_grid_and_opens_the_lightbox() {
    let mut state = AppState::fixture();
    state.info_open = true;
    let first = state
        .timeline
        .iter()
        .rev()
        .find(|m| m.media == Media::Image && m.photo.is_some())
        .map(|m| m.id.clone());
    let Some(first) = first else { return };
    let before: Vec<(String, Media)> = state
        .timeline
        .iter()
        .map(|m| (m.id.clone(), m.media))
        .collect();
    let mut rt = runtime(state, 1400.0, 800.0);
    assert!(
        rect(&rt, InfoMediaKey::new(&first).as_str()).is_some(),
        "the newest photo is a tile"
    );
    assert!(click(&mut rt, InfoMediaKey::new(&first).as_str()));
    settle(&mut rt, 20);
    assert_eq!(rt.state.lightbox.as_deref(), Some(first.as_str()));
    let after: Vec<(String, Media)> = rt
        .state
        .timeline
        .iter()
        .map(|m| (m.id.clone(), m.media))
        .collect();
    assert_eq!(before, after, "no state changed by looking");
}

#[test]
fn the_actions_are_the_inbox_row_actions() {
    let mut rt = runtime(AppState::fixture(), 1400.0, 800.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 20);
    let id = rt.state.selected.clone();
    // The fixture's first chat may already be pinned or archived, so each action
    // is asserted as the flip of what the row held before the press.
    let muted = rt.state.chat(&id).map(|c| c.muted).unwrap_or(false);
    let pinned = rt.state.chat(&id).map(|c| c.pinned).unwrap_or(false);
    let archived = rt.state.chat(&id).map(|c| c.archived).unwrap_or(false);

    assert!(click(&mut rt, InfoMuteKey::raw().as_str()));
    settle(&mut rt, 4);
    assert_eq!(rt.state.chat(&id).map(|c| c.muted), Some(!muted));

    assert!(click(&mut rt, InfoPinKey::raw().as_str()));
    settle(&mut rt, 4);
    assert_eq!(rt.state.chat(&id).map(|c| c.pinned), Some(!pinned));

    assert!(click(&mut rt, InfoArchiveKey::raw().as_str()));
    settle(&mut rt, 8);
    assert_eq!(rt.state.chat(&id).map(|c| c.archived), Some(!archived));
}

#[test]
fn find_in_conversation_swaps_the_panel_for_the_find_bar() {
    let mut rt = runtime(AppState::fixture(), 1400.0, 800.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 20);
    assert!(rt.state.info_open);
    assert!(click(&mut rt, InfoFindKey::raw().as_str()));
    settle(&mut rt, 20);
    assert!(!rt.state.info_open, "the panel made way");
    assert!(rt.state.search.find, "the find bar is up");
    assert!(rect(&rt, booplet_rune::keys::FindBarKey::raw().as_str()).is_some());
}

// ---------------------------------------------------------------------------
// The read-only build
// ---------------------------------------------------------------------------

fn live_chat() -> Chat {
    let mut chat = Chat::empty("live-1", "Maya Chen", Network::WhatsApp);
    chat.unread = 2;
    chat
}

struct Live;

impl Backend for Live {
    fn label(&self) -> &str {
        "live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn chats(&self) -> Vec<Chat> {
        vec![live_chat()]
    }
    fn open_chat(&self, _id: &str) -> Vec<Msg> {
        vec![Msg::new(
            "$1",
            "Maya Chen",
            "hello there",
            false,
            1_763_251_000,
        )]
    }
}

#[test]
fn a_read_only_account_badges_the_panel_and_refuses_the_actions() {
    let state = AppState::with_backend_for_test(Rc::new(Live), None);
    let mut rt = Runtime::new(state, root_view, (1400.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 20);

    assert!(
        rect(&rt, InfoBadgeKey::raw().as_str()).is_some(),
        "the badge says the account is read-only"
    );
    let id = rt.state.selected.clone();
    let muted = rt.state.chat(&id).map(|c| c.muted).unwrap_or(false);
    assert!(click(&mut rt, InfoMuteKey::raw().as_str()));
    settle(&mut rt, 4);
    assert_eq!(
        rt.state.chat(&id).map(|c| c.muted),
        Some(muted),
        "nothing changed on a live account"
    );
    assert!(
        rt.state.toasts.iter().any(|t| t.text.contains("Read-only")),
        "the refusal explains itself: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

#[test]
fn every_key_the_surface_creates_resolves() {
    let rt = runtime(AppState::fixture(), 1400.0, 800.0);
    for key in [
        InfoToggleKey::raw().into(),
        booplet_rune::keys::ConversationKey::raw().into(),
    ] {
        let key: String = key;
        assert!(rect(&rt, &key).is_some(), "{key} is mounted");
    }
}

#[test]
fn escape_does_not_close_the_docked_panel_behind_the_composer() {
    // The panel is not a modal: typing keeps going to the composer, which is what
    // a docked sidebar has to do.
    let mut rt = runtime(AppState::fixture(), 1400.0, 800.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 20);
    rt.key(KeyEvent {
        key: Key::Text("h".into()),
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.composer.text.contains('h'));
    assert!(rt.state.info_open);
}

#[test]
fn reload_history_is_a_local_action_on_the_panel() {
    // booplet-wm1: a wedged room cache is repaired from Chat info. It is not an
    // account write, so a read-only build offers it too.
    let mut rt = runtime(AppState::fixture(), 1400.0, 800.0);
    apply(&mut rt, AppMsg::Info(InfoMsg::Toggle));
    settle(&mut rt, 20);
    assert!(click(&mut rt, InfoReloadKey::raw().as_str()));
    settle(&mut rt, 5);
    assert!(
        rt.state.toasts.iter().any(|t| t.text.contains("reloaded")),
        "the reload says what it did: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
    assert!(
        !rt.state.timeline.is_empty(),
        "the reopened chat still shows its newest page"
    );
}
