#![cfg(not(feature = "live"))]

//! P1 — the inbox: order, filters, previews, row actions, keyboard navigation,
//! empty states, and the motion a reorder must have.
//!
//! The motion tests are the interesting ones: the bake-off taught us that a
//! screenshot cannot tell a slide from a jump, so `a_pinned_row_slides...`
//! reads every row's y on every frame and asserts there is no step and that the
//! rows land where Beeper's order says they should.

use booplet_rune::inbox_chrome::{FAV_MAX, FavKey, favourite_chats};
use booplet_rune::keys::{
    ChatListKey, ChatRowKey, InboxChipKey, InboxNewChatKey, InboxSearchKey, InboxSettingsKey,
    InboxUnreadKey, RowActionKey,
};
use booplet_rune::shortcuts::{self, Action};
use booplet_rune::view::inbox::rows;
use booplet_rune::{AppMsg, AppState, view};
use booplet_ui_model::backend::{Backend, BackendEvent, ChatDiff};
use booplet_ui_model::model::{AccountState, Chat, InboxFilter, Network, Tick, inbox_order};
use rune::{Env, Key, KeyEvent, Mods, PointerButton, Runtime, Tx};
use std::rc::Rc;

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (1200.0, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn settle(rt: &mut Runtime<AppState>, frames: usize) {
    for _ in 0..frames {
        rt.frame(1.0 / 120.0);
    }
}

fn has_key(rt: &Runtime<AppState>, key: &str) -> bool {
    rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
}

/// Every text run inside an element whose path carries `key`.
fn texts_under(rt: &Runtime<AppState>, key: &str) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| e.path.contains(key))
        .filter_map(|e| e.text)
        .collect()
}

/// The accessibility roles drawn inside `key`: an `<icon>` is a real logo
/// (`rune::icon`), a `text` run is the generated badge/name.
fn roles_under(rt: &Runtime<AppState>, key: &str) -> Vec<&'static str> {
    rt.elements()
        .into_iter()
        .filter(|e| e.path.contains(key))
        .map(|e| e.role)
        .collect()
}

