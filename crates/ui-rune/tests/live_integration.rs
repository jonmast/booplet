#![cfg(not(feature = "live"))]

//! P8: the live-media pipeline and the idle-wake contract.
//!
//! The fetch itself (`booplet_ui_model::live_media`) needs a Matrix client,
//! so these tests script the *backend* and prove the UI half end to end:
//!
//! * only the rows the viewport calls visible are planned, newest first, with a
//!   bounded number in flight and one request per cache key;
//! * a blob delivered as [`BackendEvent::Media`] becomes a decoded texture the
//!   bubble can draw (`AppState::bubble_image`), and a failure is remembered;
//! * a row that scrolls out of view (or a chat that is left) cancels its fetch;
//! * a resting live window asks for no frames (the 500 ms poll is gone), and a
//!   queued event is what makes it draw again;
//! * launch opens the chat the last session ended on (`ui-state.json`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use booplet_rune::app::{AppMsg, AppState, load_last_chat_in, save_last_chat_in};
use booplet_rune::media_live::{MAX_INFLIGHT, REQUEST_SCALE, avatar_px, bubble_px};
use booplet_ui_model::backend::{Backend, BackendEvent, MediaRequest};
use booplet_ui_model::model::{Chat, Media, MediaSpec, Msg, Network};
use rune::{Env, Runtime, Tx};

// ---------------------------------------------------------------------------
// A scripted live backend
// ---------------------------------------------------------------------------

struct ScriptBackend {
    chats: Vec<Chat>,
    requests: Arc<Mutex<Vec<MediaRequest>>>,
    cancels: Arc<Mutex<Vec<String>>>,
}

impl ScriptBackend {
    fn new(tx: Arc<Mutex<Vec<MediaRequest>>>, cancels: Arc<Mutex<Vec<String>>>) -> ScriptBackend {
        let chat = |id: &str| {
            let mut chat = Chat::empty(id, id, Network::Other);
            chat.ts = 1_750_000_000;
            chat
        };
        ScriptBackend {
            chats: vec![chat("room-a"), chat("room-b")],
            requests: tx,
            cancels,
        }
    }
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
        self.chats.clone()
    }
    fn open_chat(&self, _: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn request_media(&self, request: MediaRequest) {
        if let Ok(mut out) = self.requests.lock() {
            out.push(request);
        }
    }
    fn cancel_media(&self, key: &str) {
        if let Ok(mut out) = self.cancels.lock() {
            out.push(key.to_owned());
        }
    }
}

fn state_with(
    requests: Arc<Mutex<Vec<MediaRequest>>>,
    cancels: Arc<Mutex<Vec<String>>>,
    events: Option<Receiver<BackendEvent>>,
) -> AppState {
    AppState::with_backend_for_test(Rc::new(ScriptBackend::new(requests, cancels)), events)
}

fn image(id: &str, mxc: &str) -> Msg {
    let mut msg = Msg::new(id, "Ada", "", false, 1_750_000_000);
    msg.media = Media::Image;
    let mut spec = MediaSpec::avatar(mxc);
    spec.avatar = false;
    spec.kind = Media::Image;
    msg.media_spec = Some(spec);
    msg
}

fn text(id: &str) -> Msg {
    Msg::new(id, "Ada", "hello", false, 1_750_000_000)
}

/// A 1×1 transparent PNG: Rune's decoder produces a real mip chain from it.
const PNG_1X1: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE,
    0x42, 0x60, 0x82,
];

// ---------------------------------------------------------------------------
// Planning: visible rows only, bounded, de-duplicated
// ---------------------------------------------------------------------------

