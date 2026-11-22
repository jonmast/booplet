#![cfg(not(feature = "live"))]

//! The bubble's trailing meta: nested on the last line when it fits, its own row
//! when it cannot, and over a captionless picture. These are layout assertions —
//! the decorative side of the same change lives in the scene snapshots.
//!
//! The round trip a reader feels is "one line of text is one line of bubble": a
//! short message must not grow by the clock's row, and the clock must never sit on
//! a glyph. Both are measured from the presented rects, the same geometry Rune
//! paints from.

use booplet_rune::app::{AppState, SIDEBAR_MIN};
use booplet_rune::keys::{
    MatchedPhotoKey, MessageBodyKey, MessageBubbleKey, MetaTimeKey, TicksKey,
};
use booplet_rune::timeline_fixtures as fx;
use booplet_rune::view::view as root_view;
use booplet_ui_model::model::{Msg, Tick};
use rune::{Env, Runtime, TextStyle};

const NOW: i64 = 1_763_251_200;
const BODY_SIZE: f32 = 13.5;
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 8.0;
/// The gap between meta items. The text-to-meta gap is wider (7 points), so this
/// is the lower bound the tests assert.
const META_GAP: f32 = 4.0;

fn runtime(rows: Vec<Msg>, size: (f32, f32)) -> Runtime<AppState> {
    let mut state = AppState::fixture();
    state.timeline = rows;
    state.composer.focused = false;
    let mut rt = Runtime::new(state, root_view, size, Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt
}

fn rect(rt: &Runtime<AppState>, key: &str) -> Option<[f32; 4]> {
    rt.presented(key).map(|(r, _)| r)
}

fn body(rt: &Runtime<AppState>, id: &str) -> [f32; 4] {
    rect(rt, MessageBodyKey::new(id).as_str()).unwrap_or_else(|| panic!("no body for {id}"))
}

fn bubble(rt: &Runtime<AppState>, id: &str) -> [f32; 4] {
    rect(rt, MessageBubbleKey::new(id).as_str()).unwrap_or_else(|| panic!("no bubble for {id}"))
}

fn time(rt: &Runtime<AppState>, id: &str) -> [f32; 4] {
    rect(rt, MetaTimeKey::new(id).as_str()).unwrap_or_else(|| panic!("no clock for {id}"))
}

fn msg(id: &str, body: &str, mine: bool) -> Msg {
    let mut m = Msg::new(id, if mine { "You" } else { "Maya" }, body, mine, NOW - 30);
    m.tick = if mine { Tick::Read } else { Tick::None };
    m
}

fn body_text(rt: &Runtime<AppState>, id: &str) -> String {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(MessageBodyKey::new(id).as_str()))
        .and_then(|e| e.text)
        .unwrap_or_else(|| panic!("no body text for {id}"))
}

fn text_width(text: &str) -> f32 {
    rune::text::measure(text, &[], TextStyle::new(BODY_SIZE, 400.0), None).0
}

/// The bubble budget the wide shell gives a row at `window_w`.
fn text_budget(window_w: f32) -> f32 {
    let max_bubble = (window_w - SIDEBAR_MIN - 120.0).clamp(260.0, 520.0);
    max_bubble - (2.0 * PAD_X + 2.0)
}

fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[0] + b[2] - 0.5
        && b[0] < a[0] + a[2] - 0.5
        && a[1] < b[1] + b[3] - 0.5
        && b[1] < a[1] + a[3] - 0.5
}

/// A word as wide as `target` points that cannot be broken, so where it lands is
/// decided by the wrap alone (no phrase can split it and no space can save it).
fn unbreakable_word(target: f32) -> String {
    let mut word = String::from("antidisestablishmentarianism");
    while text_width(&word) < target {
        word.push('a');
    }
    word
}