fn click_key(rt: &mut Runtime<AppState>, key: &str) {
    let r = rt
        .presented(key)
        .unwrap_or_else(|| panic!("{key} is not on screen"))
        .0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    // Paint only, but a hover-revealed control enters the hit list on the frame
    // that draws it: the press needs that frame before the pointer goes down.
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

/// A still pointer over an element, with the frame that paints its hover.
fn hover_key(rt: &mut Runtime<AppState>, key: &str) {
    let r = rt
        .presented(key)
        .unwrap_or_else(|| panic!("{key} is not on screen"))
        .0;
    rt.pointer_move(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.frame(1.0 / 60.0);
}

fn opacity(rt: &Runtime<AppState>, key: &str) -> f32 {
    rt.elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .map_or(-1.0, |e| e.opacity)
}

fn chat(id: &str, name: &str, net: Network, ts: i64) -> Chat {
    let mut c = Chat::empty(id, name, net);
    c.ts = ts;
    c
}

// ---------------------------------------------------------------------------
// Ordering
// ---------------------------------------------------------------------------

#[test]
fn pinned_first_then_newest_real_message_then_empty_chats_last() {
    let mut s = AppState::with_mock(0);
    let mut pinned_old = chat("p1", "Pinned old", Network::Signal, 10);
    pinned_old.pinned = true;
    let mut pinned_new = chat("p2", "Pinned new", Network::Signal, 90);
    pinned_new.pinned = true;
    let newest = chat("n1", "Newest", Network::WhatsApp, 80);
    let middle = chat("n2", "Middle", Network::WhatsApp, 40);
    // No real message yet: no timestamp, sorts after every dated chat.
    let empty = chat("n0", "New chat", Network::Sms, 0);
    s.chats = vec![newest, empty, middle, pinned_old, pinned_new];

    let order: Vec<&str> = rows(&s).iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        order,
        ["p2", "p1", "n1", "n2", "n0"],
        "pins first (newest among themselves), then newest message, no-message last"
    );
    assert_eq!(
        s.chats
            .iter()
            .filter(|c| !c.pinned)
            .max_by_key(|c| c.ts)
            .map(|c| c.id.as_str()),
        Some("n1")
    );
}

#[test]
fn reactions_never_move_a_row() {
    let mut s = AppState::with_mock(12);
    let before = s.visible_ids();
    let id = s.selected.clone();
    let msg = s.timeline.first().map(|m| m.id.clone()).unwrap_or_default();
    let mut tx = Tx::default();
    s.update(
        AppMsg::React {
            chat_id: id,
            msg_id: msg,
            emoji: "❤️".into(),
        },
        &mut tx,
    );
    assert_eq!(s.visible_ids(), before, "a reaction is not new activity");
    assert!(s.timeline.iter().any(|m| !m.reactions.is_empty()));
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

#[test]
fn every_beeper_filter_works_over_a_thousand_rows() {
    let mut s = AppState::with_mock(1000);
    assert!(s.chats.len() >= 999);
    let all: Vec<String> = s.visible_ids();
    assert!(all.len() >= 999);

    let count = |s: &mut AppState, filter: InboxFilter| {
        let mut tx = Tx::default();
        s.update(AppMsg::Filter(filter), &mut tx);
        s.visible_ids().len()
    };

    let unread = count(&mut s, InboxFilter::Unread);
    let dms = count(&mut s, InboxFilter::Dms);
    let groups = count(&mut s, InboxFilter::Groups);
    assert!(unread > 0 && unread < all.len());
    assert_eq!(
        dms + groups,
        all.len(),
        "DMs and groups partition the inbox"
    );

    let mut tx = Tx::default();
    s.update(AppMsg::Filter(InboxFilter::Archived), &mut tx);
    assert!(
        s.visible_ids().is_empty(),
        "the fixture starts with an empty archive"
    );
    assert!(s.chats.iter().all(|c| !c.archived));

    let pinned = count(&mut s, InboxFilter::Pinned);
    assert!(pinned > 0);
    assert_eq!(pinned, s.chats.iter().filter(|c| c.pinned).count());

    // The network filters partition the Inbox exactly: each chat is in one.
    let mut sum = 0;
    for net in Network::ALL {
        sum += count(&mut s, InboxFilter::Network(net));
    }
    assert_eq!(
        sum,
        all.len(),
        "per-network filters cover the inbox without double counting"
    );

    // Probe 1: the header's count and the list use one predicate, so they can
    // never disagree at any step of the walk.
    for filter in [
        InboxFilter::All,
        InboxFilter::Unread,
        InboxFilter::Dms,
        InboxFilter::Groups,
        InboxFilter::Pinned,
        InboxFilter::Archived,
        InboxFilter::Network(Network::Signal),
        InboxFilter::All,
    ] {
        let mut tx = Tx::default();
        s.update(AppMsg::Filter(filter), &mut tx);
        assert_eq!(
            s.visible_ids().len(),
            booplet_rune::inbox_chrome::total(&s.chats, filter),
            "the count and the rows agree under {filter:?}"
        );
    }
}

#[test]
fn archive_and_unarchive_by_id_at_a_thousand_rows() {
    let mut s = AppState::with_mock(1000);
    let ids: Vec<String> = s.chats.iter().map(|c| c.id.clone()).collect();
    let mut tx = Tx::default();

    for id in &ids {
        s.update(AppMsg::Archive(id.clone()), &mut tx);
    }
    assert!(s.chats.iter().all(|c| c.archived));
    assert!(s.visible_ids().is_empty(), "the inbox is empty");

    s.update(AppMsg::Filter(InboxFilter::Archived), &mut tx);
    assert_eq!(
        s.visible_ids().len(),
        ids.len(),
        "the archive holds every chat"
    );

    // Unarchive half by id; the indices have all shifted, which is the trap the
    // id-addressed actions exist to avoid.
    for id in ids.iter().take(ids.len() / 2) {
        s.update(AppMsg::Archive(id.clone()), &mut tx);
    }
    assert_eq!(s.visible_ids().len(), ids.len() / 2);
    assert!(s.chats.iter().filter(|c| !c.archived).count() >= ids.len() / 2);

    // A missing id is a no-op, never a wrong row.
    s.update(AppMsg::Archive("not-a-chat".into()), &mut tx);
    s.update(AppMsg::Pin("not-a-chat".into()), &mut tx);
    s.update(AppMsg::MarkUnread("not-a-chat".into()), &mut tx);
}

#[test]
fn pin_mute_and_mark_unread_change_state_and_order() {
    let mut s = AppState::with_mock(12);
    let mut tx = Tx::default();
    let target = s
        .chats
        .iter()
        .find(|c| !c.pinned)
        .map(|c| c.id.clone())
        .unwrap_or_default();
    assert!(!target.is_empty());
    let pinned_count = s.chats.iter().filter(|c| c.pinned).count();

    s.update(AppMsg::Pin(target.clone()), &mut tx);
    assert!(s.chat(&target).map(|c| c.pinned).unwrap_or(false));
    let pos = s
        .visible_ids()
        .iter()
        .position(|id| *id == target)
        .expect("the pinned chat is in the inbox");
    assert_eq!(
        pos, pinned_count,
        "it joins the pinned block after the newer pins"
    );

    s.update(AppMsg::Mute(target.clone()), &mut tx);
    assert!(s.chat(&target).map(|c| c.muted).unwrap_or(false));

    s.update(AppMsg::MarkUnread(target.clone()), &mut tx);
    assert!(s.chat(&target).map(|c| c.unread >= 1).unwrap_or(false));

    s.update(AppMsg::Pin(target.clone()), &mut tx);
    assert!(!s.chat(&target).map(|c| c.pinned).unwrap_or(true));
}

// ---------------------------------------------------------------------------
// Previews
// ---------------------------------------------------------------------------

#[test]
fn previews_follow_core_beeper_rules() {
    use booplet_core::classify::ChatType;
    use booplet_core::roomlist::preview_line;

    let case = |body: &str, sender: Option<&str>, own: bool, kind: ChatType| {
        let mut c = Chat::empty("c", "Chat", Network::WhatsApp);
        c.is_dm = kind == ChatType::Dm;
        c.preview = preview_line(body, sender, own, kind);
        c.preview_line()
    };
    assert_eq!(
        case("Dinner at 7", Some("Sheila"), false, ChatType::Dm),
        "Dinner at 7"
    );
    assert_eq!(
        case("Dinner at 7", None, true, ChatType::Dm),
        "You: Dinner at 7"
    );
    assert_eq!(
        case("Dinner at 7", Some("Sheila"), false, ChatType::Group),
        "Sheila: Dinner at 7"
    );
    assert_eq!(
        case("Dinner at 7", None, false, ChatType::Group),
        "Someone: Dinner at 7",
        "an unresolved sender is never a raw id, never a prefix-less group line"
    );

    // The fixture uses the same function, so no DM row carries a sender prefix
    // and the group rows never silently drop it.
    let s = AppState::with_mock(300);
    let mut someone = 0;
    let mut groups = 0;
    for c in &s.chats {
        let line = c.preview_line();
        if c.is_dm {
            assert!(
                !line.starts_with(&format!("{}: ", c.name)),
                "a DM preview must not be prefixed with the chat name: {line:?}"
            );
        } else if !c.draft {
            groups += 1;
            assert!(
                line.contains(": "),
                "a group preview names its sender: {line:?}"
            );
            if line.starts_with("Someone: ") {
                someone += 1;
            }
        }
    }
    assert!(groups > 0);
    let _ = someone;
}

#[test]
fn a_draft_preview_carries_the_live_text() {
    let mut s = AppState::with_mock(12);
    let id = s.selected.clone();
    s.composer.text = "half a thought".into();
    let mut tx = Tx::default();
    s.update(AppMsg::DraftChanged, &mut tx);
    assert_eq!(s.draft_text(&id).as_deref(), Some("half a thought"));
    assert!(s.chat(&id).map(|c| c.draft).unwrap_or(false));
    // The row shows the live draft, not the last message.
    assert_eq!(
        booplet_rune::inbox_row::preview_line(&s, s.chat(&id).expect("the chat")),
        "Draft: half a thought"
    );
}

// ---------------------------------------------------------------------------
// Presentation
// ---------------------------------------------------------------------------

#[test]
fn unread_dot_pill_mention_muted_tick_and_no_timestamp() {
    let mut s = AppState::with_mock(0);
    let mut count = chat("a", "Maya", Network::WhatsApp, 100);
    count.unread = 2;
    count.preview = "You: on my way".into();
    count.tick = Tick::Read;
    let mut one = chat("b", "Tom", Network::WhatsApp, 90);
    one.unread = 1;
    one.preview = "see you".into();
    let mut mention = chat("c", "Family", Network::IMessage, 80);
    mention.is_dm = false;
    mention.unread = 3;
    mention.mention = true;
    mention.preview = "Sam: dinner?".into();
    let mut muted = chat("d", "Quiet", Network::Signal, 70);
    muted.unread = 5;
    muted.muted = true;
    muted.preview = "no noise".into();
    let mut muted_mention = chat("e", "Quiet, but you", Network::Telegram, 60);
    muted_mention.unread = 2;
    muted_mention.muted = true;
    muted_mention.mention = true;
    muted_mention.preview = "Nadia: @you".into();
    let empty = chat("f", "No messages yet", Network::Sms, 0);
    s.chats = vec![count, one, mention, muted, muted_mention, empty.clone()];
    s.selected = "a".into();

    let rt = runtime(s);
    // A count pill for more than one unread, with the number keyed.
    assert!(
        has_key(&rt, "unread-count-2-false"),
        "two unread shows the count"
    );
    // One unread is a dot, not a pill.
    assert!(!has_key(&rt, "unread-count-1-false"), "one unread is a dot");
    // A mention shows @, even three deep.
    assert!(has_key(&rt, "unread-count-3-true"));
    assert!(
        texts_under(&rt, "unread-count-3-true")
            .iter()
            .any(|t| t == "@")
    );
    // A muted chat makes no count noise at all ...
    assert!(!has_key(&rt, "unread-count-5-false"));
    // ... except for a mention, which is a quiet @.
    assert!(has_key(&rt, "unread-count-2-true"));
    // Read receipts are checks on your own last message.
    assert!(has_key(&rt, "unread-count-tick-read"));
    assert!(
        texts_under(&rt, "unread-count-tick-read")
            .iter()
            .any(|t| t == "✓✓")
    );

    // The no-message row has no time cell: its only text is the name and the
    // empty preview, never a "now" or an epoch date.
    let texts = texts_under(&rt, "chat-row-f");
    assert!(texts.iter().any(|t| t == "No messages yet"), "{texts:?}");
    assert!(
        !texts.iter().any(|t| t == "now" || t.ends_with('d')),
        "{texts:?}"
    );
}

#[test]
fn an_empty_filter_shows_its_own_empty_state() {
    let mut s = AppState::with_mock(12);
    let mut tx = Tx::default();
    s.update(AppMsg::Filter(InboxFilter::Archived), &mut tx);
    let rt = runtime(s);
    assert!(
        has_key(&rt, "inbox-empty"),
        "Archive with no rows has an empty state"
    );
    assert!(
        !has_key(&rt, "chat-list"),
        "the list is replaced, not blank"
    );
    let texts = texts_under(&rt, "inbox-empty");
    assert!(
        texts.iter().any(|t| t.to_lowercase().contains("archive")),
        "{texts:?}"
    );

    // No chats at all: the Inbox itself has an empty state, not a blank pane.
    let mut s = AppState::with_mock(0);
    let mut tx = Tx::default();
    s.update(AppMsg::Filter(InboxFilter::All), &mut tx);
    let rt = runtime(s);
    let texts = texts_under(&rt, "inbox-empty");
    assert!(
        texts.iter().any(|t| t.to_lowercase().contains("no chats")),
        "{texts:?}"
    );
}

// ---------------------------------------------------------------------------
// Row actions
// ---------------------------------------------------------------------------

#[test]
fn hover_is_paint_only_and_the_action_pill_rests_hidden() {
    // QA round 2 (P2-1): a pointer crossing rows must not commit the view. The
    // pill is always mounted and `group_opacity` reveals it, so the assertion is
    // the painted opacity and the runtime's commit counter, not `AppState`.
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 10);
    let ids = rt.state.visible_ids();
    let id = ids
        .get(4)
        .cloned()
        .expect("the fifth row is above the fold");
    let pin = RowActionKey::new(format!("{id}-pin"));
    assert_eq!(opacity(&rt, pin.as_str()), 0.0, "the pill rests hidden");

    let before = rt.stats.commits;
    hover_key(&mut rt, ChatRowKey::new(&id).as_str());
    assert_eq!(
        rt.stats.commits, before,
        "hovering a row must not commit the view"
    );
    assert_eq!(opacity(&rt, pin.as_str()), 1.0, "hover reveals the pill");

    // Crossing to the next row is the same paint-only path in both directions.
    let next = ids
        .get(5)
        .cloned()
        .expect("the sixth row is above the fold");
    let next_pin = RowActionKey::new(format!("{next}-pin"));
    let before = rt.stats.commits;
    hover_key(&mut rt, ChatRowKey::new(&next).as_str());
    // The old row's pill fades out (0.1 s) while the new one lands instantly;
    // both are paint steps on the same frames.
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.stats.commits, before,
        "crossing rows must not commit the view"
    );
    assert_eq!(opacity(&rt, next_pin.as_str()), 1.0);
    assert!(
        opacity(&rt, pin.as_str()) <= 0.01,
        "the old row rests again: {}",
        opacity(&rt, pin.as_str())
    );
}

