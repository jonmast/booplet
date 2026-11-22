#![cfg(not(feature = "live"))]

//! Batch A: live inbox room avatars.
//!
//! One fetch per visible row, cancelled when the row scrolls away, painted from
//! the shared bounded texture LRU with a fade-in. The scripted backend below is
//! a *live* backend (`is_live`): it reports the room avatar URI the real adapter
//! keeps in its room list and records the requests the UI makes. Nothing here
//! touches a session, a network or a compositor.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::inbox_row::ROW_AVATAR_PT;
use booplet_rune::keys::{ChatAvatarKey, ChatHeaderAvatarKey};
use booplet_rune::media_live::{MAX_INFLIGHT, MEDIA_BYTES, REQUEST_SCALE, avatar_px};
use booplet_rune::view;
use booplet_ui_model::backend::{Backend, MediaRequest};
use booplet_ui_model::model::{Avatar, Chat, MediaSpec, Msg, Network};
use rune::{Env, Runtime};

fn chats(n: usize) -> Vec<Chat> {
    (0..n)
        .map(|i| {
            let mut chat = Chat::empty(format!("room-{i}"), format!("Person {i}"), Network::Sms);
            chat.ts = 1_763_251_200 - i as i64;
            chat.unread = (i % 4) as u32;
            chat
        })
        .collect()
}

fn mxc(id: &str) -> String {
    format!("mxc://beeper.com/{id}")
}

#[derive(Default)]
struct Recorded {
    requests: Vec<MediaRequest>,
    cancels: Vec<String>,
}

struct AvatarBackend {
    chats: Vec<Chat>,
    recorded: Arc<Mutex<Recorded>>,
}

impl Backend for AvatarBackend {
    fn label(&self) -> &str {
        "scripted live"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn chats(&self) -> Vec<Chat> {
        self.chats.clone()
    }

    fn open_chat(&self, _chat_id: &str) -> Vec<Msg> {
        Vec::new()
    }

    fn avatar(&self, chat_id: &str) -> Option<Avatar> {
        self.chats
            .iter()
            .any(|c| c.id == chat_id)
            .then(|| Avatar::plain(mxc(chat_id)))
    }

    fn request_media(&self, request: MediaRequest) {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .requests
            .push(request);
    }

    fn cancel_media(&self, key: &str) {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancels
            .push(key.to_owned());
    }
}

fn backend(count: usize) -> (Rc<AvatarBackend>, Arc<Mutex<Recorded>>) {
    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let backend = Rc::new(AvatarBackend {
        chats: chats(count),
        recorded: Arc::clone(&recorded),
    });
    (backend, recorded)
}

fn runtime(count: usize) -> (Runtime<AppState>, Arc<Mutex<Recorded>>) {
    runtime_at(count, 1000.0, 800.0)
}

fn runtime_at(count: usize, w: f32, h: f32) -> (Runtime<AppState>, Arc<Mutex<Recorded>>) {
    let (backend, recorded) = backend(count);
    let mut state = AppState::with_backend_for_test(backend, None);
    // A decoder is attached exactly as `AppSpec::setup` does in a window; the
    // no-op waker is enough for the in-process texture path.
    state.attach_waker(std::sync::Arc::new(|| {}));
    let mut rt = Runtime::new(state, view::view, (w, h), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    (rt, recorded)
}

fn avatar_key(chat_id: &str) -> String {
    MediaSpec::avatar(mxc(chat_id)).cache_key(avatar_px(ROW_AVATAR_PT, REQUEST_SCALE))
}

fn requests(recorded: &Arc<Mutex<Recorded>>) -> Vec<MediaRequest> {
    recorded
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .requests
        .clone()
}

fn cancels(recorded: &Arc<Mutex<Recorded>>) -> Vec<String> {
    recorded
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cancels
        .clone()
}

fn png_bytes() -> Arc<[u8]> {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/attach-photo.png");
    Arc::from(std::fs::read(path).expect("the fixture PNG"))
}

fn deliver(rt: &mut Runtime<AppState>, key: &str, bytes: Arc<[u8]>) {
    rt.update(|s, tx| {
        s.update(
            AppMsg::MediaLoaded {
                key: key.to_owned(),
                bytes,
            },
            tx,
        )
    });
    rt.frame(1.0 / 60.0);
}

/// Deliver every still-undelivered request, including the batches each
/// delivery opens up. Returns the number delivered by this call.
fn drain(
    rt: &mut Runtime<AppState>,
    recorded: &Arc<Mutex<Recorded>>,
    done: &mut HashSet<String>,
) -> usize {
    let mut delivered = 0;
    loop {
        let next = requests(recorded)
            .into_iter()
            .find(|r| !done.contains(&r.key))
            .map(|r| r.key);
        let Some(key) = next else { break };
        deliver(rt, &key, png_bytes());
        done.insert(key);
        delivered += 1;
        assert!(delivered < 64, "the fetch plan did not settle");
    }
    delivered
}

#[test]
fn every_visible_row_asks_for_its_room_avatar_once() {
    let (mut rt, recorded) = runtime(30);
    let window = rt
        .state
        .inbox_avatar_window()
        .expect("the sidebar reported its window");
    assert!(window.len() > 0);

    // The first plan fills the shared in-flight cap, one request per row.
    let first = requests(&recorded);
    assert_eq!(
        first.len(),
        window.len().min(MAX_INFLIGHT),
        "one fetch per visible row, up to the cap: {:?}",
        first
            .iter()
            .map(|r| (&r.key, &r.spec.mxc))
            .collect::<Vec<_>>()
    );
    let mut keys: Vec<String> = first.iter().map(|r| r.key.clone()).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), first.len(), "no key is requested twice");
    assert!(
        first
            .iter()
            .all(|r| r.spec.avatar && r.key.starts_with("avatar:")),
        "every request is a square avatar fetch at the shared key"
    );
    assert!(
        first.iter().all(|r| r.key == avatar_key_for(&r.spec.mxc)),
        "the key is the one the row will paint"
    );

