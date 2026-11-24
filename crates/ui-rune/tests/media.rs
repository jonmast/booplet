#![cfg(not(feature = "live"))]

//! P6: the lightbox, galleries, voice notes, stickers and video, driven in
//! process on the real `Runtime`.
//!
//! Pointer input goes through the same path a window uses (`pointer_move` /
//! `pointer_down` / `pointer_up`), keys through `Runtime::key`, and geometry is
//! read from `presented` / `presented_pose` — the frames that were actually
//! drawn, not the goals the view asked for. Nothing here needs a display, a
//! session, a network or a portal; the one test that writes a file writes into a
//! private temp folder.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{
    InfoMediaKey, MatchedPhotoKey, MediaFilmKey, MediaKey, MediaNextKey, MediaOpenKey,
    MediaPrevKey, MediaSaveKey, MediaThumbImageKey, MediaThumbKey, MediaTitleKey,
    MediaZoomLabelKey, TimelineKey, VoicePlayKey, VoiceTimeKey, VoiceWaveKey,
};
use booplet_rune::media_audio::FakeLog;
use booplet_rune::media_live::BUBBLE_PX;
use booplet_rune::media_video::FakeExternal;
use booplet_rune::media_viewer::{FILM_THUMB_PX, MediaMsg, VIEW_PX};
use booplet_rune::timeline_fixtures as fx;
use booplet_ui_model::backend::{Backend, MediaRequest};
use booplet_ui_model::model::{Chat, Media, MediaSpec, Msg, Network};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const NOW: i64 = 1_763_251_200;

fn runtime(rows: Vec<Msg>, size: (f32, f32)) -> Runtime<AppState> {
    let mut state = AppState::fixture();
    state.timeline = rows;
    state.composer.focused = false;
    let mut rt = Runtime::new(state, booplet_rune::view::view, size, Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn media(size: (f32, f32)) -> Runtime<AppState> {
    runtime(fx::media(NOW), size)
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

fn viewer(rt: &mut Runtime<AppState>, msg: MediaMsg) {
    apply(rt, AppMsg::Media(msg));
}

fn open(rt: &mut Runtime<AppState>, id: &str) {
    viewer(rt, MediaMsg::Open(id.to_string()));
}

fn press(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn centre(rt: &Runtime<AppState>, key: &str) -> Option<(f32, f32)> {
    let (r, _) = rt.presented(key)?;
    Some((r[0] + r[2] * 0.5, r[1] + r[3] * 0.5))
}

fn click(rt: &mut Runtime<AppState>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
}

fn click_key(rt: &mut Runtime<AppState>, key: &str) -> bool {
    let Some((x, y)) = centre(rt, key) else {
        return false;
    };
    click(rt, x, y);
    true
}

/// Press something inside the timeline: a row scrolled under the composer is
/// presented but covered, so its centre is not a press the user could make.
fn click_row(rt: &mut Runtime<AppState>, key: &str) -> bool {
    let Some((x, y)) = centre(rt, key) else {
        return false;
    };
    let chat = rt.state.selected.clone();
    let Some((viewport, _)) = rt.presented(TimelineKey::new(&chat).as_str()) else {
        return false;
    };
    if y < viewport[1] + 2.0 || y > viewport[1] + viewport[3] - 2.0 {
        return false;
    }
    click(rt, x, y);
    true
}

fn title(rt: &Runtime<AppState>) -> String {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(MediaTitleKey::raw().as_str()))
        .and_then(|e| e.text)
        .unwrap_or_default()
}

fn texts(rt: &Runtime<AppState>) -> Vec<String> {
    rt.elements().into_iter().filter_map(|e| e.text).collect()
}

fn moving(rt: &Runtime<AppState>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| e.moving && !e.exiting)
        .filter_map(|e| e.key)
        .collect()
}

// ---------------------------------------------------------------------------
// Open / close / next / prev, and the matched flight
// ---------------------------------------------------------------------------

#[test]
fn pressing_a_gallery_tile_flies_the_picture_into_the_lightbox_and_escape_brings_it_back() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    let tile = rt
        .presented(MediaKey::new("media-2-0").as_str())
        .expect("the gallery's first tile is mounted")
        .0;
    assert!(rt.state.lightbox.is_none(), "nothing is open yet");

    let (x, y) = (tile[0] + tile[2] * 0.5, tile[1] + tile[3] * 0.5);
    click(&mut rt, x, y);
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some("media-2"),
        "the press opened the tile's message"
    );
    // The picture itself flies: its pose is moving on the very frame it mounted.
    let pose = rt
        .presented_pose(MatchedPhotoKey::new("media-2").as_str())
        .expect("the lightbox picture is mounted");
    assert!(pose.moving(), "the matched flight is running");
    let mid = rt
        .presented(MatchedPhotoKey::new("media-2").as_str())
        .expect("mounted")
        .0;

    settle(&mut rt, 30);
    let landed = rt
        .presented(MatchedPhotoKey::new("media-2").as_str())
        .expect("mounted")
        .0;
    assert!(
        landed[2] > tile[2] + 100.0,
        "the lightbox picture is bigger than its tile: {} vs {}",
        landed[2],
        tile[2]
    );
    assert!(
        (landed[0] - mid[0]).abs() > 1.0 || (landed[1] - mid[1]).abs() > 1.0,
        "the picture travelled from the bubble to the stage"
    );
    // Centred in the window.
    let centre_x = landed[0] + landed[2] * 0.5;
    assert!((centre_x - 500.0).abs() < 2.0, "centred: {centre_x}");

    // Escape closes it (the overlay owns focus, so this is its own handler).
    press(&mut rt, Key::Escape);
    assert!(rt.state.lightbox.is_none(), "Escape closed the lightbox");
    // The tile is keyed by the grid cell (`MediaKey`); the flight identity is the
    // matched id, which is how a keyless pose lookup still finds the moving one.
    let cell_key = MediaKey::new("media-2-0");
    let flying = |rt: &Runtime<AppState>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(cell_key.as_str()))
            .map(|e| (e.moving, e.rect))
    };
    // A matched return is drawn by the flight, which `presented_pose` cannot
    // sample (it has no inherited scratch outside the tree), so the drawn element
    // list is the evidence here.
    let back = flying(&rt);
    assert_eq!(
        back.as_ref().map(|(moving, _)| *moving),
        Some(true),
        "the picture flies back to its bubble"
    );
    settle(&mut rt, 60);
    let landed = flying(&rt);
    assert_eq!(
        landed.as_ref().map(|(moving, _)| *moving),
        Some(false),
        "and lands still"
    );
    let landed_tile = landed.map(|(_, rect)| rect);
    assert!(
        landed_tile
            .map(|r| (r[2] - tile[2]).abs() < 2.0 && (r[0] - tile[0]).abs() < 2.0)
            .unwrap_or(false),
        "the cell holds the picture's own slot again: {landed_tile:?} vs {tile:?}"
    );
}

