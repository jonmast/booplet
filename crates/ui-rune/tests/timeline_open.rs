#![cfg(not(feature = "live"))]

//! Opening a chat and loading history must not move what is already drawn.
//!
//! These tests drive the *production* path: a scripted live backend answers a
//! chat request with a page through the event channel, `input::poll` drains it,
//! and the runtime lays out the result. Before the fix a chat's first page grew
//! in from zero height (every row mounted after the empty timeline stack
//! existed, so Rune gave each a growth track from 0) and the viewport started
//! at the top and scrolled down as the content overflowed: the "upward scroll"
//! a chat open showed. Back-pagination and the divider could also replace rows
//! without the virtual list noticing, because its version was the row count.
//!
//! The assertions are about on-screen y positions between frames: once a row
//! has been drawn, loading more content above it (or a height change above the
//! viewport) must leave its y where it was.

use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use booplet_rune::app::AppState;
use booplet_rune::keys::{MessageRowKey, TimelineKey};
use booplet_rune::view::view;
use booplet_ui_model::backend::{Backend, BackendEvent, MediaRequest};
use booplet_ui_model::live_diff::TimelineChange;
use booplet_ui_model::model::{Chat, Media, MediaSpec, Msg, Network, Reaction};
use rune::{Env, Runtime};

const NOW: i64 = 1_763_251_200;

/// A live-looking backend with no rows of its own and no decodes to do.
struct ScriptBackend {
    requested: Arc<Mutex<Vec<String>>>,
}