#[test]
fn only_visible_rows_are_requested_once_and_within_the_cap() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let mut state = state_with(requests.clone(), cancels, None);
    let chat_id = state.selected.clone();
    assert_eq!(chat_id, "room-a", "launch picks the first row");

    let mut rows: Vec<Msg> = (0..24)
        .map(|i| image(&format!("$i{i}"), &format!("mxc://beeper.com/{i}")))
        .collect();
    rows.insert(5, text("$t5"));
    state.timeline = rows;

    // The viewport reports rows 0..25: one screenful with 24 images.
    state.media_window(0..25, 420.0);
    let first = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(
        first.len(),
        MAX_INFLIGHT,
        "the in-flight cap bounds one window change"
    );
    let px = bubble_px(420.0, REQUEST_SCALE);
    // Bottom-up: the first request is the newest visible row.
    assert_eq!(first[0].key, format!("media:mxc://beeper.com/23:{px}"));
    assert_eq!(first[0].px, px);
    assert!(first[0].spec.mxc.ends_with("/23"));

    // The same window again asks for nothing: every key is in flight.
    state.media_window(0..25, 420.0);
    assert_eq!(
        requests.lock().map(|r| r.len()).unwrap_or(0),
        MAX_INFLIGHT,
        "a redraw must not issue a duplicate request"
    );
}

#[test]
fn a_row_from_the_prefetch_margin_paints_with_zero_placeholder_frames() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (_tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    state.attach_waker(Arc::new(|| {}));
    let rows: Vec<Msg> = (0..40)
        .map(|i| image(&format!("$p{i}"), &format!("mxc://beeper.com/p{i}")))
        .collect();
    state.timeline = rows.clone();

    // Two full-width pictures on screen. The backend is scripted: a request is
    // delivered only when this loop chooses to, and each delivery pumps the
    // next batch, exactly as `AppState::MediaLoaded` does for the live backend.
    let visible = 20..22;
    state.media_window(visible.clone(), 420.0);
    let mut delivered = HashSet::new();
    loop {
        let next = requests
            .lock()
            .map(|r| {
                r.iter()
                    .find(|r| !delivered.contains(&r.key))
                    .map(|r| r.key.clone())
            })
            .unwrap_or(None);
        let Some(key) = next else { break };
        let mut tx = Tx::default();
        state.update(
            AppMsg::MediaLoaded {
                key: key.clone(),
                bytes: Arc::from(PNG_1X1),
            },
            &mut tx,
        );
        delivered.insert(key);
        assert!(delivered.len() < 64, "the fetch plan did not settle");
    }

    // Scroll up by one row, into the nearest ring of the margin the planner
    // looked ahead into (the budget keeps the nearest ring, not the whole
    // screen: that is what bounds resident decoded bytes). The row must
    // already paint its texture on the first frame.
    let before = requests.lock().map(|r| r.len()).unwrap_or(0);
    state.media_window(19..21, 420.0);
    let placeholder_frames = (19..21)
        .filter(|i| state.bubble_image(&rows[*i], 420.0).is_none())
        .count();
    assert_eq!(
        placeholder_frames, 0,
        "a visible row waited for its texture: {} placeholder row-frame(s)",
        placeholder_frames
    );
    let arrived: Vec<String> = requests
        .lock()
        .map(|r| r.iter().skip(before).map(|r| r.key.clone()).collect())
        .unwrap_or_default();
    assert!(
        (19..21).all(|i| !arrived.iter().any(|k| k.contains(&format!("/p{i}:")))),
        "no fetch was issued for the rows that scrolled into view: {arrived:?}"
    );
    assert!(
        delivered.len() > visible.len(),
        "the margin was fetched before it was visible ({} delivered for {} visible)",
        delivered.len(),
        visible.len()
    );
}