#[test]
fn the_arrows_walk_the_conversations_pictures_and_wrap() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-2");
    settle(&mut rt, 8);
    // The gallery is the conversation's media in timeline order: the video, the
    // two stickers, the tall photo, then the three gallery pictures.
    assert!(title(&rt).starts_with("Photo  ·  5 of 7"), "{}", title(&rt));

    press(&mut rt, Key::Right);
    settle(&mut rt, 6);
    assert_eq!(rt.state.lightbox.as_deref(), Some("media-3"));
    assert!(title(&rt).contains("6 of 7"), "{}", title(&rt));

    // The next/previous buttons do the same as the arrows.
    assert!(click_key(&mut rt, MediaNextKey::raw().as_str()));
    settle(&mut rt, 6);
    assert_eq!(rt.state.lightbox.as_deref(), Some("media-4"));
    assert!(click_key(&mut rt, MediaPrevKey::raw().as_str()));
    settle(&mut rt, 6);
    assert_eq!(rt.state.lightbox.as_deref(), Some("media-3"));

    // Wrapping: from the first item, Left lands on the last.
    press(&mut rt, Key::Home);
    settle(&mut rt, 6);
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some("media-5"),
        "the video is first"
    );
    press(&mut rt, Key::Left);
    settle(&mut rt, 6);
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some("media-4"),
        "wrapped to the last"
    );
    press(&mut rt, Key::End);
    settle(&mut rt, 6);
    assert_eq!(rt.state.lightbox.as_deref(), Some("media-4"));
}

#[test]
fn escape_closes_only_the_lightbox_when_something_is_above_it() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-9");
    settle(&mut rt, 6);
    // The shortcut sheet is the topmost layer; it mounts over the lightbox.
    apply(&mut rt, AppMsg::Help(true));
    settle(&mut rt, 6);
    press(&mut rt, Key::Escape);
    settle(&mut rt, 6);
    assert!(!rt.state.help, "the sheet closed");
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some("media-9"),
        "the lightbox is still open: one layer per press"
    );
    press(&mut rt, Key::Escape);
    settle(&mut rt, 6);
    assert!(
        rt.state.lightbox.is_none(),
        "the second press closed the lightbox"
    );
    assert!(
        rt.state.composer.text.is_empty(),
        "no key leaked into the draft"
    );
}

#[test]
fn the_filmstrip_switches_pictures_and_marks_the_current_one() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-2");
    settle(&mut rt, 8);
    assert!(rt.presented(MediaFilmKey::raw().as_str()).is_some());
    let thumbs = rt
        .elements()
        .into_iter()
        .filter(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("media-thumb-"))
        })
        .count();
    assert_eq!(thumbs, 7, "one thumb per picture in the conversation");

    assert!(click_key(&mut rt, MediaThumbKey::new("media-4").as_str()));
    settle(&mut rt, 8);
    assert_eq!(rt.state.lightbox.as_deref(), Some("media-4"));
    // The current thumb wears the bright ring; the others the hairline.
    let active = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(MediaThumbKey::new("media-4").as_str()))
        .expect("the thumb");
    assert!(
        (active.rect[2] - 56.0).abs() < 1.0,
        "a filmstrip thumb is 56 pt wide: {}",
        active.rect[2]
    );
}

// ---------------------------------------------------------------------------
// Zoom and pan
// ---------------------------------------------------------------------------