#[test]
fn hover_actions_act_on_their_row_and_do_not_select_it() {
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 6);
    let ids = rt.state.visible_ids();
    let id = ids
        .get(4)
        .cloned()
        .expect("the fifth row is above the fold");
    let selected_before = rt.state.selected.clone();
    assert_ne!(id, selected_before);

    hover_key(&mut rt, ChatRowKey::new(&id).as_str());
    for action in ["archive", "pin", "mute", "unread"] {
        let key = RowActionKey::new(format!("{id}-{action}"));
        assert_eq!(opacity(&rt, key.as_str()), 1.0, "hover reveals {action}");
    }

    click_key(&mut rt, RowActionKey::new(format!("{id}-pin")).as_str());
    assert!(
        rt.state.chat(&id).map(|c| c.pinned).unwrap_or(false),
        "the pin action pinned the row"
    );
    assert_eq!(
        rt.state.selected, selected_before,
        "pressing an action must not also press the row"
    );

    // Mark unread keeps the row; archive removes it from the Inbox. Pin moved
    // the row (its pin order springs), so let that settle before aiming again.
    settle(&mut rt, 40);
    click_key(&mut rt, RowActionKey::new(format!("{id}-unread")).as_str());
    assert!(rt.state.chat(&id).map(|c| c.unread >= 1).unwrap_or(false));
    assert!(rt.state.visible_ids().contains(&id));

    settle(&mut rt, 10);
    click_key(&mut rt, RowActionKey::new(format!("{id}-archive")).as_str());
    assert!(rt.state.chat(&id).map(|c| c.archived).unwrap_or(false));
    assert!(
        !rt.state.visible_ids().contains(&id),
        "archived rows leave the Inbox"
    );
}

// ---------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------

#[test]
fn arrows_walk_the_list_and_enter_opens() {
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 6);
    let ids = rt.state.visible_ids();
    let first = ids.first().cloned().expect("rows");
    click_key(&mut rt, ChatRowKey::new(&first).as_str());
    assert_eq!(rt.state.selected, first, "a click opens the chat");

    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    let second = ids.get(1).cloned().unwrap_or_default();
    assert_eq!(rt.state.cursor.as_deref(), Some(second.as_str()));
    assert_eq!(
        rt.state.selected, first,
        "↓ moves the cursor, it does not open"
    );

    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, second, "Enter opens the cursor");

    rt.key(KeyEvent {
        key: Key::Up,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.cursor.as_deref(), Some(first.as_str()));
}

#[test]
fn typing_after_focusing_the_list_reaches_the_composer() {
    let mut rt = runtime(AppState::with_mock(12));
    settle(&mut rt, 6);
    let id = rt
        .state
        .visible_ids()
        .first()
        .cloned()
        .expect("the fixture has rows");
    click_key(&mut rt, ChatRowKey::new(&id).as_str());
    rt.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.composer.text, "x",
        "the keystroke is not swallowed"
    );
    assert!(rt.state.composer.focused);
}

