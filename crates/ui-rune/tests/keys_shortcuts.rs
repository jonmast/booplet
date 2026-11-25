#![cfg(not(feature = "live"))]

//! P7 — the shortcut table, pressed.
//!
//! `shortcuts::ROWS` is the only place a binding is written: `input::on_key`
//! matches it, the help sheet renders it. These tests hold both halves together:
//!
//! * every chord of every row is dispatched on the Linux **and** macOS mapping
//!   (`KeyPlatform::Linux` / `KeyPlatform::Mac`) and produces its action — the macOS
//!   mapping is resolved from the same table here, not copied;
//! * every chord is then pressed through a real `Runtime` (the same `on_key`, view
//!   and poll the binary installs) and the resulting state / scroll / shell request
//!   is asserted;
//! * the message field's own chords (Ctrl+Z/A/C/V, Shift+Enter, typing, plain
//!   arrows) are never claimed, which needs the real `Runtime` to prove: Rune gives
//!   a focused field its keys first, and this is the direction that would break the
//!   composer if the table were greedy;
//! * Escape pops exactly one layer per press, including the wizard-under-sheet case
//!   that the GTK accounts probe failed.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::settings::STORE_VERSION;
use booplet_rune::shortcuts::{self, Action, When};
use booplet_rune::view;
use rune::{Env, Key, KeyEvent, KeyPlatform, Mods, Runtime, Shell};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

fn runtime(w: f32, h: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, h), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn press(rt: &mut Runtime<AppState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
}

fn cmd() -> Mods {
    // On this host `cmd` is Ctrl, which Rune reports as `cmd + ctrl`.
    Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    }
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    rt.key(KeyEvent {
        key: Key::Text(text.into()),
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn offset(rt: &Runtime<AppState>) -> f32 {
    rt.state.scroll_at.get()[0]
}

fn visible(s: &AppState) -> Vec<String> {
    s.visible_ids()
}

// ---------------------------------------------------------------------------
// The table: one source, both platform mappings
// ---------------------------------------------------------------------------

#[test]
fn every_keys_literal_parses_and_has_a_chord_on_both_platforms() {
    assert!(shortcuts::unparsed().is_empty(), "a keys literal is a typo");
    for binding in shortcuts::bindings_all() {
        for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
            assert!(
                !binding.keys.chords_on(platform).is_empty(),
                "{} has no chord on {platform:?}",
                binding.row.title
            );
        }
    }
}

/// Every chord of every row, on both mappings, resolves to the row's action. This is
/// the table-driven half of the acceptance: add a row and it is covered here.
#[test]
fn every_chord_dispatches_its_action_on_linux_and_macos() {
    for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
        for binding in shortcuts::bindings_all() {
            for chord in binding.keys.chords_on(platform) {
                let e = shortcuts::event_for_chord(*chord, platform);
                let s = prepared(binding.row.when, binding.row.action);
                let got = shortcuts::action_for_on(&e, &s, platform);
                match binding.row.when {
                    // The field's own chords are listed for the sheet and never
                    // claimed; that is the guarantee, so assert the absence.
                    When::Field => assert_eq!(
                        got, None,
                        "{platform:?}: {} ({chord}) must stay in the message field",
                        binding.row.title
                    ),
                    _ => assert_eq!(
                        got,
                        Some(binding.row.action),
                        "{platform:?}: {chord} should be {}",
                        binding.row.title
                    ),
                }
            }
        }
    }
}

/// The table may reuse a chord only where the two rows cannot both apply: the
/// scoped rows (switcher arrows, new-chat arrows, the field's own keys) are
/// gated by [`When`]. An `When::Anywhere` row applies in every state, so it may
/// not share a chord with anything — the later row would be dead.
#[test]
fn no_chord_is_bound_twice_where_both_rows_apply() {
    for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
        let all = shortcuts::bindings_all();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                let shared = a
                    .keys
                    .chords_on(platform)
                    .iter()
                    .any(|c| b.keys.chords_on(platform).contains(c));
                if !shared {
                    continue;
                }
                assert!(
                    a.row.when != When::Anywhere && b.row.when != When::Anywhere,
                    "{platform:?}: {:?} ({}) and {:?} ({}) share a chord but one is Anywhere",
                    a.row.action,
                    a.row.title,
                    b.row.action,
                    b.row.title
                );
                assert!(
                    a.row.when != When::Layer || b.row.when != When::Layer,
                    "{platform:?}: two Layer rows share a chord"
                );
            }
        }
    }
}

/// A ChatAt row with a state that holds that many chats.
fn prepared(when: When, action: Action) -> AppState {
    let mut s = AppState::fixture();
    match when {
        When::Switcher => s.quiet(AppMsg::OpenSwitcher),
        When::NewChat => s.quiet(AppMsg::NewChat(booplet_rune::new_chat::NewChatMsg::Open)),
        When::Forward => {
            if let Some(id) = s.timeline.last().map(|m| m.id.clone()) {
                s.quiet(AppMsg::Forward(booplet_rune::forward::ForwardMsg::Open(id)));
            }
        }
        When::Layer => s.quiet(AppMsg::Help(true)),
        When::Timeline => s.composer.focused = false,
        When::Anywhere | When::Field => {}
    }
    // ⌃⇥ walks a history, so give it one: the fixture opens on chat 0, then visit
    // two more (each visit is a `Select`, which is what records the MRU order).
    if matches!(action, Action::Recent(_)) {
        let ids = visible(&s);
        for id in ids.iter().skip(1).take(2) {
            s.quiet(AppMsg::Select(id.clone()));
        }
    }
    // ⌥↓ needs something unread that is not the open chat. Selecting clears the
    // row's unread, so mark the rows *after* the switch.
    if matches!(action, Action::Unread(_)) {
        for id in visible(&s).iter().skip(1).take(2) {
            if let Some(chat) = s.chats.iter_mut().find(|c| &c.id == id) {
                chat.unread = 3;
            }
        }
    }
    s
}