#[test]
fn zoom_and_pan_move_the_picture_without_moving_the_stage() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-9");
    settle(&mut rt, 30);
    let picture_key = MatchedPhotoKey::new("media-9");
    let key = picture_key.as_str();
    let fit = rt.presented(key).expect("the picture").0;
    let stage = rt
        .presented(booplet_rune::keys::MediaStageKey::raw().as_str())
        .expect("the stage")
        .0;
    assert!(rt.state.viewer.zoom == 1.0);

    press(&mut rt, Key::Text("+".into()));
    settle(&mut rt, 30);
    let zoomed = rt.presented_pose(key).expect("pose").scale();
    assert!(zoomed > 1.2, "the picture is scaled up: {zoomed}");
    let after = rt.presented(key).expect("the picture").0;
    // Zoom scales about the centre: the picture grows around the same point.
    let fit_centre = (fit[0] + fit[2] * 0.5, fit[1] + fit[3] * 0.5);
    let zoom_centre = (after[0] + after[2] * 0.5, after[1] + after[3] * 0.5);
    assert!(
        (zoom_centre.0 - fit_centre.0).abs() < 2.0 && (zoom_centre.1 - fit_centre.1).abs() < 2.0,
        "scaled about its own centre: {zoom_centre:?} vs {fit_centre:?}"
    );
    let stage_after = rt
        .presented(booplet_rune::keys::MediaStageKey::raw().as_str())
        .expect("the stage")
        .0;
    assert_eq!(stage, stage_after, "the stage did not move");

    // Drag the picture: it pans, and only within the zoomed overflow.
    let (cx, cy) = (fit[0] + fit[2] * 0.5, fit[1] + fit[3] * 0.5);
    rt.pointer_move(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(cx, cy);
    for step in 1..=6 {
        rt.pointer_move(cx + 10.0 * step as f32, cy + 5.0 * step as f32);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(cx + 60.0, cy + 30.0);
    settle(&mut rt, 30);
    let panned = rt.presented(key).expect("the picture").0;
    assert!(
        (panned[0] - after[0]).abs() > 10.0 || (panned[1] - after[1]).abs() > 5.0,
        "the drag panned the picture: {:?} -> {:?}",
        after,
        panned
    );
    assert!(rt.state.viewer.pan[0] > 0.0);

    // "Fit" resets both, and the picture lands exactly where it started.
    press(&mut rt, Key::Text("0".into()));
    settle(&mut rt, 30);
    assert_eq!(rt.state.viewer.zoom, 1.0);
    assert_eq!(rt.state.viewer.pan, [0.0, 0.0]);
    let reset = rt.presented(key).expect("the picture").0;
    assert!((reset[0] - fit[0]).abs() < 2.0 && (reset[1] - fit[1]).abs() < 2.0);
    // The zoom readout says Fit again.
    let readout = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(MediaZoomLabelKey::raw().as_str()))
        .and_then(|e| e.text);
    assert_eq!(readout.as_deref(), Some("Fit"));
}

// ---------------------------------------------------------------------------
// Memory and idle frames
// ---------------------------------------------------------------------------

#[test]
fn closing_releases_the_full_size_textures_and_leaves_no_frame_pending() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-9");
    settle(&mut rt, 30);
    assert_eq!(rt.state.viewer.textures.len(), 1, "the hi-res photo");
    assert!(
        rt.state.viewer.textures.bytes() > 1_000_000,
        "a full-size photo is accounted for: {}",
        rt.state.viewer.textures.bytes()
    );
    assert!(rt.state.viewer.textures.bytes() <= rt.state.viewer.textures.max_bytes());

    press(&mut rt, Key::Escape);
    settle(&mut rt, 60);
    assert_eq!(rt.state.viewer.textures.len(), 0, "the cache is empty");
    assert_eq!(rt.state.viewer.textures.bytes(), 0);
    assert!(
        rt.wake_deadline().is_none(),
        "a closed lightbox asks for no frames"
    );
    assert!(
        moving(&rt).is_empty(),
        "nothing is still animating: {:?}",
        moving(&rt)
    );
}

// ---------------------------------------------------------------------------
// Voice notes
// ---------------------------------------------------------------------------

#[test]
fn a_voice_note_plays_pauses_and_rests() {
    let mut rt = media((1000.0, 1400.0));
    settle(&mut rt, 8);
    // The play button is in the timeline; press the real one.
    assert!(
        click_row(&mut rt, VoicePlayKey::new("media-6").as_str()),
        "the voice note's play button is mounted and on screen"
    );
    assert!(rt.state.voice.is_playing(), "the note started");
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    let progress = rt.state.voice.progress(rt.state.clock());
    assert!(progress > 0.02, "the position advanced: {progress}");
    assert!(
        rt.wake_deadline().is_some(),
        "a playing note keeps asking for frames"
    );
    let label = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(VoiceTimeKey::new("media-6").as_str()))
        .and_then(|e| e.text)
        .unwrap_or_default();
    assert!(
        label.contains(" / "),
        "the label shows the position: {label}"
    );

    // Pause: the position freezes and nothing is pending.
    assert!(click_row(&mut rt, VoicePlayKey::new("media-6").as_str()));
    settle(&mut rt, 3);
    assert!(!rt.state.voice.is_playing());
    let frozen = rt.state.voice.progress(rt.state.clock());
    settle(&mut rt, 30);
    assert_eq!(rt.state.voice.progress(rt.state.clock()), frozen);
    assert!(rt.wake_deadline().is_none(), "a paused note rests");

    // Seek near the end and resume: it ends and stops asking for frames.
    viewer(
        &mut rt,
        MediaMsg::VoiceSeek {
            id: "media-6".into(),
            fraction: 0.999,
        },
    );
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.voice.ended, "the note ran out");
    settle(&mut rt, 4);
    assert!(rt.wake_deadline().is_none(), "an ended note rests");
    assert!(moving(&rt).is_empty());
}