    // Deliveries open the slots for the rest: each row still asks exactly once.
    let mut done = HashSet::new();
    drain(&mut rt, &recorded, &mut done);
    let all = requests(&recorded);
    let mut distinct: Vec<String> = all.iter().map(|r| r.key.clone()).collect();
    distinct.sort();
    distinct.dedup();
    // The plan covers the visible rows plus one look-ahead viewport on each
    // side (nearest-first). Before the margin existed only `window.len()` rows
    // were ever asked for, so the first scroll into the next screenful waited.
    let height = window.len();
    let lo = window.start.saturating_sub(height);
    let hi = (window.end + height).min(rt.state.chats.len());
    assert_eq!(
        distinct.len(),
        hi - lo,
        "the visible rows and their one-viewport margin (got {})",
        distinct.len()
    );
    assert!(
        (window.start..window.end).all(|i| distinct
            .iter()
            .any(|k| k == &avatar_key(&format!("room-{i}")))),
        "every visible row's URI was fetched"
    );
    assert!(
        (lo..hi).filter(|i| !window.contains(i)).all(|i| distinct
            .iter()
            .any(|k| k == &avatar_key(&format!("room-{i}")))),
        "the margin was fetched too"
    );
}

fn avatar_key_for(mxc: &str) -> String {
    MediaSpec::avatar(mxc).cache_key(avatar_px(ROW_AVATAR_PT, REQUEST_SCALE))
}