#[test]
fn a_short_message_is_one_text_line_plus_padding() {
    let rt = runtime(vec![msg("short-1", "sounds good", false)], (1000.0, 800.0));
    let body = body(&rt, "short-1");
    let bubble = bubble(&rt, "short-1");
    let clock = time(&rt, "short-1");

    // One 16.875-point line and 8 points of padding above and below (plus the
    // incoming bubble's 1-point border). The old separate meta row added a gap
    // and a whole second line: about 50 points.
    assert!(
        bubble[3] <= body[3] + 2.0 * PAD_Y + 4.0,
        "the clock did not add a row: bubble {} vs body {}",
        bubble[3],
        body[3]
    );
    assert!(
        clock[1] + clock[3] <= body[1] + body[3] + 0.5,
        "the clock sits in the last line's band: clock {:?}, body {:?}",
        clock,
        body
    );
    // On a single line the glyphs' extent is exactly the measured advance: the
    // clock starts after them, not on them.
    assert!(
        clock[0] >= body[0] + text_width("sounds good") + META_GAP - 1.0,
        "the clock starts after the text: clock {:?}, text width {}",
        clock,
        text_width("sounds good")
    );
    assert!(
        clock[0] + clock[2] <= bubble[0] + bubble[2] - 8.0,
        "the clock stays inside the bubble's padding"
    );

    // The bubble grew just enough for the clock, not to its cap.
    assert!(
        bubble[2] < body[2] + 70.0 && bubble[2] < 520.0,
        "the bubble is sized to its text and the clock: {}",
        bubble[2]
    );
}

#[test]
fn a_long_last_line_pushes_the_clock_to_its_own_row() {
    // Own rows carry ticks beside the clock, so the meta is wide enough that a
    // nearly full last line cannot host it. The word is sized from the measured
    // text so this does not depend on the font's exact metrics.
    let word = unbreakable_word(text_budget(1000.0) - 30.0);
    let rows = vec![msg(
        "long-1",
        &format!("the last line ends with {word}"),
        true,
    )];
    let rt = runtime(rows, (1000.0, 800.0));

    let body = body(&rt, "long-1");
    let clock = time(&rt, "long-1");
    let bubble = bubble(&rt, "long-1");

    assert!(
        clock[1] >= body[1] + body[3] - 0.5,
        "a full last line moves the clock below it: clock {:?}, body {:?}",
        clock,
        body
    );
    assert!(
        !overlaps(clock, body),
        "the clock never draws over the text: clock {:?}, body {:?}",
        clock,
        body
    );
    assert!(
        bubble[3] >= body[3] + clock[3] + PAD_Y,
        "the row keeps both the text and the clock: bubble {}",
        bubble[3]
    );
    // Still right-aligned to the bubble's trailing padding.
    assert!(
        clock[0] + clock[2] <= bubble[0] + bubble[2] - 8.0
            && clock[0] > bubble[0] + bubble[2] * 0.5,
        "the clock sits at the trailing edge: clock {:?}, bubble {:?}",
        clock,
        bubble
    );
}

#[test]
fn a_captionless_picture_wears_its_clock_in_the_corner() {
    let mut video = fx::media(NOW);
    video.retain(|m| m.id == "media-5");
    let rt = runtime(video, (1000.0, 800.0));
    let photo = rect(&rt, MatchedPhotoKey::new("media-5").as_str()).expect("the video tile");
    let clock = time(&rt, "media-5");
    let bubble = bubble(&rt, "media-5");

    assert!(
        clock[1] >= photo[1] && clock[1] + clock[3] <= photo[1] + photo[3] + 0.5,
        "the clock is inside the picture's frame: clock {:?}, picture {:?}",
        clock,
        photo
    );
    assert!(
        clock[0] + clock[2] <= photo[0] + photo[2] - 4.0,
        "and at its trailing corner"
    );
    assert!(
        bubble[3] < photo[3] + 2.0 * PAD_Y + 4.0,
        "a bare picture does not grow a clock row: bubble {} vs picture {}",
        bubble[3],
        photo[3]
    );

    // A caption turns a picture back into a text-ending bubble: the clock nests
    // beside the caption's last line instead of over the picture.
    let mut caption = fx::media(NOW);
    caption.retain(|m| m.id == "media-1");
    let rt = runtime(caption, (1000.0, 800.0));
    let body = body(&rt, "media-1");
    let clock = time(&rt, "media-1");
    assert!(
        clock[1] < body[1] + body[3],
        "with a caption the clock shares the text's line band"
    );
    assert!(
        clock[0] >= body[0] + body[2] - 0.5,
        "and sits after the caption's box: clock {:?}, body {:?}",
        clock,
        body
    );
}