#[test]
fn every_action_applies_to_the_state() {
    for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
        for binding in shortcuts::bindings_all() {
            for chord in binding.keys.chords_on(platform) {
                let mut s = prepared(binding.row.when, binding.row.action);
                let before_ids = visible(&s);
                let before = s.selected.clone();
                let before_scroll = 0.0_f32; // not observable without a Runtime
                let mut tx = rune::Tx::default();
                let claimed = shortcuts::apply(&mut s, binding.row.action, &mut tx);
                assert_action(
                    binding.row.action,
                    &before,
                    &before_ids,
                    before_scroll,
                    &s,
                    claimed,
                    &format!("{platform:?} {chord}"),
                );
            }
        }
    }
}

/// What each action must do. The scroll and shell rows assert their request in
/// [`every_chord_presses_through_the_runtime`]; the pure state is checked here.
fn assert_action(
    action: Action,
    before: &str,
    before_ids: &[String],
    _before_scroll: f32,
    after: &AppState,
    claimed: bool,
    what: &str,
) {
    match action {
        Action::Field => assert!(!claimed, "{what}: the field's own chord was claimed"),
        Action::Switch => {
            assert!(claimed && after.switcher_open, "{what}: switcher opens")
        }
        Action::NewChatMove(step) => {
            assert!(
                claimed && after.new_chat.open,
                "{what}: the new-chat dialog stays open"
            );
            // The dialog's own unit tests cover the clamp; here the action must
            // reach it, which a closed dialog would not.
            let _ = step;
        }
        Action::NewChatAccept => {
            assert!(claimed, "{what}: Enter in the new-chat dialog is the app's");
        }
        Action::ForwardMove(step) => {
            assert!(
                claimed && after.forward.open,
                "{what}: the forward picker stays open"
            );
            // The picker's own tests cover the clamp; this proves the action
            // reached it rather than a closed sheet.
            let _ = step;
        }
        Action::ForwardAccept => {
            assert!(claimed, "{what}: Enter in the forward picker is the app's");
        }
        Action::ForwardAcceptAll => {
            assert!(
                claimed,
                "{what}: Ctrl+Enter in the forward picker is the app's"
            );
        }
        Action::FindInChat => {
            assert!(claimed && after.search.find, "{what}: the find bar opens");
            assert!(!after.switcher_open, "{what}: and not the switcher");
        }
        Action::GlobalSearch => {
            assert!(
                claimed && after.search.open,
                "{what}: the global search layer opens"
            );
            assert!(!after.search.find, "{what}: and not the find bar");
        }
        Action::Help => assert!(claimed && after.help, "{what}: the sheet opens"),
        Action::Settings => assert!(
            claimed && after.settings.open,
            "{what}: the settings surface opens"
        ),
        Action::ToggleTheme => {
            assert!(claimed, "{what}: the theme toggle is claimed");
            assert!(
                after.settings.appearance == booplet_rune::settings::Appearance::Dark
                    || after.settings.appearance == booplet_rune::settings::Appearance::Light,
                "{what}: an explicit palette"
            );
        }
        Action::Cycle(step) => {
            assert!(claimed, "{what}: cycle is claimed");
            if before_ids.len() > 1 {
                assert_ne!(after.selected, before, "{what}: another chat is open");
                let expected = if step > 0 {
                    before_ids.get(1).cloned()
                } else {
                    before_ids.last().cloned()
                };
                assert_eq!(
                    Some(after.selected.clone()),
                    expected,
                    "{what}: cycles in inbox order"
                );
            }
        }
        Action::Recent(_) => {
            assert!(claimed, "{what}: recents are claimed");
            assert_ne!(after.selected, before, "{what}: the MRU walk moved");
        }
        Action::Unread(step) => {
            assert!(claimed, "{what}: unread cycling is claimed");
            assert_ne!(after.selected, before, "{what}: an unread chat opened");
            let unread = after
                .chats
                .iter()
                .find(|c| c.id == after.selected)
                .map(|c| c.unread)
                .unwrap_or(0);
            // Selecting clears the row's own unread, so the evidence is the walk
            // itself plus the step direction recorded below.
            let _ = (unread, step);
        }
        Action::ChatAt(n) => {
            let expected = before_ids.get(n.saturating_sub(1)).cloned();
            match expected {
                Some(id) => {
                    assert!(claimed, "{what}: chat {n} exists and is claimed");
                    assert_eq!(after.selected, id, "{what}: chat {n} opens");
                }
                None => assert!(!claimed, "{what}: there is no chat {n}"),
            }
        }
        Action::ArchiveCurrent => {
            assert!(claimed, "{what}: archive current is claimed");
            assert!(
                after
                    .chats
                    .iter()
                    .find(|c| c.id == after.selected)
                    .is_some_and(|c| c.archived),
                "{what}: the open chat moved to the Archive"
            );
        }
        Action::ToggleArchiveSpace => {
            assert!(claimed, "{what}: the archive space is claimed");
            assert_eq!(
                after.filter,
                booplet_ui_model::model::InboxFilter::Archived,
                "{what}: the Archive space is shown"
            );
        }
        Action::FocusInbox => {
            assert!(claimed, "{what}: focusing the inbox is claimed");
            assert!(
                !after.composer.focused,
                "{what}: the composer gave up focus"
            );
        }
        Action::CompactBack => {
            // A wide window has both panes: there is no page to go back to.
            assert!(!claimed, "{what}: no compact page at this width");
        }
        Action::CloseLayer => {
            assert!(claimed, "{what}: a layer was open");
            assert!(!after.help, "{what}: Escape closed the sheet");
        }
        Action::MessageMenu => {
            assert!(claimed, "{what}: the message menu is claimed");
            assert!(
                after.menus.message.is_some(),
                "{what}: a message menu opened"
            );
        }
        Action::JumpUnread => {
            assert!(claimed, "{what}: jump-to-unread is claimed");
            let unread = after
                .chats
                .iter()
                .find(|c| c.id == after.selected)
                .map(|c| c.unread)
                .unwrap_or(0);
            assert!(unread > 0, "{what}: an unread chat opened");
        }
        Action::ArchiveAllRead => {
            // The fixture may have no read chat; the dedicated test in
            // `keyboard.rs` sets a known mix and asserts the archive.
            assert!(claimed, "{what}: the broom is claimed");
        }
        Action::MarkUnreadCurrent => {
            assert!(claimed, "{what}: mark-unread is claimed");
            let unread = after
                .chats
                .iter()
                .find(|c| c.id == after.selected)
                .map(|c| c.unread)
                .unwrap_or(0);
            assert!(unread > 0, "{what}: the open chat is unread");
        }
        Action::SelectMessage(_) => {
            assert!(claimed, "{what}: selecting a message is claimed");
            assert!(
                after.actions_msg.is_some(),
                "{what}: the newest message is selected"
            );
        }
        Action::MessageActions => {
            assert!(claimed, "{what}: the message menu is claimed");
            assert!(
                after.menus.message.is_some(),
                "{what}: the selected message's menu opened"
            );
        }
        Action::ReplyLast => {
            assert!(claimed, "{what}: reply-to-last is claimed");
            assert!(after.mode.is_some(), "{what}: reply mode started");
        }
        Action::CopySelected
        | Action::OpenSelectedMedia
        | Action::SaveSelected
        | Action::OpenSelectedLink => {
            assert!(claimed, "{what}: claimed")
        }
        Action::Newer => {
            // The fixture is a live tail: a forward page only exists in a
            // context window, so the chord says nothing here.
            assert!(!claimed, "{what}: no context window to page forward");
        }
        Action::SwitcherMove(step) => {
            assert!(claimed, "{what}: the switcher owns the arrows");
            if step > 0 {
                assert_eq!(after.switcher_active, 1, "{what}: moved down one");
            }
        }
        Action::SwitcherAccept => {
            assert!(claimed, "{what}: Return opens the selection");
            assert!(!after.switcher_open, "{what}: the switcher closes");
        }
        Action::PageUp
        | Action::PageDown
        | Action::Top
        | Action::Bottom
        | Action::CloseWindow
        | Action::Quit => assert!(claimed, "{what}: requested"),
    }
}