#[test]
fn a_row_scrolling_away_cancels_its_fetch() {
    let (backend, recorded) = backend(30);
    let mut state = AppState::with_backend_for_test(backend, None);
    // Deterministic disjoint windows rather than the list's own first frame.
    // Visible rows 0..2 first, then the one-viewport margin (rows 2..4).
    assert!(!state.inbox_media_window(0..2));
    let first: Vec<String> = requests(&recorded).iter().map(|r| r.key.clone()).collect();
    assert_eq!(first.len(), 4, "two visible rows and two in the margin");
    assert_eq!(first[0], avatar_key("room-0"));
    assert_eq!(first[1], avatar_key("room-1"));
    assert_eq!(first[2], avatar_key("room-2"), "margin is nearest-first");
    assert_eq!(first[3], avatar_key("room-3"));

    // Jump to a window whose extended area (18..24) shares nothing with the
    // old one, so every old key is cancelled. Before look-ahead this window
    // showed 0..2 and 20..22 as disjoint; the extended windows are what the
    // planner now cancels against.
    assert!(!state.inbox_media_window(20..22));
    let dropped = cancels(&recorded);
    assert_eq!(
        dropped, first,
        "every key outside the new margin is cancelled"
    );
    let after: Vec<String> = requests(&recorded)
        .iter()
        .skip(first.len())
        .map(|r| r.key.clone())
        .collect();
    assert_eq!(
        after,
        vec![
            avatar_key("room-20"),
            avatar_key("room-21"),
            // The jump moved down the list, so the scroll-direction bias fetches
            // the side being headed toward first: 22,19 then 23,18.
            avatar_key("room-22"),
            avatar_key("room-19"),
            avatar_key("room-23"),
            avatar_key("room-18"),
        ],
        "visible rows first, then the margin nearest-first on each side"
    );
}

#[test]
fn the_avatar_paints_with_a_fade_once_it_arrives() {
    let (mut rt, recorded) = runtime(6);
    let first = requests(&recorded);
    let key = first.first().expect("a request").key.clone();
    deliver(&mut rt, &key, png_bytes());

    let avatar = ChatAvatarKey::new("room-0");
    let fade = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(avatar.as_str()))
        .expect("the fetched room photo mounts over the row");
    assert!(
        fade.revealing || fade.moving || fade.opacity < 1.0,
        "a late texture fades in rather than popping: opacity {}",
        fade.opacity
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let landed = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(avatar.as_str()))
        .expect("the photo stays mounted");
    assert!(!landed.revealing, "the fade lands");
    assert!((landed.opacity - 1.0).abs() < 0.01);
}

#[test]
fn the_chat_header_fetches_its_room_avatar_without_the_sidebar() {
    // booplet-rpl: in the compact layout the inbox rows (and their avatar
    // planner) are unmounted while a chat is open, so the chat header used to
    // stay on gradient initials forever even though the same room's inbox row
    // showed the photo. The header must plan its own copy of that texture.
    let (mut rt, recorded) = runtime_at(6, 400.0, 800.0);
    assert!(
        rt.presented("sidebar").is_none(),
        "compact chat covers the inbox"
    );
    assert!(
        rt.state.inbox_avatar_window().is_none(),
        "no inbox row reported a window"
    );

    let id = "room-4".to_string();
    rt.update(|s, tx| s.update(AppMsg::Select(id.clone()), tx));
    rt.frame(1.0 / 60.0);

    let key = avatar_key(&id);
    assert!(
        requests(&recorded).iter().any(|r| r.key == key),
        "the header planned the room avatar at the row's shared texture key"
    );
    deliver(&mut rt, &key, png_bytes());

    let header = ChatHeaderAvatarKey::new(&id);
    let fade = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(header.as_str()))
        .expect("the header paints the fetched room photo");
    assert!(
        fade.revealing || fade.moving || fade.opacity < 1.0,
        "the header photo fades in like the inbox row's"
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let landed = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(header.as_str()))
        .expect("the header photo stays mounted");
    assert!(!landed.revealing, "the header fade lands");
    assert!((landed.opacity - 1.0).abs() < 0.01);
}

#[test]
fn the_avatar_textures_stay_in_the_shared_byte_budget() {
    let (mut rt, recorded) = runtime(30);
    let mut done = HashSet::new();
    for (start, end) in [(0, 8), (8, 16), (16, 24)] {
        rt.state.inbox_media_window(start..end);
        drain(&mut rt, &recorded, &mut done);
    }
    assert!(
        done.len() > 12,
        "delivered {} textures, more than the old entry bound",
        done.len()
    );
    // The shared cache is bounded by decoded bytes, not by an entry count:
    // many small avatars may stay resident, but never more than MEDIA_BYTES.
    assert!(
        rt.state.media_textures_bytes() <= MEDIA_BYTES,
        "the shared budget bounds avatars too: {} > {}",
        rt.state.media_textures_bytes(),
        MEDIA_BYTES
    );
}