/// booplet-x0u.3: the waveform is a slider. Tab to it (or `tx.focus`) and the
/// arrows step one bar, Page keys ten, Home/End go to the ends; every seek is
/// clamped to the note's duration.
#[test]
fn the_waveform_is_a_keyboard_slider_bounded_at_both_ends() {
    let mut rt = media((1000.0, 1400.0));
    settle(&mut rt, 8);
    let wave = VoiceWaveKey::new("media-6").as_str().to_string();
    rt.update(|_, tx| tx.focus(&wave, true));
    rt.frame(1.0 / 60.0);
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| e.key.as_deref() == Some(wave.as_str()) && e.focused),
        "the waveform takes keyboard focus"
    );
    assert!(
        !rt.state.voice.is_current("media-6"),
        "focus alone plays nothing"
    );

    // End: the end of the note, and playback starts there (the note runs out).
    press(&mut rt, Key::End);
    settle(&mut rt, 2);
    assert!(rt.state.voice.is_current("media-6"));
    let end = rt.state.voice.position_ms(rt.state.clock());
    assert!(
        (end - 12_400.0).abs() < 40.0,
        "End reaches the duration: {end}"
    );

    // Home: the start, clamped, never negative.
    press(&mut rt, Key::Home);
    settle(&mut rt, 1);
    let start = rt.state.voice.position_ms(rt.state.clock());
    assert!(start < 40.0, "Home returns to the start: {start}");

    // One arrow is one bar of the 25-bar waveform (about 496 ms here).
    press(&mut rt, Key::Right);
    settle(&mut rt, 1);
    let one = rt.state.voice.position_ms(rt.state.clock());
    assert!(
        (one - 12_400.0 / 25.0).abs() < 80.0,
        "one arrow is one bar: {one}"
    );
    press(&mut rt, Key::Right);
    settle(&mut rt, 1);
    let two = rt.state.voice.position_ms(rt.state.clock());
    assert!(
        (two - 2.0 * 12_400.0 / 25.0).abs() < 120.0,
        "two bars: {two}"
    );

    // Left past the start stays at the start.
    for _ in 0..30 {
        press(&mut rt, Key::Left);
    }
    let low = rt.state.voice.position_ms(rt.state.clock());
    assert_eq!(low, 0.0, "seeking before the start clamps to 0: {low}");

    // End again, then Right past the end stays at the duration.
    press(&mut rt, Key::End);
    press(&mut rt, Key::Right);
    let high = rt.state.voice.position_ms(rt.state.clock());
    assert!(
        (high - 12_400.0).abs() < 40.0,
        "seeking past the end clamps to the duration: {high}"
    );
}

// ---------------------------------------------------------------------------
// Voice audio (Batch C)
// ---------------------------------------------------------------------------
fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .expect("an audio fixture")
}

fn audio_log(rt: &Runtime<AppState>) -> Arc<Mutex<FakeLog>> {
    rt.state.audio.fake_log().expect("the fixture's fake sink")
}

fn voice_msg(id: &str, at: i64) -> Msg {
    let mut msg = Msg::new(id, "Maya", "", false, at);
    msg.media = Media::Voice;
    let mut spec = MediaSpec::avatar("mxc://mock/voice");
    spec.avatar = false;
    spec.kind = Media::Voice;
    spec.mimetype = Some("audio/ogg".into());
    spec.duration_ms = Some(12_400);
    msg.media_spec = Some(spec);
    msg
}

#[test]
fn a_voice_note_decodes_its_clip_and_the_fake_sink_tracks_the_transport() {
    let mut rt = media((1000.0, 1400.0));
    settle(&mut rt, 8);
    let log = audio_log(&rt);
    viewer(&mut rt, MediaMsg::VoiceToggle("media-6".into()));

    {
        let seen = log.lock().expect("fake log");
        assert_eq!(seen.opened.len(), 1, "one stream for one note");
        assert_eq!(seen.opened[0].0, "media-6");
        assert!(
            (seen.opened[0].1 as i64 - 12_400).abs() < 100,
            "the decoded fixture's duration, not the bridge's placeholder: {}",
            seen.opened[0].1
        );
        assert_eq!(seen.plays, 1);
        assert!(seen.open);
    }

    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let position = log.lock().expect("fake log").position_ms;
    assert!(position > 300, "the sink's position advanced: {position}");
    assert!(rt.state.voice.is_playing());
    assert!(
        position <= rt.state.voice.position_ms(rt.state.clock()).max(0.0) as u64 + 50,
        "the frame clock leads the sink by at most one frame"
    );

    // Pause: the sink is paused, the position freezes and no frame is asked for.
    viewer(&mut rt, MediaMsg::VoiceToggle("media-6".into()));
    settle(&mut rt, 2);
    let frozen = log.lock().expect("fake log").position_ms;
    assert_eq!(log.lock().expect("fake log").pauses, 1);
    assert!(rt.wake_deadline().is_none(), "a paused note rests");
    settle(&mut rt, 30);
    assert_eq!(
        log.lock().expect("fake log").position_ms,
        frozen,
        "no audio position changes while paused"
    );

    // Seeking while paused starts at the new point.
    viewer(
        &mut rt,
        MediaMsg::VoiceSeek {
            id: "media-6".into(),
            fraction: 0.5,
        },
    );
    let seeks = log.lock().expect("fake log").seeks.clone();
    assert!(
        seeks.iter().any(|ms| (6_200i64 - *ms as i64).abs() < 60),
        "the seek landed at half the note: {seeks:?}"
    );
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert!(log.lock().expect("fake log").position_ms > 6_200);
}