#[test]
fn the_clock_never_covers_text_in_the_whole_fixture_matrix() {
    let scenes = [
        ("text", fx::text_block(NOW)),
        ("replies", fx::replies(NOW)),
        ("reactions", fx::reactions(NOW)),
        ("links", fx::links(NOW)),
        ("states", fx::states(NOW)),
        ("media", fx::media(NOW)),
    ];
    for (name, rows) in scenes {
        for width in [420.0, 1000.0] {
            let rt = runtime(rows.clone(), (width, 800.0));
            for m in &rows {
                let Some(body) = rect(&rt, MessageBodyKey::new(&m.id).as_str()) else {
                    continue;
                };
                let metas: Vec<[f32; 4]> = [
                    rect(&rt, MetaTimeKey::new(&m.id).as_str()),
                    rect(&rt, TicksKey::new(&m.id).as_str()),
                    rect(&rt, &format!("edited-{}", m.id)),
                    rect(&rt, &format!("tick-{}-{}", m.id, m.tick.stage())),
                ]
                .into_iter()
                .flatten()
                .collect();
                let bubble = bubble(&rt, &m.id);
                // A one-line body's glyphs are exactly its measured advance: the
                // clock must start after them. A wrapped body's last line is
                // narrower than its box, so the drawn layout is the proof there
                // (the dedicated short/long tests pin both cases) — here, the
                // clock must at least share the last line's band or clear the box.
                let line_h = TextStyle::new(BODY_SIZE, 400.0).line_px();
                let single = body[3] <= line_h * 1.6 && !m.body.contains('\n');
                for meta in metas {
                    assert!(
                        (meta[1] < body[1] + body[3]
                            && meta[1] + meta[3] <= body[1] + body[3] + 0.5)
                            || meta[1] >= body[1] + body[3] - 0.5,
                        "{name} @ {width}: meta {meta:?} is neither on the last line \
                         nor below the body {body:?} of {}",
                        m.id
                    );
                    let inline = meta[1] < body[1] + body[3] - 0.5;
                    if single && inline {
                        assert!(
                            meta[0] >= body[0] + text_width(&m.body) + META_GAP - 1.0,
                            "{name} @ {width}: meta {meta:?} covers the one-line body \
                             {body:?} of {}",
                            m.id
                        );
                    }
                    assert!(
                        meta[0] + meta[2] <= bubble[0] + bubble[2] - 7.0,
                        "{name} @ {width}: meta {meta:?} leaves the bubble {bubble:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn copying_a_bubble_copies_its_text_and_nothing_else() {
    let mut rt = runtime(
        vec![msg("copy-1", "the clock is not text", false)],
        (1000.0, 800.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    // The drawn body is the message byte for byte: no invisible spacer was
    // appended to reserve room for the clock.
    let drawn = body_text(&rt, "copy-1");
    assert_eq!(drawn, "the clock is not text");
    assert!(
        !drawn.contains('\u{a0}'),
        "no no-break spacers ride in the body"
    );

    // Selecting the whole line copies the message, never the clock beside it.
    let body = body(&rt, "copy-1");
    let (x0, y0) = (body[0] + 0.5, body[1] + body[3] * 0.5);
    let (x1, y1) = (body[0] + body[2] - 0.5, body[1] + body[3] * 0.5);
    rt.pointer_move(x0, y0);
    rt.pointer_down(x0, y0);
    for k in 1..=4 {
        let t = k as f32 / 4.0;
        rt.pointer_move(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x1, y1);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.selected_text().as_deref(),
        Some("the clock is not text"),
        "the copy is the message, not the message plus its metadata"
    );
}

#[test]
fn a_run_without_a_clock_reserves_no_meta_row() {
    // Three messages in one sender run: only the last carries the clock, so the
    // first two must not each end with an empty meta line.
    let mut rows = vec![
        msg("run-1", "one", false),
        msg("run-2", "two", false),
        msg("run-3", "three", false),
    ];
    for (k, m) in rows.iter_mut().enumerate() {
        m.tick = Tick::None;
        m.ts = NOW - 30 + k as i64;
    }
    let rt = runtime(rows, (1000.0, 800.0));
    assert!(rect(&rt, MetaTimeKey::new("run-1").as_str()).is_none());
    assert!(rect(&rt, MetaTimeKey::new("run-2").as_str()).is_none());
    let first = body(&rt, "run-1");
    let first_bubble = bubble(&rt, "run-1");
    assert!(
        first_bubble[3] <= first[3] + 2.0 * PAD_Y + 4.0,
        "a continuation row has no meta row: {} vs {}",
        first_bubble[3],
        first[3]
    );
    assert!(rect(&rt, MetaTimeKey::new("run-3").as_str()).is_some());
}

#[test]
fn an_emoji_only_line_nests_its_clock_the_same_way() {
    // Emoji take their advance from a fallback face; the clock's reservation is
    // measured, not guessed, so a jumbo-style line works like any other.
    let rt = runtime(vec![msg("emoji-1", "🎉🎉🎉", false)], (1000.0, 800.0));
    let body = body(&rt, "emoji-1");
    let clock = time(&rt, "emoji-1");
    let bubble = bubble(&rt, "emoji-1");
    assert!(
        bubble[3] <= body[3] + 2.0 * PAD_Y + 4.0,
        "the clock stays on the emoji's line: bubble {} vs body {}",
        bubble[3],
        body[3]
    );
    assert!(
        clock[1] >= body[1] && clock[1] + clock[3] <= body[1] + body[3] + 0.5,
        "the clock shares the emoji line's band"
    );
    assert!(
        clock[0] >= body[0] + text_width("🎉🎉🎉") + META_GAP - 1.0,
        "the clock starts after the emoji: clock {:?}",
        clock
    );
}

#[test]
fn a_file_card_draws_its_name_once_and_keeps_the_clock_below() {
    let mut rows = fx::media(NOW);
    rows.retain(|m| m.id == "media-8");
    let rt = runtime(rows, (1000.0, 800.0));
    assert!(
        rect(&rt, MessageBodyKey::new("media-8").as_str()).is_none(),
        "the file card owns the name; a body line would repeat it"
    );
    let clock = time(&rt, "media-8");
    let bubble = bubble(&rt, "media-8");
    assert!(
        clock[1] >= bubble[1] && clock[1] + clock[3] <= bubble[1] + bubble[3] - PAD_Y + 0.5,
        "the clock is the card's trailing row: clock {clock:?}, bubble {bubble:?}"
    );
}

#[test]
fn replies_and_captions_keep_their_clock_out_of_the_text() {
    // A reply quote, a caption and reactions all put the meta after the last text
    // line; the generic no-overlap test covers the fixtures, this pins the shape.
    let rt = runtime(fx::replies(NOW), (1000.0, 800.0));
    for id in ["reply-1", "reply-2", "reply-4", "reply-5"] {
        let Some(word) = rect(&rt, MessageBodyKey::new(id).as_str()) else {
            continue;
        };
        let Some(clock) = rect(&rt, MetaTimeKey::new(id).as_str()) else {
            continue;
        };
        assert!(
            clock[1] >= word[1] && clock[1] + clock[3] <= word[1] + word[3] + 0.5,
            "{id}: the clock shares a text line's band: clock {clock:?}, body {word:?}"
        );
    }
}