// ---------------------------------------------------------------------------
// Motion
// ---------------------------------------------------------------------------

#[test]
fn a_pinned_row_slides_and_the_rows_it_passes_slide_too() {
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 40);
    let ids = rt.state.visible_ids();
    let target = ids
        .get(6)
        .cloned()
        .expect("the seventh row is above the fold");
    let watched = [
        ids.get(3).cloned().unwrap_or_default(),
        ids.get(4).cloned().unwrap_or_default(),
        ids.get(5).cloned().unwrap_or_default(),
        target.clone(),
    ];
    let y = |rt: &Runtime<AppState>, id: &str| {
        rt.presented(ChatRowKey::new(id).as_str())
            .map(|p| p.0[1])
            .expect("a watched row is mounted")
    };
    let before: Vec<f32> = watched.iter().map(|id| y(&rt, id)).collect();

    rt.update(|s, tx| s.update(AppMsg::Pin(target.clone()), tx));
    let mut frames: Vec<Vec<f32>> = Vec::new();
    for _ in 0..120 {
        rt.frame(1.0 / 120.0);
        frames.push(watched.iter().map(|id| y(&rt, id)).collect());
    }

    // No row jumps between frames, and none heads backwards.
    let mut last = before.clone();
    for (f, frame) in frames.iter().enumerate() {
        for (k, &now) in frame.iter().enumerate() {
            assert!(
                (now - last[k]).abs() <= 16.0,
                "row {} jumped {} pt on frame {f}: {:?}",
                watched[k],
                now - last[k],
                frame
            );
        }
        last = frame.clone();
    }
    let landed = frames.last().expect("120 frames");
    // The pinned row rose above the three older pins; each row it passed
    // moved down exactly one row.
    assert!(
        (landed[3] - (before[3] - 3.0 * 62.0)).abs() < 1.0,
        "the pin slides up: {landed:?}"
    );
    for k in 0..3 {
        assert!(
            (landed[k] - (before[k] + 62.0)).abs() < 1.0,
            "{} slides down one row: {landed:?}",
            watched[k]
        );
    }
    assert!(!rt.animating, "the reorder settles");
}

#[test]
fn an_archive_removal_does_not_snap_the_rows_below() {
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 40);
    let ids = rt.state.visible_ids();
    let gone = ids.get(2).cloned().expect("a row");
    let below = [
        ids.get(3).cloned().unwrap_or_default(),
        ids.get(4).cloned().unwrap_or_default(),
    ];
    let y = |rt: &Runtime<AppState>, id: &str| {
        rt.presented(ChatRowKey::new(id).as_str()).map(|p| p.0[1])
    };
    let before: Vec<f32> = below.iter().filter_map(|id| y(&rt, id)).collect();
    rt.update(|s, tx| s.update(AppMsg::Archive(gone.clone()), tx));
    let mut last = before.clone();
    for frame in 0..120 {
        rt.frame(1.0 / 120.0);
        for (k, id) in below.iter().enumerate() {
            let Some(now) = y(&rt, id) else { continue };
            let was = last[k];
            assert!(
                (now - was).abs() <= 16.0,
                "row {id} jumped {} pt on frame {frame}",
                now - was
            );
            last[k] = now;
        }
    }
    for (k, id) in below.iter().enumerate() {
        let now = y(&rt, id).unwrap_or(last[k]);
        assert!(
            (now - (before[k] - 62.0)).abs() < 1.0,
            "row {id} closes the gap without a step: {now} from {}",
            before[k]
        );
    }
}

// ---------------------------------------------------------------------------
// Favourites (D1)
// ---------------------------------------------------------------------------

fn fav_x(rt: &Runtime<AppState>, id: &str) -> Option<f32> {
    rt.presented(FavKey::new(id).as_str()).map(|p| p.0[0])
}

#[test]
fn middle_click_archives_the_row_under_the_pointer() {
    // Probe 1's gesture: middle-click archives without opening the chat.
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 6);
    let id = rt
        .state
        .visible_ids()
        .get(4)
        .cloned()
        .expect("the fifth row");
    let open_before = rt.state.selected.clone();
    let r = rt
        .presented(ChatRowKey::new(&id).as_str())
        .expect("the row is on screen")
        .0;
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    rt.pointer_move(x, y);
    rt.button_down(x, y, PointerButton::Middle);
    rt.button_up(x, y, PointerButton::Middle);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.chat(&id).map(|c| c.archived).unwrap_or(false),
        "middle-click archives"
    );
    assert!(!rt.state.visible_ids().contains(&id));
    assert_eq!(rt.state.selected, open_before, "and does not open the chat");
}

#[test]
fn favourites_are_the_unarchived_pins_in_tag_order_then_recency() {
    let mut s = AppState::with_mock(40);
    let mut tx = Tx::default();
    // Pins are favourites; with no tag orders yet, the newest wins.
    let pinned: Vec<&str> = favourite_chats(&s).iter().map(|c| c.id.as_str()).collect();
    let mut expected: Vec<&Chat> = s.chats.iter().filter(|c| c.pinned && !c.archived).collect();
    expected.sort_by(|a, b| booplet_rune::favourites::compare(a, b));
    let want: Vec<&str> = expected.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(pinned, want);
    assert_eq!(pinned.len(), 3, "the fixture pins three chats");

    // Archiving a favourite removes it from the strip, not just the list.
    let gone = pinned[1].to_string();
    s.update(AppMsg::Archive(gone.clone()), &mut tx);
    assert!(s.chat(&gone).map(|c| c.archived).unwrap_or(false));
    assert!(
        !favourite_chats(&s).iter().any(|c| c.id == gone),
        "an archived chat is not a favourite"
    );

    // A tag order beats recency: the oldest pin can lead the strip.
    let oldest = s
        .chats
        .iter()
        .filter(|c| c.pinned && !c.archived)
        .min_by_key(|c| c.ts)
        .map(|c| c.id.clone())
        .expect("a pin");
    if let Some(chat) = s.chats.iter_mut().find(|c| c.id == oldest) {
        chat.favourite_order = Some(0.01);
    }
    assert_eq!(
        favourite_chats(&s).first().map(|c| c.id.as_str()),
        Some(oldest.as_str()),
        "the tag's order sorts the strip, not the newest message"
    );

    // Pinning adds one, and the cap is nine (GTK's `truncate(9)`).
    let ids: Vec<String> = s
        .chats
        .iter()
        .filter(|c| !c.pinned && !c.archived)
        .map(|c| c.id.clone())
        .collect();
    for id in ids.iter().take(20) {
        s.update(AppMsg::Pin(id.clone()), &mut tx);
    }
    assert_eq!(favourite_chats(&s).len(), FAV_MAX);
}