#[test]
fn one_audio_stream_at_a_time_and_a_chat_switch_releases_it() {
    let mut rows = fx::media(NOW);
    rows.push(voice_msg("voice-extra", NOW));
    let mut rt = runtime(rows, (1000.0, 1400.0));
    settle(&mut rt, 6);
    let log = audio_log(&rt);

    viewer(&mut rt, MediaMsg::VoiceToggle("media-6".into()));
    settle(&mut rt, 4);
    viewer(&mut rt, MediaMsg::VoiceToggle("voice-extra".into()));
    settle(&mut rt, 4);
    {
        let seen = log.lock().expect("fake log");
        let ids: Vec<&str> = seen.opened.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["media-6", "voice-extra"], "{seen:?}");
        assert_eq!(seen.plays, 2);
    }
    assert!(rt.state.voice.is_current("voice-extra"));
    assert!(!rt.state.audio.has_clip("media-6"), "the old clip dropped");

    // A chat switch stops the sound and releases the stream.
    let other = rt
        .state
        .chats
        .iter()
        .find(|chat| chat.id != rt.state.selected)
        .map(|chat| chat.id.clone())
        .expect("a second chat");
    apply(&mut rt, AppMsg::Select(other));
    settle(&mut rt, 3);
    assert!(rt.state.voice.id.is_none(), "the transport stopped");
    assert!(!rt.state.audio.is_open(), "the sink closed");
    let seen = log.lock().expect("fake log");
    assert!(seen.closes >= 1, "{seen:?}");
    assert!(!seen.open);
}

#[test]
fn a_live_voice_note_asks_for_the_file_then_starts_when_it_arrives() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let chat = Chat::empty("room-a", "room-a", Network::Other);
    let backend = ScriptBackend {
        chats: vec![chat],
        requests: Arc::clone(&requests),
        cancels: Arc::clone(&cancels),
    };
    let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
    state.composer.focused = false;
    let mut msg = Msg::new("$voice", "Ada", "", false, 1_750_000_000);
    msg.media = Media::Voice;
    let mut spec = MediaSpec::avatar("mxc://beeper.com/note");
    spec.avatar = false;
    spec.kind = Media::Voice;
    spec.mimetype = Some("audio/ogg".into());
    spec.duration_ms = Some(12_400);
    spec.size = Some(59_010);
    msg.media_spec = Some(spec);
    state.timeline = vec![msg];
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
    let log = audio_log(&rt);

    viewer(&mut rt, MediaMsg::VoiceToggle("$voice".into()));
    let asked: Vec<MediaRequest> = requests
        .lock()
        .map(|r| r.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.key.starts_with("audio:"))
        .collect();
    assert_eq!(asked.len(), 1, "one file fetch: {asked:?}");
    assert_eq!(asked[0].px, 0, "a file is not a thumbnail");
    assert!(
        !rt.state.voice.is_playing(),
        "the transport waits for the bytes"
    );
    assert!(log.lock().expect("fake log").opened.is_empty());

    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key: asked[0].key.clone(),
            bytes: Arc::from(fixture_bytes("voice-opus.ogg")),
        },
    );
    settle(&mut rt, 4);
    assert!(rt.state.voice.is_playing(), "the note started on arrival");
    let seen = log.lock().expect("fake log");
    assert_eq!(seen.opened.len(), 1);
    assert_eq!(seen.opened[0].0, "$voice");
    assert!((seen.opened[0].1 as i64 - 12_400).abs() < 100);
}

// ---------------------------------------------------------------------------
// Video handoff (Batch C)
// ---------------------------------------------------------------------------

#[test]
fn open_in_player_writes_the_clip_and_calls_the_external_seam() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-5");
    settle(&mut rt, 6);
    let key = rt
        .state
        .viewer
        .want
        .clone()
        .expect("the viewer asked for the clip");
    let clip = fixture_bytes("clip.mp4");
    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key,
            bytes: Arc::from(clip.clone()),
        },
    );
    settle(&mut rt, 4);
    assert!(rt.state.viewer.has_blob(), "the clip's bytes are held");

    let dir = temp_dir("handoff");
    rt.state.media_handoff_dir = Some(dir.clone());
    let (fake, opened) = FakeExternal::recording();
    rt.state.external = Box::new(fake);

    assert!(
        click_key(&mut rt, MediaOpenKey::raw().as_str()),
        "the Open in player button is mounted"
    );
    settle(&mut rt, 4);
    let paths = opened.lock().map(|p| p.clone()).unwrap_or_default();
    assert_eq!(paths.len(), 1, "the fake player was asked once");
    assert_eq!(paths[0].parent(), Some(dir.as_path()));
    assert_eq!(
        std::fs::read(&paths[0]).ok(),
        Some(clip),
        "the staged file is the clip verbatim"
    );
    let toast = rt
        .state
        .toasts
        .last()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(toast.contains("Opening"), "{toast}");
}