#[test]
fn a_row_leaving_the_extended_window_is_cancelled_and_asked_for_again_later() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let mut state = state_with(requests.clone(), cancels.clone(), None);
    // A long enough timeline that two windows do not share a look-ahead margin;
    // with the old visible-only planner this was four rows.
    state.timeline = (0..12)
        .map(|i| image(&format!("$i{i}"), &format!("mxc://beeper.com/{i}")))
        .collect();

    state.media_window(0..2, 420.0);
    // The opening plan fetches only what is on screen; the next plan (the
    // layout has settled, no rows were prepended) arms the look-ahead margin.
    state.media_window(0..2, 420.0);
    let first = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(first.len(), 4, "visible rows 0..2 plus the margin 2..4");

    // Scroll down by more than the margin: rows 0..2 are now outside even the
    // extended window, so their fetches are aborted, not just forgotten.
    state.media_window(8..10, 420.0);
    let dropped = cancels.lock().map(|c| c.clone()).unwrap_or_default();
    for request in &first {
        assert!(
            dropped.contains(&request.key),
            "an off-screen fetch is aborted, not just forgotten: {}",
            request.key
        );
    }
    let second = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert!(
        second.len() - first.len() >= 5,
        "the new window (8,9) and at least the nearest margin (6,7,10) were asked for: {} new",
        second.len() - first.len()
    );

    // Scrolling back asks again (the keys are no longer in flight).
    state.media_window(0..2, 420.0);
    let again = requests.lock().map(|r| r.len()).unwrap_or(0);
    assert_eq!(
        again,
        second.len() + 4,
        "the four rows of the old window and its margin are asked for again"
    );
}

#[test]
fn a_late_bubble_texture_fades_in_over_its_placeholder() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    state.attach_waker(Arc::new(|| {}));
    state.timeline = vec![image("$a", "mxc://beeper.com/a")];
    let mut rt = Runtime::new(
        state,
        booplet_rune::view::view,
        (1000.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key = requests
        .lock()
        .map(|r| r.first().map(|r| r.key.clone()))
        .unwrap_or(None)
        .expect("the bubble's picture was requested");

    let _ = tx.send(BackendEvent::Media {
        key,
        bytes: Arc::from(PNG_1X1),
    });
    rt.frame(2.0 / 60.0);
    let element = booplet_rune::keys::BubbleImageKey::new("$a");
    let fade = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(element.as_str()))
        .expect("the decoded texture mounts inside the bubble");
    assert!(
        fade.revealing || fade.moving || fade.opacity < 1.0,
        "a late bubble texture fades in rather than popping: opacity {}",
        fade.opacity
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let landed = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(element.as_str()))
        .expect("the texture stays mounted");
    assert!(!landed.revealing, "the fade lands");
    assert!((landed.opacity - 1.0).abs() < 0.01);
}

#[test]
fn leaving_the_chat_cancels_its_fetches() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let mut state = state_with(requests.clone(), cancels.clone(), None);
    state.timeline = vec![image("$a", "mxc://beeper.com/a")];
    state.media_window(0..1, 420.0);
    let asked = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(asked.len(), 1);

    let mut tx = Tx::default();
    state.update(AppMsg::Select("room-b".into()), &mut tx);
    let dropped = cancels.lock().map(|c| c.clone()).unwrap_or_default();
    assert!(
        dropped.contains(&asked[0].key),
        "a chat switch aborts the outgoing room's media"
    );
}

// ---------------------------------------------------------------------------
// Delivery: bytes → decoded texture; failure is remembered
// ---------------------------------------------------------------------------