#[test]
fn favourites_hide_in_the_archive_and_under_a_network() {
    let s = AppState::with_mock(40);
    let first = favourite_chats(&s)
        .first()
        .map(|c| c.id.clone())
        .expect("a pin");
    let mut rt = runtime(s);
    settle(&mut rt, 6);
    assert!(
        has_key(&rt, FavKey::new(&first).as_str()),
        "the strip is mounted in All"
    );
    // Pinned is a view of the same set, so the strip stays.
    rt.update(|s, tx| s.update(AppMsg::Filter(InboxFilter::Pinned), tx));
    rt.frame(1.0 / 60.0);
    assert!(has_key(&rt, FavKey::new(&first).as_str()));

    // Archive and per-network breakdowns have no favourites (GTK's rule). The
    // cells are exiting for 150 ms, so ask what is presented, not what exists.
    rt.update(|s, tx| s.update(AppMsg::Filter(InboxFilter::Archived), tx));
    settle(&mut rt, 60);
    assert!(rt.presented(FavKey::new(&first).as_str()).is_none());
    rt.update(|s, tx| s.update(AppMsg::Filter(InboxFilter::Network(Network::WhatsApp)), tx));
    settle(&mut rt, 60);
    assert!(rt.presented(FavKey::new(&first).as_str()).is_none());

    // No pins at all (everything archived): no strip and no label.
    let mut s = AppState::with_mock(12);
    for chat in s.chats.iter_mut() {
        chat.archived = true;
    }
    let mut rt = runtime(s);
    settle(&mut rt, 6);
    assert!(rt.presented("favourites").is_none());
}

#[test]
fn a_favourite_opens_its_chat_without_pressing_the_row() {
    let mut rt = runtime(AppState::with_mock(40));
    settle(&mut rt, 6);
    let favs: Vec<String> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert!(favs.len() >= 3);
    let target = favs[1].clone();
    assert_ne!(rt.state.selected, target);

    click_key(&mut rt, FavKey::new(&target).as_str());
    assert_eq!(rt.state.selected, target, "the chip opens its chat");
    assert!(
        !rt.state.composer.focused,
        "focus is on the chip, not the composer, so keys keep walking the UI"
    );

    // The open chat wears the chip's ring: the cell is keyed and keeps its slot.
    assert!(has_key(&rt, FavKey::new(&target).as_str()));
    let (x, w) = rt
        .presented(FavKey::new(&target).as_str())
        .map(|p| (p.0[0], p.0[2]))
        .expect("the chip is mounted");
    assert!(w > 40.0 && x > 0.0, "the chip has a real box: {x} {w}");
}

#[test]
fn favourites_keyboard_walks_the_strip_and_enter_opens() {
    let mut rt = runtime(AppState::with_mock(40));
    settle(&mut rt, 6);
    let favs: Vec<String> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert!(favs.len() >= 3);

    rt.update(|_, tx| tx.focus(FavKey::new(&favs[0]).as_str(), false));
    rt.frame(1.0 / 60.0);
    let focused = |rt: &Runtime<AppState>, id: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(FavKey::new(id).as_str()))
            .map(|e| e.focused)
            .unwrap_or(false)
    };
    assert!(focused(&rt, &favs[0]), "the first chip takes focus");

    // ←/→ move focus, they do not open.
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(focused(&rt, &favs[1]), "→ moves to the next favourite");
    assert_ne!(rt.state.selected, favs[1], "→ does not open it");

    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, favs[1], "Enter opens the focused chip");
    assert!(
        rt.state.composer.focused,
        "opening a chat hands the keyboard to the composer"
    );

    // Back on the strip: ← walks the same line.
    rt.update(|_, tx| tx.focus(FavKey::new(&favs[1]).as_str(), false));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(focused(&rt, &favs[0]), "← walks back");
}

#[test]
fn a_new_favourite_enters_with_presence_and_shifts_the_rest_smoothly() {
    let mut rt = runtime(AppState::with_mock(40));
    settle(&mut rt, 40);
    let favs: Vec<String> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    let watched: Vec<String> = favs.iter().take(3).cloned().collect();
    let before: Vec<f32> = watched
        .iter()
        .map(|id| fav_x(&rt, id).expect("a favourite chip"))
        .collect();

    // Pin a chat whose newest message beats every favourite: it joins the front
    // of the strip, so every favourite after it moves exactly one cell.
    let target = rt
        .state
        .chats
        .iter()
        .filter(|c| !c.pinned && !c.archived)
        .max_by_key(|c| c.ts)
        .map(|c| c.id.clone())
        .expect("an unpinned chat");
    let top = rt.state.chats.iter().map(|c| c.ts).max().unwrap_or(0);
    rt.update(|s, tx| {
        if let Some(chat) = s.chats.iter_mut().find(|c| c.id == target) {
            chat.ts = top + 60;
            chat.preview = "newest in the inbox".into();
        }
        s.update(AppMsg::Pin(target.clone()), tx);
    });

    let mut last = before.clone();
    let mut saw_motion = false;
    for frame in 0..120 {
        rt.frame(1.0 / 120.0);
        for (k, id) in watched.iter().enumerate() {
            if let Some(now) = fav_x(&rt, id) {
                assert!(
                    (now - last[k]).abs() <= 16.0,
                    "{id} jumped {} pt on frame {frame}",
                    now - last[k]
                );
                if (now - last[k]).abs() > 0.5 {
                    saw_motion = true;
                }
                last[k] = now;
            }
        }
    }
    assert!(
        saw_motion,
        "the favourites it passes glide, they do not jump"
    );
    for (k, id) in watched.iter().enumerate() {
        let landed = fav_x(&rt, id).expect("still mounted");
        assert!(
            (landed - (before[k] + 60.0)).abs() < 1.0,
            "{id} lands one cell right: {landed} from {}",
            before[k]
        );
    }
    assert!(
        has_key(&rt, FavKey::new(&target).as_str()),
        "the new favourite is mounted"
    );
    assert!(!rt.animating, "the strip settles");
}

#[test]
fn an_unpinned_favourite_leaves_and_the_rest_close_the_gap() {
    let mut rt = runtime(AppState::with_mock(40));
    settle(&mut rt, 40);
    let favs: Vec<String> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert!(favs.len() >= 3);
    let gone = favs[1].clone();
    let watched: Vec<String> = favs.iter().skip(2).cloned().collect();
    let before: Vec<f32> = watched
        .iter()
        .map(|id| fav_x(&rt, id).expect("a favourite chip"))
        .collect();

    rt.update(|s, tx| s.update(AppMsg::Pin(gone.clone()), tx));
    let mut last = before.clone();
    let mut fading = false;
    let mut saw_motion = false;
    for frame in 0..120 {
        rt.frame(1.0 / 120.0);
        if let Some(cell) = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(FavKey::new(&gone).as_str()))
            && cell.exiting
            && cell.opacity < 0.95
        {
            fading = true;
        }
        for (k, id) in watched.iter().enumerate() {
            if let Some(now) = fav_x(&rt, id) {
                assert!(
                    (now - last[k]).abs() <= 16.0,
                    "{id} jumped {} pt on frame {frame}",
                    now - last[k]
                );
                if (now - last[k]).abs() > 0.5 {
                    saw_motion = true;
                }
                last[k] = now;
            }
        }
    }
    assert!(fading, "the removed cell fades instead of vanishing");
    assert!(saw_motion, "the cells after it glide left");
    for (k, id) in watched.iter().enumerate() {
        let landed = fav_x(&rt, id).expect("still a favourite");
        assert!(
            (landed - (before[k] - 60.0)).abs() < 1.0,
            "{id} lands one cell left: {landed} from {}",
            before[k]
        );
    }
    assert!(rt.presented(FavKey::new(&gone).as_str()).is_none());
    assert!(!rt.animating, "the strip settles");
}