impl Backend for ScriptBackend {
    fn label(&self) -> &str {
        "script"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn account_name(&self) -> String {
        "Script".into()
    }
    fn chats(&self) -> Vec<Chat> {
        // None at construction: the live adapter starts empty and reports its
        // chats as a `ChatsReset` (which is what asks for the launch chat).
        Vec::new()
    }
    fn open_chat(&self, _: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn request_chat(&self, chat_id: &str) {
        if let Ok(mut out) = self.requested.lock() {
            out.push(chat_id.to_owned());
        }
    }
    fn request_media(&self, _: MediaRequest) {}
}

struct Harness {
    rt: Runtime<AppState>,
    events: Sender<BackendEvent>,
}

fn harness() -> Harness {
    let (events, rx) = channel();
    let requested = Arc::new(Mutex::new(Vec::new()));
    let state = AppState::with_backend_for_test(
        Rc::new(ScriptBackend {
            requested: Arc::clone(&requested),
        }),
        Some(rx),
    );
    let mut rt = Runtime::new(state, view, (900.0, 620.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let chat = |id: &str| {
        let mut chat = Chat::empty(id, id, Network::Other);
        chat.ts = NOW;
        chat
    };
    events
        .send(BackendEvent::ChatsReset(vec![
            chat("room-a"),
            chat("room-b"),
        ]))
        .expect("the harness channel is open");
    frame(&mut rt, 4);
    assert!(
        requested
            .lock()
            .map(|r| r.contains(&"room-a".to_owned()))
            .unwrap_or(false),
        "opening the launch chat asks the live backend for its timeline"
    );
    Harness { rt, events }
}

fn text(id: &str, body: &str, ts: i64) -> Msg {
    Msg::new(id, "Ada", body, false, ts)
}

/// A page whose rows differ in height: short lines, a wrapped paragraph and a
/// reserved-aspect picture. `prefix` keeps two pages' ids apart.
fn page(prefix: &str, count: i64, start: i64) -> Vec<Msg> {
    (0..count)
        .map(|k| {
            let ts = start + k * 600;
            let id = format!("{prefix}-{k}");
            match k % 7 {
                3 => {
                    let mut msg = text(&id, "", ts);
                    msg.media = Media::Image;
                    let mut spec = MediaSpec::avatar(format!("mxc://example.org/{id}"));
                    spec.avatar = false;
                    spec.kind = Media::Image;
                    spec.aspect = 0.55;
                    msg.media_spec = Some(spec);
                    msg
                }
                5 => text(
                    &id,
                    "a longer paragraph that wraps over two or three lines in the \
                     bubble column and so measures taller than a one-line message",
                    ts,
                ),
                _ => text(&id, &format!("message {k}"), ts),
            }
        })
        .collect()
}

fn scroll_viewport(rt: &Runtime<AppState>, chat: &str) -> [f32; 4] {
    rt.presented(TimelineKey::new(chat).as_str())
        .expect("the timeline viewport")
        .0
}

/// Every mounted message row: id -> (top, height).
fn rows(rt: &Runtime<AppState>) -> std::collections::BTreeMap<String, (f32, f32)> {
    rt.elements()
        .into_iter()
        .filter_map(|e| {
            let id = e.key?.strip_prefix("msg-")?.to_owned();
            Some((id, (e.rect[1], e.rect[3])))
        })
        .collect()
}

/// The mounted rows intersecting the viewport, in y order.
fn visible(rt: &Runtime<AppState>, chat: &str) -> Vec<(String, f32, f32)> {
    let view = scroll_viewport(rt, chat);
    let mut out: Vec<(String, f32, f32)> = rows(rt)
        .into_iter()
        .filter(|(_, (y, h))| *y + *h > view[1] + 0.5 && *y < view[1] + view[3] - 0.5)
        .map(|(id, (y, h))| (id, y, h))
        .collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

fn frame(rt: &mut Runtime<AppState>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// Assert the rows visible now keep their y for the next `frames` frames.
///
/// Half a point is the paint grid's slack (a row's own reserved box can land on
/// a subpixel after the offset is rounded); a loading row growing in moves the
/// rows it pushed far more than that.
fn assert_pinned(rt: &mut Runtime<AppState>, chat: &str, frames: usize, context: &str) {
    let baseline: Vec<(String, f32)> = visible(rt, chat)
        .into_iter()
        .map(|(id, y, _)| (id, y))
        .collect();
    assert!(!baseline.is_empty(), "{context}: nothing is visible");
    let top = baseline[0].0.clone();
    for f in 0..frames {
        frame(rt, 1);
        let now = rows(rt);
        assert!(
            now.contains_key(&top),
            "{context}, frame {f}: the top row {top} left the window"
        );
        for (id, y) in &baseline {
            let Some((y_now, _)) = now.get(id) else {
                continue;
            };
            assert!(
                (y_now - y).abs() < 0.5,
                "{context}, frame {f}: row {id} moved from {y} to {y_now}"
            );
        }
    }
}

#[test]
fn a_chat_opens_at_the_newest_row_and_nothing_grows_in() {
    let mut h = harness();
    let chat = "room-a";
    h.events
        .send(BackendEvent::TimelineReset {
            chat_id: chat.into(),
            rows: page("p", 30, NOW - 30 * 600),
        })
        .expect("the harness channel is open");
    // One frame delivers the page and lays it out. It must already show the
    // end: no growth spring, no glide down from the top.
    frame(&mut h.rt, 1);
    let view = scroll_viewport(&h.rt, chat);
    let shown = visible(&h.rt, chat);
    assert!(
        shown.iter().any(|(id, _, _)| id == "p-29"),
        "the newest row is on screen on the first frame: {shown:?}"
    );
    let (last_y, last_h) = rows(&h.rt)["p-29"];
    assert!(
        (last_y + last_h - (view[1] + view[3])).abs() < 1.0,
        "the newest row ends on the viewport's bottom: {} vs {}",
        last_y + last_h,
        view[1] + view[3]
    );
    let offset = h.rt.state.scroll_at.get()[0];
    assert!(
        offset > 100.0,
        "the page is taller than the viewport: {offset}"
    );

    // Every mounted row has its final height on that first frame, including
    // the reserved-aspect picture and the wrapped paragraph.
    let heights: std::collections::BTreeMap<String, f32> = rows(&h.rt)
        .into_iter()
        .map(|(id, (_, h))| (id, h))
        .collect();
    frame(&mut h.rt, 45);
    let after = rows(&h.rt);
    for (id, height) in &heights {
        let Some((_, now)) = after.get(id) else {
            continue;
        };
        assert!(
            (now - height).abs() < 0.05,
            "row {id} grew after it painted: {height} -> {now}"
        );
    }
    assert_pinned(&mut h.rt, chat, 30, "after the first page settled");
}

#[test]
fn older_page_above_the_viewport_holds_the_visible_rows() {
    let mut h = harness();
    let chat = "room-a";
    h.events
        .send(BackendEvent::TimelineReset {
            chat_id: chat.into(),
            rows: page("p", 30, NOW - 30 * 600),
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 30);
    // The page above the viewport belongs to an earlier day and sender, so no
    // visible row's grouping or day divider changes when it lands.
    h.events
        .send(BackendEvent::TimelineChanges {
            chat_id: chat.into(),
            changes: vec![TimelineChange::Insert {
                at: 0,
                rows: page("old", 25, NOW - 200_000),
            }],
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 1);
    assert!(
        h.rt.state.timeline.len() >= 55,
        "the older page was inserted: {}",
        h.rt.state.timeline.len()
    );
    assert_pinned(&mut h.rt, chat, 30, "while the older page grew in above");

    // A late height change above the viewport (a reaction arriving) grows that
    // row, not the reader's.
    let view = scroll_viewport(&h.rt, chat);
    let mounted = rows(&h.rt);
    let above = mounted
        .iter()
        .find(|(_, (y, height))| y + height < view[1])
        .map(|(id, _)| id.clone())
        .expect("a mounted row above the viewport");
    let index =
        h.rt.state
            .timeline
            .iter()
            .position(|m| m.id == above)
            .expect("the row is in the timeline");
    let mut changed = h.rt.state.timeline[index].clone();
    changed.reactions.push(Reaction::new("❤", 2, false));
    h.events
        .send(BackendEvent::TimelineChanges {
            chat_id: chat.into(),
            changes: vec![TimelineChange::Update {
                at: index,
                msg: changed,
            }],
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 1);
    assert!(
        rows(&h.rt)
            .get(&above)
            .is_some_and(|(_, height)| *height > mounted[&above].1),
        "the reaction made the row above taller"
    );
    assert_pinned(&mut h.rt, chat, 30, "while a reaction grew a row above");
}

#[test]
fn reading_up_holds_the_row_under_a_prepended_page() {
    let mut h = harness();
    let chat = "room-a";
    h.events
        .send(BackendEvent::TimelineReset {
            chat_id: chat.into(),
            rows: page("p", 40, NOW - 40 * 600),
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 45);
    // A wheel up takes the viewport off its end (the top row's y is the anchor).
    let view = scroll_viewport(&h.rt, chat);
    let (x, y) = (view[0] + view[2] * 0.5, view[1] + view[3] * 0.5);
    h.rt.pointer_move(x, y);
    frame(&mut h.rt, 1);
    for _ in 0..6 {
        h.rt.wheel(x, y, 120.0);
        frame(&mut h.rt, 1);
    }
    frame(&mut h.rt, 30);
    assert!(
        h.rt.state.scroll_at.get()[0] < h.rt.state.scroll_at.get()[1] - 1.0,
        "the wheel took the viewport off its end: {:?}",
        h.rt.state.scroll_at.get()
    );

    h.events
        .send(BackendEvent::TimelineChanges {
            chat_id: chat.into(),
            changes: vec![TimelineChange::Insert {
                at: 0,
                rows: page("old", 25, NOW - 200_000),
            }],
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 1);
    assert_pinned(
        &mut h.rt,
        chat,
        30,
        "reading up while the older page landed",
    );
}

#[test]
fn a_page_replaced_at_the_same_count_keeps_its_own_rows() {
    let mut h = harness();
    let chat = "room-a";
    h.events
        .send(BackendEvent::TimelineReset {
            chat_id: chat.into(),
            rows: page("p", 20, NOW - 20 * 600),
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 30);
    // The cache-repair path replaces the whole page with one of the same size.
    // The virtual list must see the new keys, not keep the old rows' identities
    // (and with them the old measured heights).
    let repaired: Vec<Msg> = (0..20)
        .map(|k| {
            text(
                &format!("q-{k}"),
                "a repaired page's row, long enough to wrap and measure taller \
                 than the short row that stood at this index before",
                NOW - 20 * 600 + k * 600,
            )
        })
        .collect();
    h.events
        .send(BackendEvent::TimelineChanges {
            chat_id: chat.into(),
            changes: vec![TimelineChange::Replace(repaired)],
        })
        .expect("the harness channel is open");
    frame(&mut h.rt, 5);
    let names: Vec<String> =
        h.rt.elements()
            .into_iter()
            .filter_map(|e| e.key?.strip_prefix("msg-").map(str::to_owned))
            .collect();
    assert!(
        names.iter().any(|id| id.starts_with("q-")),
        "the repaired page's rows are mounted: {names:?}"
    );
    assert!(
        names.iter().all(|id| !id.starts_with("p-")),
        "none of the replaced rows is left mounted: {names:?}"
    );
    assert!(
        h.rt.presented(MessageRowKey::new("q-19").as_str())
            .is_some(),
        "the newest repaired row has its own key"
    );
    let tall = rows(&h.rt)
        .into_iter()
        .find(|(id, _)| id.starts_with("q-"))
        .map(|(_, (_, h))| h);
    assert!(
        tall.is_some_and(|h| h > 60.0),
        "a repaired row uses its own measured height, not the old row's: {tall:?}"
    );
}