#[test]
fn a_delivered_blob_becomes_a_texture_the_bubble_can_draw() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    // The decoder is what `AppSpec::setup` installs in the binary; a test waker
    // is enough here (decode happens on Rune's image worker either way).
    state.attach_waker(Arc::new(|| {}));

    let mut row = image("$a", "mxc://beeper.com/a");
    row.sender_avatar = Some("mxc://beeper.com/ada".into());
    state.timeline = vec![row.clone()];
    state.media_window(0..1, 420.0);

    let asked = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(asked.len(), 2, "the bubble image and the sender avatar");
    let image_key = asked
        .iter()
        .find(|r| !r.spec.avatar)
        .map(|r| r.key.clone())
        .expect("image request");
    let avatar_key = asked
        .iter()
        .find(|r| r.spec.avatar)
        .map(|r| r.key.clone())
        .expect("avatar request");
    assert_eq!(
        avatar_key,
        format!(
            "avatar:mxc://beeper.com/ada:{}",
            avatar_px(26.0, REQUEST_SCALE)
        )
    );

    // Before the bytes: the bubble paints its reserved placeholder.
    assert!(state.bubble_image(&row, 420.0).is_none());

    send(&tx, image_key.clone());
    send(&tx, avatar_key);
    let mut tx = Tx::default();
    assert!(state.poll(0.1, &mut tx), "a delivered blob is a change");
    let image = state
        .bubble_image(&row, 420.0)
        .expect("the decoded texture is cached under the planned key");
    // The decode ran on Rune's worker; `wait` is the test's join.
    assert_eq!(image.wait(), Ok([1, 1]));
    assert!(!state.media_window(0..1, 420.0));
    assert_eq!(
        requests.lock().map(|r| r.len()).unwrap_or(0),
        2,
        "a cached texture is not fetched again"
    );

    fn send(tx: &Sender<BackendEvent>, key: String) {
        let _ = tx.send(BackendEvent::Media {
            key,
            bytes: Arc::from(PNG_1X1),
        });
    }
}

#[test]
fn a_failed_fetch_is_not_retried_on_every_frame() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    state.attach_waker(Arc::new(|| {}));
    state.timeline = vec![image("$bad", "mxc://beeper.com/bad")];
    state.media_window(0..1, 420.0);
    let asked = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(asked.len(), 1);

    let _ = tx.send(BackendEvent::MediaFailed {
        key: asked[0].key.clone(),
    });
    let mut tx = Tx::default();
    state.poll(0.1, &mut tx);
    // The row scrolls out and back: a failure would repeat on every frame if it
    // were not remembered.
    state.media_window(0..0, 420.0);
    state.media_window(0..1, 420.0);
    assert_eq!(
        requests.lock().map(|r| r.len()).unwrap_or(0),
        1,
        "a failed key is remembered for the open room"
    );
}

#[test]
fn a_sticker_paints_the_texture_the_planner_fetched() {
    // The planner sees the timeline column; the sticker painter sees a 148 pt
    // box. Before the fixed request size those were different keys, so live
    // sticker bytes arrived and nothing ever drew them.
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    state.attach_waker(Arc::new(|| {}));

    let mut sticker = Msg::new("$st", "Ada", "", false, 1_750_000_000);
    sticker.media = Media::Sticker;
    let mut spec = MediaSpec::avatar("mxc://beeper.com/sticker");
    spec.avatar = false;
    spec.kind = Media::Sticker;
    sticker.media_spec = Some(spec);
    state.timeline = vec![sticker.clone()];
    state.media_window(0..1, 820.0);

    let asked = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(asked.len(), 1);
    let _ = tx.send(BackendEvent::Media {
        key: asked[0].key.clone(),
        bytes: Arc::from(PNG_1X1),
    });
    let mut tx = Tx::default();
    assert!(state.poll(0.1, &mut tx));
    let image = state
        .bubble_image(&sticker, booplet_rune::media_sticker::STICKER_BOX + 16.0)
        .expect("the sticker's 148 pt box finds the 720 px texture");
    assert_eq!(image.wait(), Ok([1, 1]));
}

#[test]
fn the_next_pictures_are_asked_for_when_a_delivery_frees_a_slot() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    state.attach_waker(Arc::new(|| {}));
    state.timeline = (0..12)
        .map(|i| image(&format!("$i{i}"), &format!("mxc://beeper.com/{i}")))
        .collect();
    state.media_window(0..12, 420.0);
    let first = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(first.len(), MAX_INFLIGHT, "the cap holds the first batch");

    let _ = tx.send(BackendEvent::Media {
        key: first[0].key.clone(),
        bytes: Arc::from(PNG_1X1),
    });
    let mut tx = Tx::default();
    state.poll(0.1, &mut tx);
    let after = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(
        after.len(),
        MAX_INFLIGHT + 1,
        "a delivery makes room for the next picture without a scroll"
    );
    assert!(
        !first.iter().any(|r| r.key == after[after.len() - 1].key),
        "and it is one that had not been asked for"
    );
}