#[test]
fn an_arriving_chat_slides_in_at_the_list_edge() {
    let mut rt = runtime(AppState::with_mock(20));
    settle(&mut rt, 40);
    let mut fresh = chat("arrived", "New arrival", Network::WhatsApp, 0);
    fresh.preview = "just landed".into();
    fresh.unread = 1;
    fresh.ts = rt.state.now + 60;
    let id = fresh.id.clone();
    assert!(!has_key(&rt, ChatRowKey::new(&id).as_str()));

    // A backend chat arrival is not input-caused; the update asks for the
    // animated commit, because an arrival is worth its entrance.
    rt.update(|s, tx| {
        s.update(
            AppMsg::Backend(BackendEvent::ChatDiffs(vec![ChatDiff::Added(fresh)])),
            tx,
        )
    });
    assert!(
        rt.state.visible_ids().contains(&id),
        "the arrived chat is in the inbox"
    );
    rt.frame(1.0 / 60.0);
    assert!(
        has_key(&rt, ChatRowKey::new(&id).as_str()),
        "it mounts at the edge"
    );

    let pose = |rt: &Runtime<AppState>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(ChatRowKey::new(&id).as_str()))
            .map(|e| (e.rect[1], e.opacity))
    };
    // Every row on screen: none may jump while the arrival takes its place. The
    // virtual list anchors the reader's row, so the rows below hold still; the
    // entrance is the arriving row's own slide and fade.
    let rows_on_screen = |rt: &Runtime<AppState>| -> Vec<(String, f32)> {
        rt.elements()
            .into_iter()
            .filter_map(|e| {
                let key = e.key?;
                let id = key.strip_prefix("chat-row-")?;
                rt.presented(&key).map(|p| (id.to_string(), p.0[1]))
            })
            .collect()
    };
    let mut last_rows = rows_on_screen(&rt);

    let (first_y, first_opacity) = pose(&rt).expect("mounted");
    let mut last_y = first_y;
    let mut rising = false;
    let mut faded = first_opacity < 0.9;
    for frame in 0..120 {
        rt.frame(1.0 / 120.0);
        if let Some((y, opacity)) = pose(&rt) {
            assert!(
                (y - last_y).abs() <= 16.0,
                "the row jumped {} pt on frame {frame}",
                y - last_y
            );
            if y < last_y - 0.2 {
                rising = true;
            }
            if opacity < 0.9 {
                faded = true;
            }
            last_y = y;
        }
        let rows = rows_on_screen(&rt);
        for (key, y) in &rows {
            if let Some((_, was)) = last_rows.iter().find(|(k, _)| k == key) {
                assert!(
                    (y - was).abs() <= 16.0,
                    "{key} jumped {} pt on frame {frame}",
                    y - was
                );
            }
        }
        last_rows = rows;
    }
    assert!(faded, "it fades in from the list's background");
    assert!(rising, "it slides up into its slot");
    assert!(!rt.animating, "the arrival settles");
    let (landed, opacity) = pose(&rt).expect("still mounted");
    assert!((opacity - 1.0).abs() < 0.01, "it lands at full opacity");
    assert!(
        landed < first_y,
        "it travelled to its slot: {landed} from {first_y}"
    );
}

#[test]
fn favourites_are_a_sidebar_surface_not_a_compact_one() {
    // At 400 the shell has no inbox at all (GTK's compact mode hides it too), so
    // the strip must not appear anywhere else in the window.
    let mut rt = runtime(AppState::with_mock(40));
    rt.set_viewport((400.0, 800.0), 1.0);
    settle(&mut rt, 90);
    assert!(rt.presented("sidebar").is_none(), "compact has no sidebar");
    assert!(rt.presented("favourites").is_none());
    assert!(
        rt.presented(
            FavKey::new(
                favourite_chats(&rt.state)
                    .first()
                    .map(|c| c.id.as_str())
                    .unwrap_or("")
            )
            .as_str()
        )
        .is_none()
    );
}

#[test]
fn the_favourites_grid_reflows_with_the_pane_and_caps_at_nine() {
    use booplet_rune::inbox_chrome::{favourite_cell_w, favourite_columns};
    assert_eq!(favourite_columns(320.0), 5, "the sidebar's five columns");
    assert_eq!(favourite_columns(400.0), 6, "a wider pane gains a column");
    assert_eq!(favourite_columns(240.0), 3, "a narrow pane loses one");
    assert!(favourite_columns(120.0) >= 1);
    for w in [240.0, 320.0, 400.0, 560.0] {
        let cols = favourite_columns(w);
        let cell = favourite_cell_w(w, cols);
        let used = cell * cols as f32 + (cols as f32 - 1.0) * 6.0;
        assert!(
            used <= w - 24.0 + 0.01,
            "{w} pt: {cols} columns of {cell} use {used}"
        );
    }

    // Nine favourites fill two lines of five at the sidebar width, and every
    // one of them is mounted (the strip is a grid, not a scroller).
    let mut s = AppState::with_mock(40);
    let mut tx = Tx::default();
    let ids: Vec<String> = s
        .chats
        .iter()
        .filter(|c| !c.pinned && !c.archived)
        .map(|c| c.id.clone())
        .take(12)
        .collect();
    for id in ids {
        s.update(AppMsg::Pin(id), &mut tx);
    }
    let favs: Vec<String> = favourite_chats(&s).iter().map(|c| c.id.clone()).collect();
    assert_eq!(favs.len(), FAV_MAX);
    let rt = runtime(s);
    assert!(rt.presented("fav-row-0").is_some());
    assert!(rt.presented("fav-row-1").is_some());
    for id in &favs {
        assert!(
            rt.presented(FavKey::new(id).as_str()).is_some(),
            "every favourite is on screen: {id}"
        );
    }
    assert!(rt.presented("fav-row-2").is_none(), "nine fit in two lines");
}

// ---------------------------------------------------------------------------
// Sorting helper sanity
// ---------------------------------------------------------------------------