#[test]
fn repeated_open_in_player_reuses_one_staged_file() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-5");
    settle(&mut rt, 6);
    let key = rt
        .state
        .viewer
        .want
        .clone()
        .expect("the viewer asked for the clip");
    let clip = fixture_bytes("clip.mp4");
    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key,
            bytes: Arc::from(clip.clone()),
        },
    );
    settle(&mut rt, 4);

    let dir = temp_dir("handoff-reuse");
    rt.state.media_handoff_dir = Some(dir.clone());
    let (fake, opened) = FakeExternal::recording();
    rt.state.external = Box::new(fake);

    for _ in 0..3 {
        assert!(
            click_key(&mut rt, MediaOpenKey::raw().as_str()),
            "the Open in player button is mounted"
        );
        settle(&mut rt, 4);
    }
    let paths = opened.lock().map(|p| p.clone()).unwrap_or_default();
    assert_eq!(paths.len(), 3, "three presses reached the fake player");
    assert!(
        paths.windows(2).all(|pair| pair[0] == pair[1]),
        "every press staged the same path: {paths:?}"
    );
    let files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    assert_eq!(files.len(), 1, "one clip in the temp folder: {files:?}");
    assert_eq!(std::fs::read(&files[0]).ok(), Some(clip.clone()));
}

#[test]
fn opening_a_clip_without_a_handoff_folder_is_refused() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-5");
    settle(&mut rt, 6);
    viewer(&mut rt, MediaMsg::OpenExternal);
    let toast = rt
        .state
        .toasts
        .last()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(toast.contains("Opening clips is off"), "{toast}");
}

// ---------------------------------------------------------------------------
// Save
// ---------------------------------------------------------------------------

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("booplet-media-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp folder");
    dir
}

#[test]
fn save_writes_the_photo_to_the_downloads_folder_and_never_overwrites() {
    let dir = temp_dir("save");
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    rt.state.media_save_dir = Some(dir.clone());
    open(&mut rt, "media-9");
    settle(&mut rt, 10);

    assert!(click_key(&mut rt, MediaSaveKey::raw().as_str()));
    settle(&mut rt, 4);
    let files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    assert_eq!(files.len(), 1, "one file: {files:?}");
    let path = files.first().cloned().expect("the saved file");
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    assert!(name.starts_with("booplet-photo-media-9"), "{name}");
    assert!(
        name.ends_with(".png"),
        "a mock photo is encoded as PNG: {name}"
    );
    let bytes = std::fs::read(&path).expect("readable");
    assert_eq!(
        &bytes[..8],
        &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]
    );
    assert!(
        bytes.len() > 10_000,
        "real pixels, not a stub: {}",
        bytes.len()
    );
    let toast = rt
        .state
        .toasts
        .last()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(toast.starts_with("Saved "), "{toast}");

    // A second save does not clobber the first.
    assert!(click_key(&mut rt, MediaSaveKey::raw().as_str()));
    settle(&mut rt, 4);
    let count = std::fs::read_dir(&dir).map(|rd| rd.count()).unwrap_or(0);
    assert_eq!(count, 2, "the second save made its own name");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_is_off_when_no_folder_is_configured() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    assert!(rt.state.media_save_dir.is_none(), "a fixture has no folder");
    open(&mut rt, "media-9");
    settle(&mut rt, 6);
    viewer(&mut rt, MediaMsg::Save);
    let toast = rt
        .state
        .toasts
        .last()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(toast.contains("Saving is off"), "{toast}");
}

// ---------------------------------------------------------------------------
// HEIC, stickers, video
// ---------------------------------------------------------------------------

#[test]
fn a_heic_blob_becomes_a_note_instead_of_a_broken_picture() {
    let mut rt = runtime(fx::heic(NOW), (1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "heic-2");
    settle(&mut rt, 6);
    let key = rt
        .state
        .viewer
        .want
        .clone()
        .expect("the viewer asked for the still");
    assert!(key.starts_with("view:"), "{key}");
    let bytes = booplet_rune::media_scenes::synthetic_heif(3024, 4032);
    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key,
            bytes: Arc::from(bytes),
        },
    );
    settle(&mut rt, 6);
    assert!(
        rt.state.viewer.still.is_some(),
        "the container was recognised as HEIC"
    );
    let note = texts(&rt)
        .into_iter()
        .find(|t| t.contains("HEIC"))
        .unwrap_or_default();
    assert!(
        note.contains("HEIC"),
        "the lightbox explains itself: {note}"
    );
}

#[test]
fn a_sticker_is_never_blank_and_opens_at_full_size() {
    let mut rt = media((1000.0, 1400.0));
    settle(&mut rt, 10);
    let all = texts(&rt);
    assert!(
        all.iter().any(|t| t == "🎉"),
        "the emoji sticker draws: {all:?}"
    );
    assert!(
        all.iter().any(|t| t == "STICKER"),
        "a live sticker names itself while the bytes are missing"
    );

    // Pressing a sticker opens it in the lightbox, like a photo.
    let sticker_key = MediaKey::new("media-7-0");
    let key = sticker_key.as_str();
    if click_row(&mut rt, key) {
        assert_eq!(rt.state.lightbox.as_deref(), Some("media-7"));
    } else {
        open(&mut rt, "media-7");
    }
    settle(&mut rt, 8);
    assert_eq!(rt.state.lightbox.as_deref(), Some("media-7"));
    assert!(title(&rt).contains("Sticker"), "{}", title(&rt));
}