#[test]
fn voice_notes_and_files_are_not_downloaded_to_draw_a_card() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let mut state = state_with(requests.clone(), cancels, None);
    let mut voice = Msg::new("$v", "Ada", "", false, 1_750_000_000);
    voice.media = Media::Voice;
    let mut voice_spec = MediaSpec::avatar("mxc://beeper.com/voice");
    voice_spec.avatar = false;
    voice_spec.kind = Media::Voice;
    voice.media_spec = Some(voice_spec);
    let mut file = Msg::new("$f", "Ada", "lease.pdf", false, 1_750_000_000);
    file.media = Media::File;
    let mut file_spec = MediaSpec::avatar("mxc://beeper.com/file");
    file_spec.avatar = false;
    file_spec.kind = Media::File;
    file.media_spec = Some(file_spec);
    state.timeline = vec![voice, file];
    state.media_window(0..2, 420.0);
    assert!(
        requests.lock().map(|r| r.is_empty()).unwrap_or(false),
        "the transport and the file card need no bytes to draw"
    );
}

#[test]
fn a_heic_without_a_decoder_keeps_its_labelled_box_and_stops_asking() {
    const TINY_HEIC: &[u8] = include_bytes!("fixtures/tiny.heic");
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests.clone(), cancels, Some(rx));
    state.attach_waker(Arc::new(|| {}));
    let mut row = image("$heic", "mxc://beeper.com/heic");
    if let Some(spec) = &mut row.media_spec {
        spec.mimetype = Some("image/heic".into());
    }
    state.timeline = vec![row.clone()];
    state.media_window(0..1, 420.0);
    let asked = requests.lock().map(|r| r.clone()).unwrap_or_default();
    assert_eq!(asked.len(), 1);

    let _ = tx.send(BackendEvent::Media {
        key: asked[0].key.clone(),
        bytes: Arc::from(TINY_HEIC),
    });
    let mut tx = Tx::default();
    state.poll(0.1, &mut tx);
    if cfg!(feature = "heic") {
        let image = state
            .bubble_image(&row, 420.0)
            .expect("with libheif the bubble gets RGBA pixels");
        assert_eq!(image.wait(), Ok([24, 16]), "the fixture's own size");
    } else {
        assert!(
            state.bubble_image(&row, 420.0).is_none(),
            "no decoder: the reserved box (with its HEIC chip) stays"
        );
        // Re-planning the same window must not ask again.
        state.media_window(0..1, 420.0);
        assert_eq!(
            requests.lock().map(|r| r.len()).unwrap_or(0),
            1,
            "an undrawable HEIC is not retried"
        );
    }
}

// ---------------------------------------------------------------------------
// The idle contract: events wake the poll, nothing else does
// ---------------------------------------------------------------------------