#[test]
fn every_network_has_its_own_chip_and_badge() {
    let mut s = AppState::with_mock(40);
    // Every bridge the live mapper knows is a chip, not only the ones a
    // particular fixture happens to contain.
    for net in Network::ALL {
        let mut c = Chat::empty(format!("badge-{}", net.id()), "Badge", net);
        c.ts = 1;
        s.chats.push(c);
    }
    let rt = runtime(s);
    for net in Network::ALL {
        let key = InboxChipKey::new(net.id());
        assert!(
            rt.presented(key.as_str()).is_some(),
            "{net:?} has a network chip"
        );
        let labels = texts_under(&rt, key.as_str());
        if net == Network::Other {
            // No published mark: the generated glyph stays, spelled exactly as
            // the model's badge.
            assert!(
                labels.iter().any(|t| t == net.badge()),
                "{net:?}'s chip draws {:?}, saw {labels:?}",
                net.badge()
            );
        } else {
            // First-class networks draw their real logo (`network_marks`):
            // an icon element, not a text badge. (The chip's name label can
            // equal the old badge string — "SMS" — so only the icon proves it.)
            let roles = roles_under(&rt, key.as_str());
            assert!(
                roles.contains(&"icon"),
                "{net:?}'s chip draws no logo icon, roles {roles:?}"
            );
        }
        assert!(
            labels.iter().any(|t| t == net.label()),
            "{net:?}'s chip names the network, saw {labels:?}"
        );
    }
}

#[test]
fn network_chips_need_chats_or_a_set_up_account() {
    let mut s = AppState::with_mock(40);
    // Leave one network with chats; every other chip must justify itself.
    s.chats.retain(|c| c.network == Network::WhatsApp);
    s.accounts.retain(|a| a.network != Network::Discord);
    for a in &mut s.accounts {
        if a.network == Network::IMessage {
            // Beeper lists its cloud iMessage bridge before the user links it.
            a.state = AccountState::Unconfigured;
        }
    }
    let rt = runtime(s);
    let chip = |net: Network| rt.presented(InboxChipKey::new(net.id()).as_str()).is_some();

    assert!(chip(Network::WhatsApp), "chats earn a chip");
    assert!(
        chip(Network::Signal),
        "a set-up account with no chats earns a chip, so the filter is still reachable"
    );
    assert!(
        !chip(Network::IMessage),
        "an unconfigured bridge with no chats has no chip"
    );
    assert!(
        !chip(Network::Discord),
        "a network with no chats and no account has no chip"
    );
}

#[test]
fn the_selected_network_keeps_its_chip_when_its_chats_go() {
    let mut s = AppState::with_mock(40);
    let mut tx = Tx::default();
    s.update(
        AppMsg::Filter(InboxFilter::Network(Network::Discord)),
        &mut tx,
    );
    s.chats.retain(|c| c.network != Network::Discord);
    s.accounts.retain(|a| a.network != Network::Discord);
    let rt = runtime(s);
    assert!(
        rt.presented(InboxChipKey::new(Network::Discord.id()).as_str())
            .is_some(),
        "the active chip never vanishes from under the pointer"
    );
}

#[test]
fn a_three_digit_network_count_stays_inside_its_chip() {
    // QA round 1, P2-3: "99+" overflowed the 48 pt rail by ~4 pt. The rail is
    // gone, so the same count now lives in the chip: the text is the capped
    // "99+" and the chip stays inside the 320 pt pane.
    let mut s = AppState::with_mock(120);
    for c in &mut s.chats {
        c.network = Network::WhatsApp;
        c.unread = 1;
    }
    let rt = runtime(s);
    let key = InboxChipKey::new(Network::WhatsApp.id());
    let [x, _, w, _] = rt
        .presented(key.as_str())
        .expect("the WhatsApp chip is on screen")
        .0;
    let [sx, _, sw, _] = rt.presented("sidebar").expect("the wide sidebar").0;
    assert!(
        x >= sx && x + w <= sx + sw + 0.01,
        "the chip spans {x:.1}..{:.1}, outside the {sw} pt pane",
        x + w
    );
    let labels = texts_under(&rt, key.as_str());
    assert!(
        labels.iter().any(|t| t == "99+"),
        "the chip caps the count, saw {labels:?}"
    );
}

#[test]
fn the_header_badge_carries_the_inbox_unread_total() {
    // The rail's Inbox badge is gone with the rail; the header's unread badge is
    // the same total on the default All view (`unread_in` over the current
    // filter, which for All is `space_unread(chats, false)`), and the archive
    // total when the Archive is showing.
    let mut s = AppState::with_mock(40);
    for (i, c) in s.chats.iter_mut().enumerate() {
        c.archived = i % 3 == 0;
        c.unread = 1;
    }
    let inbox = booplet_rune::inbox_chrome::space_unread(&s.chats, false);
    let archive = booplet_rune::inbox_chrome::space_unread(&s.chats, true);
    assert!(inbox > 0 && archive > 0, "the fixture has both spaces");
    let rt = runtime(s);
    let texts = texts_under(&rt, InboxUnreadKey::raw().as_str());
    assert!(
        texts.iter().any(|t| t == &inbox.to_string()),
        "the header shows the inbox total {inbox}, saw {texts:?}"
    );

    let mut s = AppState::with_mock(40);
    for (i, c) in s.chats.iter_mut().enumerate() {
        c.archived = i % 3 == 0;
        c.unread = 1;
    }
    s.filter = InboxFilter::Archived;
    let rt = runtime(s);
    let texts = texts_under(&rt, InboxUnreadKey::raw().as_str());
    assert!(
        texts.iter().any(|t| t == &archive.to_string()),
        "in the Archive the header shows its own total {archive}, saw {texts:?}"
    );
}

#[test]
fn the_inbox_header_carries_search_new_chat_and_settings_and_no_rail() {
    let rt = runtime(AppState::fixture());
    for key in [
        InboxSearchKey::raw().as_str(),
        InboxNewChatKey::raw().as_str(),
        InboxSettingsKey::raw().as_str(),
    ] {
        assert!(rt.presented(key).is_some(), "{key} is a header entry point");
    }
    assert!(
        rt.presented("rail").is_none(),
        "the icon rail is not part of this port"
    );
}

#[test]
fn the_header_gear_opens_settings_like_the_chord() {
    let mut rt = runtime(AppState::fixture());
    click_key(&mut rt, InboxSettingsKey::raw().as_str());
    settle(&mut rt, 30);
    assert!(
        rt.state.settings.open,
        "the gear is the pointer form of Ctrl+,"
    );
}

#[test]
fn a_mention_badge_is_not_the_unread_pill() {
    let mut s = AppState::with_mock(8);
    s.chats[0].unread = 2;
    s.chats[0].mention = true;
    s.chats[0].muted = false;
    let rt = runtime(s);
    let elements = rt.elements();
    assert!(
        elements.iter().any(|e| e.text.as_deref() == Some("@")),
        "the mention badge draws its @"
    );
    let badge = elements
        .iter()
        .find(|e| {
            e.fill.hex() == booplet_rune::theme::mention_fill(true).hex()
                && (e.radius - 5.0).abs() < 0.01
        })
        .expect("the @ sits in a mention-filled squircle");
    assert!(
        booplet_rune::theme::contrast(badge.fill, rune::Color::WHITE) >= 4.5,
        "white @ on the mention fill clears 4.5:1"
    );
}