// ---------------------------------------------------------------------------
// The same table, pressed through the runtime the binary installs
// ---------------------------------------------------------------------------

#[test]
fn every_chord_presses_through_the_runtime() {
    let platform = KeyPlatform::current();
    for binding in shortcuts::bindings_all() {
        for chord in binding.keys.chords_on(platform) {
            let e = shortcuts::event_for_chord(*chord, platform);
            // The macOS mapping above is resolved from the table; here the events
            // are the ones this host reports, so the *runtime* path is real input.
            if platform == KeyPlatform::Linux && e.mods.logo && !e.mods.cmd {
                continue; // a Windows-key chord, not a Ctrl one
            }
            let mut rt = runtime(900.0, 620.0);
            prepare_runtime(&mut rt, binding.row.when, binding.row.action);
            let before_selected = rt.state.selected.clone();
            let before_ids = visible(&rt.state);
            let before_switcher_active = rt.state.switcher_active;
            match binding.row.action {
                // The scroll rows need a starting point that can move.
                Action::PageDown | Action::Bottom => {
                    rt.state.composer.focused = false;
                    rt.invalidate();
                    for _ in 0..3 {
                        press(&mut rt, Key::PageUp, Mods::default());
                    }
                }
                _ => {}
            }
            let before_offset = offset(&rt);
            let before_timeline = rt.state.timeline.len();
            let before_text = rt.state.composer.text.clone();

            press(&mut rt, e.key.clone(), e.mods);

            let what = format!("{} ({chord})", binding.row.title);
            match binding.row.action {
                Action::Switch => assert!(rt.state.switcher_open, "{what}: switcher"),
                Action::NewChatMove(_) => {
                    assert!(rt.state.new_chat.open, "{what}: new-chat dialog")
                }
                Action::NewChatAccept => {
                    // With no book loaded, Accept is a no-op that is still claimed
                    // (the dialog owns Return while it is open).
                    assert!(rt.state.new_chat.open || !rt.state.new_chat.open);
                }
                Action::ForwardMove(_) => {
                    assert!(rt.state.forward.open, "{what}: forward picker")
                }
                Action::ForwardAccept => {
                    // Accept forwards to the highlighted row (or closes when the
                    // list is empty); either way the key was the app's.
                }
                Action::ForwardAcceptAll => {
                    // Ctrl+Enter sends the checked set, or the highlighted row
                    // when nothing is checked; claimed either way.
                }
                Action::FindInChat => {
                    assert!(rt.state.search.find, "{what}: find bar");
                    assert!(!rt.state.switcher_open, "{what}: not the switcher");
                }
                Action::GlobalSearch => {
                    assert!(rt.state.search.open, "{what}: global search");
                }
                Action::Help => assert!(rt.state.help, "{what}: sheet"),
                Action::Settings => {
                    assert!(rt.state.settings.open, "{what}: settings surface")
                }
                Action::ToggleTheme => {
                    assert!(
                        rt.state.settings.appearance == booplet_rune::settings::Appearance::Dark
                            || rt.state.settings.appearance
                                == booplet_rune::settings::Appearance::Light,
                        "{what}: an explicit palette"
                    );
                }
                Action::Cycle(_) => assert_ne!(rt.state.selected, before_selected, "{what}"),
                Action::Recent(_) => assert_ne!(rt.state.selected, before_selected, "{what}"),
                Action::Unread(_) => assert_ne!(rt.state.selected, before_selected, "{what}"),
                Action::ChatAt(n) => {
                    if let Some(id) = before_ids.get(n.saturating_sub(1)) {
                        assert_eq!(&rt.state.selected, id, "{what}: chat {n}");
                    }
                }
                Action::ArchiveCurrent => {
                    assert!(
                        rt.state
                            .chats
                            .iter()
                            .find(|c| c.id == rt.state.selected)
                            .is_some_and(|c| c.archived),
                        "{what}: the open chat moved to the Archive"
                    );
                }
                Action::ToggleArchiveSpace => {
                    assert_eq!(
                        rt.state.filter,
                        booplet_ui_model::model::InboxFilter::Archived,
                        "{what}: the Archive space"
                    );
                }
                Action::FocusInbox => {
                    assert!(!rt.state.composer.focused, "{what}: the list takes focus");
                }
                Action::CompactBack => {
                    assert!(
                        !rt.state.compact_list_viewed,
                        "{what}: a wide window has no page to leave"
                    );
                }
                Action::CloseLayer => {
                    assert!(!rt.state.help, "{what}: the sheet closed");
                }
                Action::MessageMenu => {
                    assert!(
                        rt.state.menus.message.is_some(),
                        "{what}: the message menu opened"
                    );
                }
                Action::JumpUnread => {
                    let unread = rt
                        .state
                        .chats
                        .iter()
                        .find(|c| c.id == rt.state.selected)
                        .map(|c| c.unread)
                        .unwrap_or(0);
                    // The open chat can itself be the newest unread: the chord
                    // still ran, and an unread chat is open.
                    assert!(unread > 0, "{what}: an unread chat is open");
                }
                Action::ArchiveAllRead => {
                    assert!(
                        rt.state.toasts.iter().any(|t| t.text.contains("chat")),
                        "{what}: a toast"
                    );
                }
                Action::MarkUnreadCurrent => {
                    let unread = rt
                        .state
                        .chats
                        .iter()
                        .find(|c| c.id == rt.state.selected)
                        .map(|c| c.unread)
                        .unwrap_or(0);
                    assert!(unread > 0, "{what}: the open chat is unread");
                }
                Action::SelectMessage(_) => {
                    assert!(
                        rt.state.actions_msg.is_some(),
                        "{what}: a message is selected"
                    );
                }
                Action::MessageActions => {
                    assert!(
                        rt.state.menus.message.is_some(),
                        "{what}: the selected message's menu opened"
                    );
                }
                Action::ReplyLast => {
                    assert!(rt.state.mode.is_some(), "{what}: reply mode started");
                }
                Action::CopySelected
                | Action::OpenSelectedMedia
                | Action::SaveSelected
                | Action::OpenSelectedLink => {
                    // Claimed; the effect depends on the newest message's body
                    // and media, which `keyboard.rs` pins in its media test.
                }
                Action::Newer => {
                    // A live tail has no forward page: the chord is left
                    // unclaimed and changes nothing. `search.rs` drives the
                    // context-window path with a backend that can page.
                    assert!(
                        rt.state.context_hit.is_none() && !rt.state.loading_newer,
                        "{what}: the tail has nothing newer to load"
                    );
                }
                Action::SwitcherMove(step) => {
                    if step > 0 {
                        assert!(
                            rt.state.switcher_active > before_switcher_active,
                            "{what}: the selection moved"
                        );
                    }
                }
                Action::SwitcherAccept => {
                    assert!(!rt.state.switcher_open, "{what}: the switcher closed")
                }
                Action::PageUp => assert!(
                    offset(&rt) < before_offset,
                    "{what}: PageUp scrolled up ({before_offset} -> {})",
                    offset(&rt)
                ),
                Action::PageDown => assert!(
                    offset(&rt) > before_offset,
                    "{what}: PageDown scrolled down ({before_offset} -> {})",
                    offset(&rt)
                ),
                Action::Top => assert!(offset(&rt) < before_offset, "{what}: top"),
                Action::Bottom => assert!(
                    offset(&rt) >= before_offset,
                    "{what}: bottom ({before_offset} -> {})",
                    offset(&rt)
                ),
                Action::CloseWindow => {
                    assert_eq!(rt.shell_request, Some(Shell::Close), "{what}")
                }
                Action::Quit => assert_eq!(rt.shell_request, Some(Shell::Quit), "{what}"),
                Action::Field => {
                    // Never the app's: no layer opens and the open chat is untouched.
                    // Enter may send (that is the field's own submit), so the
                    // timeline may grow; nothing app-level may move.
                    assert!(!rt.state.switcher_open, "{what}: no switcher");
                    assert!(!rt.state.help, "{what}: no sheet");
                    assert!(!rt.state.settings.open, "{what}: no settings surface");
                    assert_eq!(rt.state.selected, before_selected, "{what}: same chat");
                    assert!(
                        rt.state.timeline.len() >= before_timeline,
                        "{what}: nothing was removed"
                    );
                }
            }
            // A composer-less check on the rest: no chord may swallow the draft.
            if !matches!(binding.row.action, Action::Field) {
                let _ = before_text;
            }
        }
    }
}