#[test]
fn a_resting_live_window_asks_for_no_frames() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let mut state = state_with(requests, cancels, Some(rx));
    state.composer.focused = false;
    let mut rt = Runtime::new(
        state,
        booplet_rune::view::view,
        (1000.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.poll = Some(booplet_rune::input::poll);
    // Boot and settle: the initial layout and composer focus.
    for i in 0..8 {
        rt.frame(f64::from(i) / 60.0);
    }
    assert!(
        rt.wake_deadline().is_none(),
        "a live window with nothing queued must schedule no poll (this was a 500 ms timer)"
    );

    // A queued event is drained by the next poll and changes the state; the
    // backend's wake handle (`AppState::attach_waker` → `Backend::set_waker`)
    // is what asks for that poll — `Events::send` wakes it (ui-model test).
    let _ = tx.send(BackendEvent::Notice("sync warning".into()));
    let before = rt.state.toasts.len();
    rt.frame(0.2);
    assert_eq!(
        rt.state.toasts.len(),
        before + 1,
        "the poll drained the event"
    );
}

// ---------------------------------------------------------------------------
// Launch into the last opened chat
// ---------------------------------------------------------------------------

fn temp_state(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("booplet-ui-state-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("ui-state.json")
}

#[test]
fn launch_opens_the_chat_the_last_session_ended_on() {
    let path = temp_state("launch");
    // First session: the app opens the first row, the user picks the third.
    let mut state = AppState::with_mock_and_store(6, path.clone());
    let ids: Vec<String> = state.chats.iter().map(|c| c.id.clone()).collect();
    assert_eq!(state.selected, ids[0], "first run opens the first row");
    let mut tx = Tx::default();
    state.update(AppMsg::Select(ids[2].clone()), &mut tx);
    assert_eq!(state.selected, ids[2]);
    assert_eq!(
        load_last_chat_in(&path).as_deref(),
        Some(ids[2].as_str()),
        "the switch is persisted"
    );

    // Second session, same store: the third row is open again.
    let restarted = AppState::with_mock_and_store(6, path.clone());
    assert_eq!(
        restarted.selected, ids[2],
        "a launch opens the last chat, not the pinned one"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(&path));
}

// ---------------------------------------------------------------------------
// Reactions are a write: a live account does not offer them (booplet-0ud)
// ---------------------------------------------------------------------------

#[test]
fn a_live_account_offers_no_reaction_controls() {
    use booplet_ui_model::model::Reaction;

    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let mut state = state_with(requests, cancels, None);
    assert!(!state.can_react(), "a live account is reaction-read-only");

    let mut msg = text("$r1");
    msg.reactions = vec![Reaction::new("👍", 2, false)];
    state.timeline = vec![msg];
    state.menus.message = Some("$r1".into());

    // The fallback explains the actual rule: this build *does* send text, so
    // "read-only account" was misleading.
    let mut tx = Tx::default();
    state.update(
        AppMsg::React {
            chat_id: state.selected.clone(),
            msg_id: "$r1".into(),
            emoji: "👍".into(),
        },
        &mut tx,
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.text.contains("text and replies only")),
        "the refusal names the allowed writes: {:?}",
        state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
    assert!(
        !state
            .toasts
            .iter()
            .any(|t| t.text.contains("Read-only account")),
        "the whole account is not read-only: it sends text"
    );

    let mut rt = Runtime::new(
        state,
        booplet_rune::view::view,
        (1000.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let keys: Vec<String> = rt.elements().into_iter().filter_map(|e| e.key).collect();
    assert!(
        !keys
            .iter()
            .any(|k| k.starts_with("message-menu-item-$r1-quick-")),
        "the context menu must not offer quick reactions: {keys:?}"
    );
    assert!(
        !keys.iter().any(|k| k == "message-menu-item-$r1-react-more"),
        "the context menu must not open a reaction picker: {keys:?}"
    );
    // Reading reactions stays allowed: the pill still renders.
    assert!(
        keys.iter().any(|k| k == "reaction-$r1-👍"),
        "an existing reaction is still shown: {keys:?}"
    );
}

#[test]
fn a_stale_or_missing_last_chat_falls_back_to_the_first_row() {
    let path = temp_state("stale");
    save_last_chat_in(&path, "room-that-was-archived");
    let state = AppState::with_mock_and_store(4, path.clone());
    let expected = state
        .chats
        .first()
        .map(|c| c.id.clone())
        .unwrap_or_default();
    assert_eq!(state.selected, expected, "an unknown id is ignored");

    // Unknown keys already in the file are preserved when Rune writes its own.
    let body = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(body.contains("room-that-was-archived"));
    save_last_chat_in(&path, "room-b");
    let body = std::fs::read_to_string(&path).unwrap_or_default();
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    assert_eq!(parsed["last_chat"], "room-b");
    assert_eq!(parsed["version"], 2, "the shared schema stays v2");
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(&path));
}