#[test]
fn inbox_order_is_total_and_stable() {
    let a = chat("a", "A", Network::Sms, 5);
    let b = chat("b", "B", Network::Sms, 5);
    assert_eq!(inbox_order(&a, &b), std::cmp::Ordering::Less);
    assert_eq!(inbox_order(&b, &a), std::cmp::Ordering::Greater);
    assert_eq!(inbox_order(&a, &a), std::cmp::Ordering::Equal);
}

// ---------------------------------------------------------------------------
// E — the archive / inbox chords
// ---------------------------------------------------------------------------

struct Live {
    chats: Vec<Chat>,
}

impl Backend for Live {
    fn label(&self) -> &str {
        "live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn can_send(&self) -> bool {
        false
    }
    fn chats(&self) -> Vec<Chat> {
        self.chats.clone()
    }
    fn open_chat(&self, _id: &str) -> Vec<booplet_ui_model::model::Msg> {
        Vec::new()
    }
}

#[test]
fn archive_current_toggles_the_open_chat_and_ctrl_semicolon_switches_space() {
    let mut s = AppState::fixture();
    let mut tx = Tx::default();
    let id = s.selected.clone();
    assert!(shortcuts::apply(&mut s, Action::ArchiveCurrent, &mut tx));
    assert!(
        s.chat(&id).is_some_and(|c| c.archived),
        "Ctrl+E archives the open chat"
    );
    assert!(shortcuts::apply(&mut s, Action::ArchiveCurrent, &mut tx));
    assert!(
        s.chat(&id).is_some_and(|c| !c.archived),
        "the second press moves it back"
    );

    assert!(shortcuts::apply(
        &mut s,
        Action::ToggleArchiveSpace,
        &mut tx
    ));
    assert_eq!(s.filter, InboxFilter::Archived);
    assert!(shortcuts::apply(
        &mut s,
        Action::ToggleArchiveSpace,
        &mut tx
    ));
    assert_eq!(s.filter, InboxFilter::All);
}

#[test]
fn archiving_the_open_chat_on_live_is_refused_with_a_toast() {
    let mut live = Chat::empty("room", "Maya", Network::WhatsApp);
    live.ts = 10;
    let mut s = AppState::with_backend_for_test(Rc::new(Live { chats: vec![live] }), None);
    s.selected = "room".into();
    let mut tx = Tx::default();
    assert!(
        shortcuts::apply(&mut s, Action::ArchiveCurrent, &mut tx),
        "the chord is claimed so it cannot drift to the field"
    );
    assert!(
        s.chat("room").is_some_and(|c| !c.archived),
        "the read-only row cache was not mutated"
    );
    assert!(
        s.toasts
            .iter()
            .any(|t| t.text.contains("Read-only account")),
        "the refusal is loud: {:?}",
        s.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

#[test]
fn ctrl_zero_focuses_the_inbox_list_from_anywhere() {
    let mut rt = runtime(AppState::fixture());
    rt.state.composer.focused = true;
    rt.update(|s, tx| {
        assert!(shortcuts::apply(s, Action::FocusInbox, tx));
    });
    rt.frame(1.0 / 60.0);
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| { e.key.as_deref() == Some(ChatListKey::raw().as_str()) && e.focused }),
        "the list owns the keyboard: ↑/↓ now walk chats"
    );
    assert!(!rt.state.composer.focused, "the composer gave up the caret");
}

#[test]
fn dragging_a_favourite_reorders_the_strip_and_writes_orders() {
    let state = AppState::with_mock(40);
    let before: Vec<String> = favourite_chats(&state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert!(before.len() >= 3, "the fixture pins three chats");
    let mut rt = runtime(state);
    settle(&mut rt, 20);

    let first = rt
        .presented(FavKey::new(&before[0]).as_str())
        .expect("the first favourite is on screen")
        .0;
    let second_before = rt
        .presented(FavKey::new(&before[1]).as_str())
        .expect("the second favourite is on screen")
        .0;
    let last = rt
        .presented(FavKey::new(&before[2]).as_str())
        .expect("the third favourite is on screen")
        .0;
    let (ax, ay) = (first[0] + first[2] / 2.0, first[1] + first[3] / 2.0);
    let (cx, cy) = (last[0] + last[2] / 2.0, last[1] + last[3] / 2.0);
    let selected_before = rt.state.selected.clone();
    rt.pointer_move(ax, ay);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(ax, ay);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(cx, cy);
    rt.frame(1.0 / 60.0);
    settle(&mut rt, 20);
    // The preview: the held chip follows the pointer and the chip it passes
    // has sprung aside, so a drop commits what the eye already sees.
    let dragged = rt
        .presented(FavKey::new(&before[0]).as_str())
        .expect("the held chip")
        .0;
    assert!(
        dragged[0] > first[0] + 40.0,
        "the dragged chip follows the pointer: {first:?} -> {dragged:?}"
    );
    let second_during = rt
        .presented(FavKey::new(&before[1]).as_str())
        .expect("the passed chip")
        .0;
    assert!(
        second_during[0] < second_before[0] - 20.0,
        "the chip it passes springs aside: {second_before:?} -> {second_during:?}"
    );
    rt.pointer_up(cx, cy);
    settle(&mut rt, 12);

    let after: Vec<String> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert_eq!(
        after,
        vec![before[1].clone(), before[2].clone(), before[0].clone()],
        "the dragged favourite lands in the third slot"
    );
    let orders: Vec<Option<f64>> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.favourite_order)
        .collect();
    assert!(
        orders.iter().all(Option::is_some),
        "a first drag with no orders renormalises every visible row: {orders:?}"
    );
    assert!(
        orders.windows(2).all(|pair| pair[0] < pair[1]),
        "the tag orders increase with the strip: {orders:?}"
    );
    assert_eq!(
        rt.state.selected, selected_before,
        "a drag that moved does not also open the chip it was dropped on"
    );
}

#[test]
fn alt_right_on_a_focused_favourite_moves_it_one_slot() {
    let state = AppState::with_mock(40);
    let before: Vec<String> = favourite_chats(&state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    let mut rt = runtime(state);
    settle(&mut rt, 20);
    click_key(&mut rt, FavKey::new(&before[1]).as_str());
    settle(&mut rt, 6);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    settle(&mut rt, 12);
    let after: Vec<String> = favourite_chats(&rt.state)
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert_eq!(
        after,
        vec![before[0].clone(), before[2].clone(), before[1].clone()],
        "Alt+Right moves the focused favourite one slot later"
    );
}