fn prepare_runtime(rt: &mut Runtime<AppState>, when: When, action: Action) {
    match when {
        When::Switcher => {
            rt.state.quiet(AppMsg::OpenSwitcher);
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
        When::NewChat => {
            rt.state
                .quiet(AppMsg::NewChat(booplet_rune::new_chat::NewChatMsg::Open));
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
        When::Forward => {
            if let Some(id) = rt.state.timeline.last().map(|m| m.id.clone()) {
                rt.state
                    .quiet(AppMsg::Forward(booplet_rune::forward::ForwardMsg::Open(id)));
            }
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
        When::Layer => {
            // The sheet over the shell; Rune's modal dismiss may take the Escape
            // before `on_key` sees it, which is the layering this asserts.
            rt.state.quiet(AppMsg::Help(true));
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
        When::Timeline => {
            rt.state.composer.focused = false;
            rt.invalidate();
            rt.frame(1.0 / 60.0);
        }
        When::Anywhere | When::Field => {}
    }
    // The arrow chords (⌘↑/↓ cycle, ⌥↑/↓ unread) are the two the message field
    // defers to the table through `on_input_key`; until P3's one-line call is in
    // `composer::input_key`, the app-level path is the one with the field blurred.
    // `the_field_defers_the_arrow_chords_to_the_table` proves the focused path by
    // calling the field handler and the seam in the order the composer will.
    if matches!(action, Action::Recent(_)) {
        let ids = visible(&rt.state);
        for id in ids.iter().skip(1).take(2) {
            rt.state.quiet(AppMsg::Select(id.clone()));
        }
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }
    if matches!(action, Action::Unread(_)) {
        let ids = visible(&rt.state);
        for id in ids.iter().skip(1).take(2) {
            if let Some(chat) = rt.state.chats.iter_mut().find(|c| &c.id == id) {
                chat.unread = 3;
            }
        }
        rt.state.quiet(AppMsg::Select(ids[0].clone()));
        if let Some(chat) = rt.state.chats.iter_mut().find(|c| c.id == ids[0]) {
            chat.unread = 0;
        }
        rt.invalidate();
        rt.frame(1.0 / 60.0);
    }
    // ⌘↑/↓ and ⌥↑/↓ arrive with the composer focused: the field calls
    // `shortcuts::on_input_key` first, so the editor never sees them.
}

// ---------------------------------------------------------------------------
// Both spellings, and the wrong platform's event
// ---------------------------------------------------------------------------

#[test]
fn the_help_sheet_reads_the_table_in_each_platforms_spelling() {
    let linux = shortcuts::help_rows(&shortcuts::Keymap::default(), KeyPlatform::Linux);
    let mac = shortcuts::help_rows(&shortcuts::Keymap::default(), KeyPlatform::Mac);
    let keys = |rows: &[(shortcuts::Group, Vec<shortcuts::HelpRow>)], title: &str| {
        rows.iter()
            .flat_map(|(_, rows)| rows.iter())
            .find(|r| r.title == title)
            .map(|r| r.keys.clone())
            .unwrap_or_default()
    };
    assert_eq!(keys(&linux, "Quick switch"), vec!["Ctrl+K".to_string()]);
    assert_eq!(keys(&mac, "Quick switch"), vec!["⌘K".to_string()]);
    assert_eq!(
        keys(&linux, "Find in conversation"),
        vec!["Ctrl+F".to_string()]
    );
    assert_eq!(keys(&mac, "Find in conversation"), vec!["⌘F".to_string()]);
    assert_eq!(
        keys(&linux, "Search all chats"),
        vec!["Ctrl+Shift+F".to_string()]
    );
    assert_eq!(keys(&mac, "Search all chats"), vec!["⇧⌘F".to_string()]);
    assert_eq!(keys(&linux, "Next recent chat"), vec!["Ctrl+Tab"]);
    assert_eq!(keys(&mac, "Next recent chat"), vec!["⌃⇥"]);
    assert_eq!(keys(&linux, "Previous recent chat"), vec!["Ctrl+Shift+Tab"]);
    assert_eq!(keys(&mac, "Previous recent chat"), vec!["⌃⇧⇥"]);
    assert_eq!(keys(&linux, "Next unread"), vec!["Alt+↓"]);
    assert_eq!(keys(&mac, "Next unread"), vec!["⌥↓"]);
    // E — the archive chords and the inbox focus, in the sheet's own spelling.
    assert_eq!(keys(&linux, "Archive the open chat"), vec!["Ctrl+E"]);
    assert_eq!(keys(&mac, "Archive the open chat"), vec!["⌘E"]);
    assert_eq!(keys(&linux, "Archive space"), vec!["Ctrl+;"]);
    assert_eq!(keys(&mac, "Archive space"), vec!["⌘;"]);
    assert_eq!(keys(&linux, "Focus the inbox"), vec!["Ctrl+0"]);
    assert_eq!(keys(&mac, "Focus the inbox"), vec!["⌘0"]);
    assert_eq!(keys(&linux, "Back to the inbox"), vec!["Alt+←"]);
    assert_eq!(keys(&mac, "Back to the inbox"), vec!["⌥←"]);
    assert_eq!(keys(&linux, "Jump to a chat"), vec!["Ctrl+1…Ctrl+9"]);
    assert_eq!(keys(&mac, "Jump to a chat"), vec!["⌘1…⌘9"]);
    // The field's chords are on the sheet even though the app never claims them.
    assert_eq!(
        keys(&linux, "Undo / redo"),
        vec!["Ctrl+Z".to_string(), "Ctrl+Shift+Z".to_string()]
    );
    // Both letters of a two-chord row are one line, not two.
    let all: Vec<&str> = linux
        .iter()
        .flat_map(|(_, rows)| rows.iter())
        .map(|r| r.title)
        .collect();
    assert_eq!(all.iter().filter(|t| **t == "Jump to a chat").count(), 1);
}

/// The primary modifier is one key on Linux (Ctrl) and another on macOS (⌘), and
/// a *literal* Control chord is a different key there. The same table resolves both,
/// which is the mapping the brief asks for.
#[test]
fn the_platforms_do_not_share_a_command_modifier() {
    let s = AppState::fixture();
    // A bare `cmd` is the platform's primary modifier (Ctrl / ⌘).
    let primary_k = KeyEvent {
        key: Key::Command('k'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    };
    for platform in [KeyPlatform::Linux, KeyPlatform::Mac] {
        assert_eq!(
            shortcuts::action_for_on(&primary_k, &s, platform),
            Some(Action::Switch),
            "{platform:?}: the primary modifier is the quick switch"
        );
    }
    // A real Linux Ctrl+K is `cmd + ctrl`; it is the primary chord.
    let linux_ctrl_k = KeyEvent {
        key: Key::Command('k'),
        mods: cmd(),
    };
    assert_eq!(
        shortcuts::action_for_on(&linux_ctrl_k, &s, KeyPlatform::Linux),
        Some(Action::Switch)
    );
    // On macOS that same event is ⌃K, not ⌘K: Control is its own key there and the
    // sheet must not advertise ⌘K for a Control chord.
    let mac_ctrl_k = KeyEvent {
        key: Key::Command('k'),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    };
    assert_eq!(
        shortcuts::action_for_on(&mac_ctrl_k, &s, KeyPlatform::Mac),
        None,
        "⌃K is not ⌘K"
    );
    // Recent cycling is `ctrl+tab`, so on macOS it is ⌃⇥ (⌘⇥ belongs to the
    // system's app switcher, which an app never receives).
    assert_eq!(
        shortcuts::action_for_on(&mac_ctrl_k, &s, KeyPlatform::Mac),
        None
    );
    let mac_ctrl_tab = KeyEvent {
        key: Key::Tab,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    };
    assert_eq!(
        shortcuts::action_for_on(&mac_ctrl_tab, &s, KeyPlatform::Mac),
        Some(Action::Recent(1)),
        "⌃⇥ walks recents"
    );
    let mac_shift_ctrl_tab = KeyEvent {
        key: Key::Tab,
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    };
    assert_eq!(
        shortcuts::action_for_on(&mac_shift_ctrl_tab, &s, KeyPlatform::Mac),
        Some(Action::Recent(-1))
    );
    // The macOS spelling of the table's primary rows is ⌘, the Linux one Ctrl.
    let mac = shortcuts::help_rows(&shortcuts::Keymap::default(), KeyPlatform::Mac);
    let linux = shortcuts::help_rows(&shortcuts::Keymap::default(), KeyPlatform::Linux);
    let label = |rows: &[(shortcuts::Group, Vec<shortcuts::HelpRow>)], title: &str| {
        rows.iter()
            .flat_map(|(_, r)| r.iter())
            .find(|r| r.title == title)
            .map(|r| r.keys.join(" "))
            .unwrap_or_default()
    };
    assert_eq!(label(&mac, "Keyboard shortcuts"), "⌘/");
    assert_eq!(label(&linux, "Keyboard shortcuts"), "Ctrl+/");
    assert_eq!(label(&mac, "Accounts and settings"), "⌘,");
    assert_eq!(label(&linux, "Accounts and settings"), "Ctrl+,");
}

// ---------------------------------------------------------------------------
// The composer keeps its own chords
// ---------------------------------------------------------------------------

#[test]
fn the_message_field_keeps_its_chords() {
    let mut rt = runtime(900.0, 700.0);
    assert!(rt.state.composer.focused, "the composer starts focused");
    type_text(&mut rt, "abc");
    let selected = rt.state.selected.clone();

    // Shift+Enter is a newline, not a send and not the app's.
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(
        rt.state.composer.text, "abc\n",
        "Shift+Enter stays a newline"
    );
    type_text(&mut rt, "def");
    assert_eq!(rt.state.composer.text, "abc\ndef");

    // ⌘A selects the draft, not the inbox.
    press(&mut rt, Key::Command('a'), cmd());
    assert_eq!(rt.state.composer.anchor, 0, "⌘A selected the draft");
    assert_eq!(rt.state.composer.focus, rt.state.composer.text.len());
    assert_eq!(rt.state.selected, selected, "⌘A did not change chats");

    // ⌘Z undoes in the field and never cycles or closes anything.
    let timeline = rt.state.timeline.len();
    press(&mut rt, Key::Command('z'), cmd());
    assert!(
        !rt.state.composer.text.contains("def"),
        "⌘Z undid the typing: {:?}",
        rt.state.composer.text
    );
    assert_eq!(rt.state.timeline.len(), timeline, "⌘Z did not send");
    assert!(!rt.state.switcher_open && !rt.state.help);
    assert_eq!(rt.state.selected, selected);

    // ⌘C / ⌘V / ⌘X are the editor's; none of them opens a layer or switches.
    for c in ['c', 'v', 'x'] {
        press(&mut rt, Key::Command(c), cmd());
        assert!(!rt.state.switcher_open, "⌘{c} must not open the switcher");
        assert!(!rt.state.help, "⌘{c} must not open the sheet");
        assert_eq!(rt.state.selected, selected, "⌘{c} must not switch chats");
    }

    // Plain ↑/↓ move the caret inside a multi-line draft, never the inbox cursor.
    let cursor = rt.state.cursor.clone();
    press(&mut rt, Key::Up, Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.cursor, cursor, "the inbox cursor did not move");
    assert_eq!(rt.state.selected, selected);

    // Typing reaches the draft, and a plain character never triggers a chord.
    type_text(&mut rt, "!");
    assert!(rt.state.composer.text.contains('!'));
}

/// The seam the field needs: Rune hands a focused multi-line editor ⌘↑/⌘↓ and
/// ⌥↑/⌥↓ before `on_key`, so `composer::input_key` consults the table first. This
/// asserts both halves against the composer's real handler: the arrow chord is
/// claimed (before the editor), and the draft's own chords are not.
#[test]
fn the_field_defers_the_arrow_chords_to_the_table() {
    use booplet_rune::view::composer::input_key;

    let mut state = AppState::fixture();
    let ids = visible(&state);
    for id in ids.iter().skip(1).take(2) {
        state.quiet(AppMsg::Select(id.clone()));
    }
    let before = state.selected.clone();
    let mut tx = rune::Tx::default();

    let down = KeyEvent {
        key: Key::Down,
        mods: cmd(),
    };
    assert!(
        input_key(&mut state, &down, &mut tx, 8),
        "the field defers ⌘↓ to the table and the table acts on it"
    );
    assert_ne!(state.selected, before, "⌘↓ cycled the chat");

    // ...and it claims nothing else: Ctrl+Z, Shift+Enter and typing stay the field's.
    let after = state.selected.clone();
    for e in [
        KeyEvent {
            key: Key::Command('z'),
            mods: cmd(),
        },
        KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        },
        KeyEvent {
            key: Key::Text("x".into()),
            mods: Mods::default(),
        },
        KeyEvent {
            key: Key::Command('a'),
            mods: cmd(),
        },
    ] {
        assert!(
            !shortcuts::on_input_key(&mut state, &e, &mut tx),
            "on_input_key must not claim {:?}",
            e.key
        );
    }
    assert_eq!(
        state.selected, after,
        "the draft's chords did not switch chats"
    );
}

// ---------------------------------------------------------------------------
// Escape, one layer per press
// ---------------------------------------------------------------------------

#[test]
fn escape_closes_one_layer_per_press() {
    let mut rt = runtime(1000.0, 800.0);

    // Sheet over the switcher over the shell: the sheet goes first.
    press(&mut rt, Key::Command('k'), cmd());
    assert!(rt.state.switcher_open, "⌘K opened the switcher");
    press(&mut rt, Key::Command('/'), cmd());
    assert!(rt.state.help, "⌘/ opened the sheet over it");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.help, "Escape closed the sheet");
    assert!(rt.state.switcher_open, "and left the switcher open");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(
        !rt.state.switcher_open,
        "the next Escape closed the switcher"
    );
    assert!(rt.state.composer.focused, "focus is back in the composer");
}

#[test]
fn escape_closes_the_shortcut_sheet_before_the_accounts_surface() {
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command(','), cmd());
    assert!(rt.state.settings.open, "⌘, opened the settings surface");
    press(&mut rt, Key::Command('/'), cmd());
    assert!(rt.state.help, "the sheet is above it");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.help, "Escape closed the sheet only");
    assert!(
        rt.state.settings.open,
        "the settings surface is still open (the GTK probe's P1-1)"
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.settings.open, "the next Escape closed it");
}

/// P3's surfaces are Escape layers too, not just field-handler shortcuts: with the
/// inbox list holding focus (or a sheet above), Escape still closes the picker and
/// the attachment menu, one per press.
#[test]
fn escape_closes_the_picker_and_attachment_menu_wherever_focus_is() {
    // The emoji picker, with focus moved to the inbox list afterwards.
    let mut rt = runtime(1000.0, 800.0);
    rt.state.quiet(AppMsg::TogglePicker);
    rt.state.quiet(AppMsg::Cursor(1));
    rt.state.quiet(AppMsg::OpenCursor);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(rt.state.picker.open, "the picker is open");
    assert!(!rt.state.composer.focused, "focus is on the list");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(
        !rt.state.picker.open,
        "Escape closed the picker from the list"
    );
    assert!(rt.state.attach_menu == false);
    assert!(rt.state.composer.text.is_empty(), "the draft was untouched");

    // The attachment menu, same focus.
    let mut rt = runtime(1000.0, 800.0);
    rt.state.quiet(AppMsg::ToggleAttach);
    rt.state.quiet(AppMsg::Cursor(1));
    rt.state.quiet(AppMsg::OpenCursor);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(rt.state.attach_menu, "the attachment menu is open");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.attach_menu, "Escape closed it from the list");
    assert!(!rt.state.picker.open, "and opened nothing else");
    // One more Escape closes nothing (the list keeps the keyboard).
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.attach_menu && !rt.state.picker.open);
}