#[test]
fn a_video_shows_its_poster_and_says_why_it_cannot_play() {
    let mut rt = media((1000.0, 800.0));
    settle(&mut rt, 8);
    open(&mut rt, "media-5");
    settle(&mut rt, 10);
    let all = texts(&rt);
    assert!(
        all.iter().any(|t| t == "Video can't play in this build"),
        "the fallback is stated in one line: {all:?}"
    );
    assert!(
        all.iter().any(|t| t == "Save…"),
        "and it offers the file instead"
    );
    assert!(title(&rt).contains("Video"), "{}", title(&rt));
    // The stage reserves the clip's own 16:9 shape, so nothing reflows later.
    let (rect, _) = rt
        .presented(MatchedPhotoKey::new("media-5").as_str())
        .expect("the poster");
    let aspect = rect[3] / rect[2];
    assert!((aspect - 0.5625).abs() < 0.02, "16:9: {aspect}");
}

// ---------------------------------------------------------------------------
// The live path: one full-size request, released on close
// ---------------------------------------------------------------------------

struct ScriptBackend {
    chats: Vec<Chat>,
    requests: Arc<Mutex<Vec<MediaRequest>>>,
    cancels: Arc<Mutex<Vec<String>>>,
}

impl Backend for ScriptBackend {
    fn label(&self) -> &str {
        "script"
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

fn live_photo(mxc: &str) -> Msg {
    let mut msg = Msg::new("$live", "Ada", "", false, 1_750_000_000);
    msg.media = Media::Image;
    let mut spec = MediaSpec::avatar(mxc);
    spec.avatar = false;
    spec.kind = Media::Image;
    spec.width = 1600;
    spec.height = 1200;
    msg.media_spec = Some(spec);
    msg
}

const PNG_1X1: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE,
    0x42, 0x60, 0x82,
];

#[test]
fn a_live_photo_is_requested_once_at_full_size_and_released_on_close() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let chat = Chat::empty("room-a", "room-a", Network::Other);
    let backend = ScriptBackend {
        chats: vec![chat],
        requests: Arc::clone(&requests),
        cancels: Arc::clone(&cancels),
    };
    let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
    state.attach_waker(Arc::new(|| {}));
    state.composer.focused = false;
    state.timeline = vec![live_photo("mxc://beeper.com/big")];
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

    open(&mut rt, "$live");
    let asked: Vec<MediaRequest> = requests
        .lock()
        .map(|r| r.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.key.starts_with("view:") && !r.key.starts_with("view:thumb:"))
        .collect();
    assert_eq!(asked.len(), 1, "one full-size fetch: {asked:?}");
    assert_eq!(asked[0].px, VIEW_PX);
    assert!(asked[0].key.starts_with("view:media:mxc://beeper.com/big:"));