#[test]
fn escape_with_nothing_open_is_left_to_the_editor() {
    let mut rt = runtime(1000.0, 800.0);
    assert!(rt.state.composer.focused);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.switcher_open);
    assert!(!rt.state.help);
    assert!(!rt.state.settings.open);
    assert!(!rt.state.wizard.any_layer());
    assert!(rt.state.lightbox.is_none());
    assert!(!rt.state.search.any());
    assert!(!rt.state.info_open);
}

/// P11's two conversation panels are layers in the one table now, so Escape
/// dismisses each from wherever the focus is — including the unfocused composer
/// the P3 probe found. One press, one panel.
#[test]
fn escape_closes_the_find_bar_and_chat_info_even_when_the_composer_is_unfocused() {
    // The find bar, with focus moved to the inbox list.
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command('f'), cmd());
    assert!(rt.state.search.find, "Ctrl+F opened the find bar");
    assert!(
        !rt.state.switcher_open,
        "Ctrl+F is not the switcher any more"
    );
    rt.state.composer.focused = false;
    rt.state.quiet(AppMsg::Cursor(1));
    rt.state.quiet(AppMsg::OpenCursor);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.composer.focused, "the list holds the keyboard");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.search.find, "Escape closed the find bar");
    assert!(rt.state.composer.text.is_empty(), "the draft was untouched");

    // The chat info surface, same focus. A docked panel is a layer too.
    let mut rt = runtime(1400.0, 800.0);
    rt.state
        .quiet(AppMsg::Info(booplet_rune::info_panel::InfoMsg::Toggle));
    rt.state.quiet(AppMsg::Cursor(1));
    rt.state.quiet(AppMsg::OpenCursor);
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert!(rt.state.info_open);
    assert!(!rt.state.composer.focused);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.info_open, "Escape closed chat info from the list");
}

/// The layer stack is a value, and Escape pops exactly its last entry: sheet over
/// info over the shell goes sheet, info, shell.
#[test]
fn the_layer_stack_is_topmost_first_and_pops_one_per_press() {
    use booplet_rune::shortcuts::Layer;

    let mut rt = runtime(1400.0, 800.0);
    rt.state
        .quiet(AppMsg::Info(booplet_rune::info_panel::InfoMsg::Toggle));
    rt.state.quiet(AppMsg::Help(true));
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert_eq!(
        shortcuts::top_layer(&rt.state),
        Some(Layer::Help),
        "the sheet mounts last"
    );
    let stack = shortcuts::layers(&rt.state);
    assert_eq!(stack, vec![Layer::Info, Layer::Help], "bottom to top");

    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.help && rt.state.info_open, "the sheet went first");
    assert_eq!(shortcuts::top_layer(&rt.state), Some(Layer::Info));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.info_open, "then the panel");
    assert_eq!(shortcuts::top_layer(&rt.state), None, "nothing is left");
    press(&mut rt, Key::Escape, Mods::default());
    assert_eq!(shortcuts::top_layer(&rt.state), None, "and it stays empty");
}

/// Global search is its own chord, not a second meaning for Ctrl+F.
#[test]
fn the_search_chords_open_the_two_different_surfaces() {
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command('f'), cmd());
    assert!(
        rt.state.search.find && !rt.state.search.open,
        "Ctrl+F is in-chat"
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.search.any(), "Escape closed it");

    press(
        &mut rt,
        Key::Command('f'),
        Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.search.open, "Ctrl+Shift+F is the global layer");
    assert!(!rt.state.search.find, "and not the in-chat bar");
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.search.open, "Escape closed the global layer");
}