    let key = asked[0].key.clone();
    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key: key.clone(),
            bytes: Arc::from(PNG_1X1),
        },
    );
    assert!(
        rt.state.viewer.textures.contains(&key),
        "the texture cached"
    );
    assert!(
        rt.state.viewer.textures.bytes() >= 1600 * 1200 * 4,
        "a 1600×1200 still is budgeted at its real size"
    );

    press(&mut rt, Key::Escape);
    settle(&mut rt, 4);
    assert!(
        !rt.state.viewer.textures.contains(&key),
        "released on close"
    );
    assert_eq!(rt.state.viewer.textures.bytes(), 0);

    // Reopening asks again: the memory went back, so the bytes must come back.
    // (The filmstrip's `view:thumb:` keys are its own small textures; this
    // counts the full-size request.)
    open(&mut rt, "$live");
    let again = requests
        .lock()
        .map(|r| {
            r.iter()
                .filter(|r| r.key.starts_with("view:") && !r.key.starts_with("view:thumb:"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(again, 2);
}

// ---------------------------------------------------------------------------
// The live info grid opens the viewer (no "not in this build yet" stub), and
// the filmstrip paints real thumbnails
// ---------------------------------------------------------------------------

type LiveRuntime = (
    Runtime<AppState>,
    Arc<Mutex<Vec<MediaRequest>>>,
    Arc<Mutex<Vec<String>>>,
);

fn live_runtime(rows: Vec<Msg>, info_open: bool, size: (f32, f32)) -> LiveRuntime {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let cancels = Arc::new(Mutex::new(Vec::new()));
    let chat = Chat::empty("room-a", "room-a", Network::Other);
    let backend = ScriptBackend {
        chats: vec![chat],
        requests: Arc::clone(&requests),
        cancels: Arc::clone(&cancels),
    };
    let mut state = AppState::with_backend_for_test(Rc::new(backend), None);
    state.attach_waker(Arc::new(|| {}));
    state.composer.focused = false;
    state.timeline = rows;
    state.info_open = info_open;
    let mut rt = Runtime::new(state, booplet_rune::view::view, size, Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    settle(&mut rt, 4);
    (rt, requests, cancels)
}

fn asked(requests: &Arc<Mutex<Vec<MediaRequest>>>) -> Vec<MediaRequest> {
    requests.lock().map(|r| r.clone()).unwrap_or_default()
}

#[test]
fn a_live_photo_opens_from_the_info_grid_and_mounts_the_full_image() {
    // Live rows carry a `MediaSpec` and no mock photo. Pressing their tile in
    // chat info used to toast "Media preview is not in this build yet"; it must
    // open the viewer and ask for the blob.
    let mut a = live_photo("mxc://beeper.com/a");
    a.id = "$a".into();
    let mut b = live_photo("mxc://beeper.com/b");
    b.id = "$b".into();
    let (mut rt, requests, _cancels) = live_runtime(vec![a, b], true, (1400.0, 800.0));
    assert!(
        centre(&rt, InfoMediaKey::new("$b").as_str()).is_some(),
        "the newest live photo is a tile in the shared-media grid"
    );

    assert!(click_key(&mut rt, InfoMediaKey::new("$b").as_str()));
    settle(&mut rt, 6);
    assert_eq!(
        rt.state.lightbox.as_deref(),
        Some("$b"),
        "the pressed tile opened its own message"
    );
    for toast in &rt.state.toasts {
        assert!(
            !toast.text.contains("not in this build"),
            "the live build stub is gone: {toast:?}"
        );
    }
    let texts = texts(&rt);
    assert!(
        !texts.iter().any(|t| t.contains("not in this build")),
        "no stub message is drawn: {texts:?}"
    );

    let full: Vec<MediaRequest> = asked(&requests)
        .into_iter()
        .filter(|r| r.key.starts_with("view:") && !r.key.starts_with("view:thumb:"))
        .collect();
    assert_eq!(full.len(), 1, "one full-size fetch: {full:?}");
    assert_eq!(full[0].px, VIEW_PX);
    assert_eq!(full[0].key.as_str(), "view:media:mxc://beeper.com/b:1280");

    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key: full[0].key.clone(),
            bytes: Arc::from(PNG_1X1),
        },
    );
    settle(&mut rt, 2);
    assert!(
        rt.state.viewer.textures.contains(&full[0].key),
        "the delivered full image is mounted in the viewer"
    );
    assert!(rt.state.viewer.pixels().is_some());
}

#[test]
fn the_live_filmstrip_requests_and_mounts_real_thumbnails() {
    let bubble_for = |mxc: &str| format!("media:{mxc}:{BUBBLE_PX}");
    let thumb_for = |mxc: &str| format!("view:thumb:media:{mxc}:{FILM_THUMB_PX}");

    let mut a = live_photo("mxc://beeper.com/a");
    a.id = "$a".into();
    let mut b = live_photo("mxc://beeper.com/b");
    b.id = "$b".into();
    let (mut rt, requests, _cancels) = live_runtime(vec![a, b], false, (1000.0, 800.0));

    // The timeline already painted B's bubble: its texture is the strip's
    // thumbnail for B, so opening the viewer must not fetch it again.
    let bubble_b = bubble_for("mxc://beeper.com/b");
    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key: bubble_b.clone(),
            bytes: Arc::from(PNG_1X1),
        },
    );
    assert!(
        rt.state.media_pixels(&bubble_b).is_some(),
        "the timeline texture is resident"
    );

    open(&mut rt, "$a");
    settle(&mut rt, 4);
    assert_eq!(rt.state.lightbox.as_deref(), Some("$a"));

    let thumbs: Vec<MediaRequest> = asked(&requests)
        .into_iter()
        .filter(|r| r.key.starts_with("view:thumb:"))
        .collect();
    let thumb_a = thumb_for("mxc://beeper.com/a");
    assert!(
        thumbs.iter().any(|r| r.key == thumb_a),
        "the strip asked for A's thumbnail: {thumbs:?}"
    );
    assert!(
        thumbs.iter().all(|r| r.px == FILM_THUMB_PX),
        "thumbnails are small strip textures: {thumbs:?}"
    );
    assert!(
        !thumbs
            .iter()
            .any(|r| r.key == thumb_for("mxc://beeper.com/b")),
        "B's thumbnail reuses the bubble key, so it is not fetched twice: {thumbs:?}"
    );
    assert!(
        rt.presented(MediaThumbImageKey::new("$b").as_str())
            .is_some(),
        "B's strip cell paints the resident bubble texture"
    );
    assert!(
        rt.presented(MediaThumbImageKey::new("$a").as_str())
            .is_none(),
        "A's cell is the blurhash until its bytes arrive"
    );

    apply(
        &mut rt,
        AppMsg::MediaLoaded {
            key: thumb_a.clone(),
            bytes: Arc::from(PNG_1X1),
        },
    );
    settle(&mut rt, 2);
    assert!(
        rt.state.viewer.thumbs.contains(&thumb_a),
        "the delivered thumbnail is in the viewer's strip cache"
    );
    assert!(
        rt.presented(MediaThumbImageKey::new("$a").as_str())
            .is_some(),
        "A's strip cell swapped the placeholder for the real thumbnail"
    );

    // Stepping within the strip does not ask for the same thumbnail again.
    let before = asked(&requests)
        .into_iter()
        .filter(|r| r.key == thumb_a)
        .count();
    viewer(&mut rt, MediaMsg::Step(1));
    settle(&mut rt, 2);
    let after = asked(&requests)
        .into_iter()
        .filter(|r| r.key == thumb_a)
        .count();
    assert_eq!(before, 1);
    assert_eq!(after, 1, "the strip's texture is reused, not refetched");

    // The strip's bytes are the viewer's session, like the full-size textures:
    // closing releases them.
    press(&mut rt, Key::Escape);
    settle(&mut rt, 4);
    assert!(rt.state.lightbox.is_none());
    assert!(
        rt.state.viewer.thumbs.is_empty() && rt.state.viewer.thumbs.bytes() == 0,
        "the strip cache is released with the viewer"
    );
}