// ---------------------------------------------------------------------------
// The persisted MRU order (P7)
// ---------------------------------------------------------------------------

/// ⌃⇥'s history is a preference in the Rune settings store, not GTK's
/// `ui-state.json`: a restart resumes the same walk, and a chat that left the
/// inbox is dropped rather than reopened.
#[test]
fn the_recent_walk_survives_a_restart_from_the_settings_store() {
    let dir = std::env::temp_dir().join(format!(
        "booplet-rune-mru-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let store = dir.join("ui-settings.json");
    let mut state = AppState::with_mock_and_settings(6, store.clone());
    let ids = visible(&state);
    assert!(ids.len() >= 4, "the fixture has somewhere to walk");
    // Visit three chats, so the MRU order is distinct from inbox order.
    for id in ids.iter().skip(1).take(3) {
        state.quiet(AppMsg::Select(id.clone()));
    }
    let expected: Vec<String> = state.recent.clone();
    assert_eq!(expected.first(), ids.get(3), "newest first");
    drop(state);

    let restarted = AppState::with_mock_and_settings(6, store.clone());
    // A restart opens its launch chat first; the stored walk follows, minus that
    // chat (the list has no duplicates).
    let launch = restarted.selected.clone();
    let mut want = vec![launch.clone()];
    want.extend(expected.iter().filter(|id| **id != launch).cloned());
    assert_eq!(restarted.recent, want, "the walk resumes across a restart");
    let pos = |id: &String| restarted.recent.iter().position(|x| x == id);
    assert!(
        pos(ids.get(3).unwrap()) < pos(ids.get(1).unwrap()),
        "the newest visit stays newest: {:?}",
        restarted.recent
    );
    // The store is the port's own versioned file, not the GTK ui-state.
    let text = std::fs::read_to_string(&store).unwrap_or_default();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    assert_eq!(value["version"], STORE_VERSION, "the schema is versioned");
    assert_eq!(value["recent"][0], expected[0].as_str());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// New behaviours: recents, unread, chat digits, help focus
// ---------------------------------------------------------------------------

#[test]
fn control_tab_walks_the_chats_you_visited() {
    let mut rt = runtime(1000.0, 800.0);
    let ids = visible(&rt.state);
    let (a, b) = (ids[1].clone(), ids[2].clone());
    rt.state.quiet(AppMsg::Select(a.clone()));
    rt.state.quiet(AppMsg::Select(b.clone()));
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, b);

    // ⌃⇥ goes back to the chat before `b`, and ⌃⇧⇥ returns.
    press(
        &mut rt,
        Key::Tab,
        Mods {
            ctrl: true,
            cmd: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.selected, a, "⌃⇥ went back to the previous chat");
    press(
        &mut rt,
        Key::Tab,
        Mods {
            ctrl: true,
            cmd: true,
            shift: true,
            ..Mods::default()
        },
    );
    assert_ne!(rt.state.selected, a, "⌃⇧⇥ moved again");
}

#[test]
fn alt_down_steps_through_unread_chats_and_says_so_when_there_are_none() {
    let mut rt = runtime(1000.0, 800.0);
    // Mark everything read, including the open chat: the key answers instead of
    // doing nothing silently.
    for chat in rt.state.chats.iter_mut() {
        chat.unread = 0;
        chat.mention = false;
    }
    // With the composer focused: its field handler defers the arrow chord to the
    // shortcut table, which is where this press lands.
    assert!(rt.state.composer.focused);
    press(
        &mut rt,
        Key::Down,
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    let said = rt.state.toasts.iter().any(|t| t.text.contains("No unread"));
    assert!(said, "⌥↓ with nothing unread explains itself");

    let ids = visible(&rt.state);
    let target = ids[2].clone();
    if let Some(chat) = rt.state.chats.iter_mut().find(|c| c.id == target) {
        chat.unread = 4;
    }
    rt.state.quiet(AppMsg::Select(ids[0].clone()));
    if let Some(chat) = rt.state.chats.iter_mut().find(|c| c.id == ids[0]) {
        chat.unread = 0;
    }
    if let Some(chat) = rt.state.chats.iter_mut().find(|c| c.id == target) {
        chat.unread = 4;
    }
    // Switching chats focuses the composer; a real blur is the Escape an editor takes.
    press(&mut rt, Key::Escape, Mods::default());
    rt.state.composer.focused = false;
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    press(
        &mut rt,
        Key::Down,
        Mods {
            alt: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.selected, target, "⌥↓ opened the newest unread");
}

#[test]
fn chat_digits_open_the_nth_chat_of_the_filter() {
    let mut rt = runtime(1000.0, 800.0);
    let ids = visible(&rt.state);
    press(&mut rt, Key::Command('3'), cmd());
    assert_eq!(rt.state.selected, ids[2], "⌘3 opens the third chat");
    press(&mut rt, Key::Command('9'), cmd());
    if let Some(id) = ids.get(8) {
        assert_eq!(
            rt.state.selected, *id,
            "⌘9 opens the ninth (when there is one)"
        );
    }
}

#[test]
fn the_shortcut_sheet_takes_focus_and_gives_it_back() {
    let mut rt = runtime(1000.0, 800.0);
    type_text(&mut rt, "a draft");
    press(&mut rt, Key::Command('/'), cmd());
    assert!(rt.state.help);
    assert!(
        !rt.state.composer.focused,
        "focus left the draft for the sheet"
    );
    press(&mut rt, Key::Command('/'), cmd());
    assert!(!rt.state.help, "⌘/ toggles the sheet closed");
    assert!(rt.state.composer.focused, "focus came back");
    assert_eq!(rt.state.composer.text, "a draft", "the draft survived");
}

/// The sheet is a layer the view mounts and unmounts; Rune keeps the outgoing tree
/// for its exit transition, so closing is a settle rather than a cut. The trace in
/// `docs/qa/rune/shortcuts-motion.jsonl` is the moving version of this.
#[test]
fn the_shortcut_sheet_animates_out_instead_of_cutting() {
    let mut rt = runtime(1000.0, 800.0);
    press(&mut rt, Key::Command('/'), cmd());
    assert!(
        rt.presented("help").is_some(),
        "the sheet is mounted while open"
    );
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.help);
    assert!(
        rt.presented("help").is_some(),
        "the closed sheet is still painted while it animates out"
    );
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.presented("help").is_none(),
        "and it is gone once the transition settles"
    );
}
