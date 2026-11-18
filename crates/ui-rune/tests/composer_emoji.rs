#![cfg(not(feature = "live"))]

//! The emoji gate: the picker belongs to the composer.
//!
//! The GTK picker opened in the middle of the message pane, so it read as a window over the
//! chat rather than as part of the input it inserts into. These tests drive Rune's own
//! `Runtime` and assert the four claims that make it attached, not screenshots:
//!
//! * typing filters the picker **without touching the draft**, and focus never moves;
//! * Enter inserts, Escape closes only the picker and keeps the draft;
//! * `:shortcode` completion inserts the right glyph and Enter does not send;
//! * the panel is anchored above the composer (same width), grows about the emoji button's
//!   corner, reverses on close and is gone and at rest afterwards, never off-window.
//!
//! Reply/edit mode is the composer half only (P2 owns the timeline gestures that start it).

use beeper_lite_rune::app::{AppMsg, AppState};
use beeper_lite_rune::compose_mode::{AttachKind, COUNT_AT, MAX_CHARS};
use beeper_lite_rune::keys::{
    AttachMenuKey, CompletionKey, ComposerBoxKey, ComposerCountKey, ComposerKey, EmojiButtonKey,
    ModeBarKey, PickerKey, StagedChipKey,
};
use beeper_lite_rune::view;
use beeper_lite_ui_model::model::Media;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime() -> Runtime<AppState> {
    runtime_at(1000.0, 800.0)
}

fn runtime_at(w: f32, h: f32) -> Runtime<AppState> {
    let state = AppState::fixture();
    let mut rt = Runtime::new(state, view, (w, h), Env::new(true, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn key(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn type_text(rt: &mut Runtime<AppState>, text: &str) {
    key(rt, Key::Text(text.to_string()));
}

fn update(rt: &mut Runtime<AppState>, msg: AppMsg) {
    // `Runtime::update` marks the state dirty, so the next frame commits the view change.
    rt.update(|s, tx| s.update(msg, tx));
    rt.frame(1.0 / 60.0);
}

fn open_picker(rt: &mut Runtime<AppState>) {
    update(rt, AppMsg::TogglePicker);
}

fn rect(rt: &Runtime<AppState>, key: &str) -> [f32; 4] {
    rt.presented(key)
        .map(|p| p.0)
        .unwrap_or_else(|| panic!("no element keyed {key}"))
}

#[test]
fn typing_filters_the_picker_and_never_reaches_the_draft() {
    let mut rt = runtime();
    open_picker(&mut rt);
    assert!(
        rt.presented(PickerKey::raw().as_str()).is_some(),
        "the picker mounts above the composer"
    );
    assert!(
        rt.presented(ComposerKey::raw().as_str()).is_some(),
        "the composer stays on screen"
    );

    type_text(&mut rt, "fire");
    assert_eq!(
        rt.state.composer.text, "",
        "typing while the picker is open filters it, it does not edit the draft"
    );
    assert!(rt.state.composer.focused, "the composer keeps focus");
    assert_eq!(rt.state.picker.query, "fire");
    assert_eq!(
        rt.state.picker.rows().first().map(|e| e.as_str()),
        Some("🔥"),
        "the query ranked the fire emoji first"
    );

    // Backspace edits the query, not the draft.
    key(&mut rt, Key::Backspace);
    assert_eq!(rt.state.picker.query, "fir");
    assert_eq!(rt.state.composer.text, "");
}

#[test]
fn enter_inserts_and_escape_closes_only_the_picker() {
    let mut rt = runtime();
    type_text(&mut rt, "draft text");
    open_picker(&mut rt);
    type_text(&mut rt, "joy");
    key(&mut rt, Key::Enter);

    assert_eq!(
        rt.state.composer.text, "draft text😂",
        "the pick lands at the caret of the existing draft"
    );
    assert!(
        rt.state.picker.open,
        "the picker stays open for another pick"
    );
    assert_eq!(rt.state.picker.query, "", "the query clears after a pick");
    assert!(rt.state.composer.focused);

    key(&mut rt, Key::Escape);
    assert!(!rt.state.picker.open, "Escape closes the picker");
    assert_eq!(
        rt.state.composer.text, "draft text😂",
        "Escape closes only the picker: the draft is untouched"
    );
    assert!(rt.state.composer.focused, "focus comes back to the input");
}

#[test]
fn a_pick_clicked_in_the_grid_is_the_cell_that_was_clicked() {
    let mut rt = runtime();
    open_picker(&mut rt);
    update(&mut rt, AppMsg::PickerCategory(Some(8))); // flags
    let wanted = rt
        .state
        .picker
        .rows()
        .get(2)
        .map(|e| e.as_str().to_string());
    update(&mut rt, AppMsg::PickerPick(2));
    let wanted = wanted.unwrap_or_default();
    assert_eq!(rt.state.composer.text, wanted);
    assert!(!wanted.is_empty());
}

#[test]
fn the_shortcode_popup_hugs_the_caret_at_400() {
    // QA round 1, P3-2: at 400 the fixed 300 pt popup was clamped to the window
    // and opened at x=92 while the caret stayed near x=276. It must now stay
    // inside the composer with one edge on the caret.
    let mut rt = runtime_at(400.0, 800.0);
    rt.state.composer.text = "dinner was great — now :thu".into();
    rt.state.composer.focus = rt.state.composer.text.len();
    rt.state.composer.anchor = rt.state.composer.focus;
    rt.update(|s, tx| s.update(AppMsg::ComposeChanged, tx));
    rt.frame(1.0 / 60.0);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.completion.open, "`:thu` opened the completion");
    let popup = rect(&rt, CompletionKey::raw().as_str());
    let composer = rect(&rt, ComposerBoxKey::raw().as_str());
    let caret = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(ComposerKey::raw().as_str()))
        .and_then(|e| e.caret)
        .expect("the focused composer reports its caret");
    let caret_x = caret[0];
    let left_hug = (popup[0] - caret_x).abs();
    let right_hug = (popup[0] + popup[2] - caret_x).abs();
    assert!(
        left_hug <= 1.0 || right_hug <= 1.0,
        "popup {popup:?} does not touch the caret at x={caret_x:.2}"
    );
    assert!(
        popup[0] >= composer[0] - 0.5 && popup[0] + popup[2] <= composer[0] + composer[2] + 0.5,
        "popup {popup:?} leaves the composer {composer:?}"
    );
}

#[test]
fn shortcode_completion_inserts_the_glyph_and_enter_does_not_send() {
    let mut rt = runtime();
    let before = rt.state.timeline.len();
    type_text(&mut rt, ":thu");
    assert!(rt.state.completion.open, "`:thu` opens the completion");
    assert!(
        rt.presented(CompletionKey::raw().as_str()).is_some(),
        "the completion popup is mounted"
    );
    assert_eq!(
        rt.state.completion.results.first().map(|e| e.as_str()),
        Some("👍")
    );

    key(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.composer.text, "👍 ",
        "Enter replaces `:thu` with the glyph and one space"
    );
    assert!(!rt.state.completion.open);
    assert_eq!(
        rt.state.timeline.len(),
        before,
        "Enter accepted the completion instead of sending"
    );
    assert!(rt.state.composer.focused);

    // A second Enter is a real send of the emoji.
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.timeline.len(), before + 1);
    assert_eq!(
        rt.state.timeline.last().map(|m| m.body.as_str()),
        Some("👍")
    );
}

#[test]
fn a_typed_shortcode_converts_when_the_colon_closes_it() {
    let mut rt = runtime();
    type_text(&mut rt, ":joy:");
    assert_eq!(
        rt.state.composer.text, "😂 ",
        "a complete `:name:` converts as it is typed"
    );
    assert!(!rt.state.completion.open);
    // Times and URLs are still not shortcodes.
    type_text(&mut rt, "at 12:30 ok https://x.dev/:thu");
    assert!(
        rt.state.composer.text.ends_with(":thu"),
        "a URL keeps its text: {:?}",
        rt.state.composer.text
    );
}

#[test]
fn clicking_the_emoji_button_opens_the_picker_and_typing_still_filters_it() {
    let mut rt = runtime();
    let button = rect(&rt, EmojiButtonKey::raw().as_str());
    let (x, y) = (button[0] + button[2] * 0.5, button[1] + button[3] * 0.5);
    rt.pointer_move(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.picker.open, "the button opens the picker");
    assert!(
        rt.state.composer.focused,
        "the click may move focus to the button, but the composer takes it back"
    );

    type_text(&mut rt, "fire");
    assert_eq!(
        rt.state.picker.query, "fire",
        "typing filters the picker after a click, not just after the keyboard opened it"
    );
    assert_eq!(rt.state.composer.text, "");
}

#[test]
fn the_picker_opens_upward_from_the_composer_and_grows_out_of_the_button() {
    let mut rt = runtime();
    let composer = rect(&rt, ComposerBoxKey::raw().as_str());
    let button = rect(&rt, EmojiButtonKey::raw().as_str());

    open_picker(&mut rt);
    let mut samples: Vec<([f32; 4], f32, bool)> = Vec::new();
    for _ in 0..50 {
        rt.frame(1.0 / 60.0);
        if let Some((r, opacity)) = rt.presented(PickerKey::raw().as_str()) {
            let (w, h) = (1000.0, 800.0);
            assert!(
                r[0] >= -0.5 && r[1] >= -0.5 && r[0] + r[2] <= w + 0.5 && r[1] + r[3] <= h + 0.5,
                "an animating picker frame is off-window: {r:?}"
            );
            samples.push((r, opacity, rt.state.picker.open));
        }
    }
    assert!(samples.len() > 10, "the open transition is observable");
    let first = samples.first().map(|s| s.0).unwrap_or([0.0; 4]);
    let last = samples.last().map(|s| s.0).unwrap_or([0.0; 4]);
    let last_opacity = samples.last().map(|s| s.1).unwrap_or(0.0);

    assert!(
        last_opacity > 0.99,
        "the panel settles fully opaque: {last_opacity}"
    );
    assert!(
        first[2] < last[2] - 40.0,
        "it grows in width, not just fades: {first:?} -> {last:?}"
    );

    // Same width and x as the composer, 8 pt above its top edge: it is the composer's panel.
    assert!(
        (last[2] - composer[2]).abs() < 1.5,
        "the picker is the composer's width: {} vs {}",
        last[2],
        composer[2]
    );
    assert!(
        (last[0] - composer[0]).abs() < 1.0,
        "the picker is aligned to the composer's leading edge: picker {} composer {}",
        last[0],
        composer[0]
    );
    let gap = composer[1] - (last[1] + last[3]);
    assert!(
        (gap - 8.0).abs() < 1.5,
        "it opens upward from the composer's top edge: gap {gap}"
    );

    // The pivot is the emoji button's corner: the bottom edge never moves, and the right edge
    // travels a small fraction of what the left edge does.
    let bottom = |r: [f32; 4]| r[1] + r[3];
    let bottom_spread = samples
        .iter()
        .map(|s| bottom(s.0))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
    assert!(
        bottom_spread.1 - bottom_spread.0 < 1.0,
        "the bottom edge is the pivot and cannot move: {bottom_spread:?}"
    );
    let left_travel = (last[0] - first[0]).abs();
    let right_travel = ((last[0] + last[2]) - (first[0] + first[2])).abs();
    assert!(left_travel > 20.0, "the panel visibly grows: {left_travel}");
    assert!(
        right_travel < left_travel * 0.35,
        "growth is anchored near the button, not the centre: left {left_travel}, right {right_travel}"
    );
    assert!(
        (button[0] + button[2] * 0.5) > last[0] + last[2] * 0.7,
        "the anchor corner is on the button's side of the panel"
    );

    // Close: it reverses into the same corner and ends gone, with nothing left animating.
    update(&mut rt, AppMsg::PickerClose);
    let mut exit = Vec::new();
    for _ in 0..70 {
        rt.frame(1.0 / 60.0);
        if let Some((r, opacity)) = rt.presented(PickerKey::raw().as_str()) {
            exit.push((r, opacity));
        }
    }
    assert!(exit.len() >= 4, "the close is a transition, not a cut");
    let exit_last = exit.last().map(|s| s.0).unwrap_or([0.0; 4]);
    assert!(
        exit_last[2] < last[2] * 0.85,
        "it shrinks on the way out: {} -> {}",
        last[2],
        exit_last[2]
    );
    assert!(
        rt.presented(PickerKey::raw().as_str()).is_none(),
        "after the exit the picker is unmounted (no invisible layer left)"
    );
}

// ---------------------------------------------------------------------------
// Reply / edit mode (the composer half)
// ---------------------------------------------------------------------------

#[test]
fn a_reply_bar_shows_the_target_and_escape_cancels_without_losing_the_draft() {
    let mut rt = runtime();
    type_text(&mut rt, "my draft");
    update(
        &mut rt,
        AppMsg::ReplyTo {
            sender: "Hugo Okafor".into(),
            excerpt: "we're outside whenever you're ready".into(),
            msg_id: Some("cur-3".into()),
        },
    );
    assert!(
        rt.presented(ModeBarKey::raw().as_str()).is_some(),
        "the reply bar sits above the input"
    );
    let bar = rect(&rt, ModeBarKey::raw().as_str());
    let composer_box = rect(&rt, ComposerBoxKey::raw().as_str());
    assert!(bar[1] >= composer_box[1] - 0.5);
    assert_eq!(rt.state.composer.text, "my draft");

    key(&mut rt, Key::Escape);
    assert!(rt.state.mode.is_none(), "Escape leaves reply mode");
    assert_eq!(rt.state.composer.text, "my draft");
    assert!(rt.state.composer.focused);
    // The bar leaves on its own transition; it must not stay as an invisible layer.
    for _ in 0..50 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.presented(ModeBarKey::raw().as_str()).is_none(),
        "the bar unmounts with the mode"
    );

    // A reply carries the quote on submit.
    update(
        &mut rt,
        AppMsg::ReplyTo {
            sender: "Hugo Okafor".into(),
            excerpt: "we're outside".into(),
            msg_id: Some("cur-3".into()),
        },
    );
    type_text(&mut rt, "on my way");
    let before = rt.state.timeline.len();
    update(&mut rt, AppMsg::Submit);
    assert_eq!(rt.state.timeline.len(), before + 1);
    let sent = rt.state.timeline.last();
    assert_eq!(sent.map(|m| m.body.as_str()), Some("my drafton my way"));
    assert_eq!(
        sent.and_then(|m| m.reply.as_ref())
            .map(|r| r.sender.as_str()),
        Some("Hugo Okafor"),
        "the sent message quotes the reply target"
    );
    assert!(rt.state.mode.is_none(), "submitting leaves reply mode");
}

#[test]
fn edit_mode_puts_the_body_in_the_composer_and_saves_it_in_place() {
    let mut rt = runtime();
    let Some(target) = rt
        .state
        .timeline
        .iter()
        .find(|m| !m.notice && m.mine && !m.redacted && !m.body.trim().is_empty())
        .map(|m| (m.id.clone(), m.body.clone()))
    else {
        panic!("the fixture has one of my messages");
    };
    let before = rt.state.timeline.len();
    rt.state.composer.text = "unrelated draft".into();
    update(&mut rt, AppMsg::EditMessage(target.0.clone()));
    assert_eq!(
        rt.state.composer.text, target.1,
        "edit mode starts from the message body"
    );
    assert!(rt.state.mode.as_ref().is_some_and(|m| m.is_edit()));
    assert!(rt.presented(ModeBarKey::raw().as_str()).is_some());

    // Escape restores the draft that was there before the edit.
    key(&mut rt, Key::Escape);
    assert_eq!(rt.state.composer.text, "unrelated draft");
    assert_eq!(
        rt.state
            .timeline
            .iter()
            .find(|m| m.id == target.0)
            .map(|m| m.body.clone()),
        Some(target.1.clone()),
        "cancelling does not touch the message"
    );

    // Saving edits that row, marks it, clears the composer and sends nothing.
    update(&mut rt, AppMsg::EditMessage(target.0.clone()));
    rt.state.composer.replace_text("a better sentence");
    update(&mut rt, AppMsg::Submit);
    assert_eq!(rt.state.timeline.len(), before, "an edit is not a send");
    let edited = rt.state.timeline.iter().find(|m| m.id == target.0);
    assert_eq!(edited.map(|m| m.body.as_str()), Some("a better sentence"));
    assert!(edited.map(|m| m.edited).unwrap_or(false));
    assert!(rt.state.composer.text.is_empty());
    assert!(rt.state.mode.is_none());
}

#[test]
fn the_picker_and_the_completion_share_recents() {
    let mut rt = runtime();
    open_picker(&mut rt);
    type_text(&mut rt, "fire");
    key(&mut rt, Key::Enter);
    key(&mut rt, Key::Escape);
    assert_eq!(
        rt.state.picker.recents.first().map(|e| e.as_str()),
        Some("🔥")
    );
    // The completion popup ranks the pick first for an empty-ish query.
    type_text(&mut rt, " :fir");
    assert_eq!(
        rt.state.completion.results.first().map(|e| e.as_str()),
        Some("🔥")
    );
}

#[test]
fn a_skin_tone_changes_the_glyph_that_is_inserted() {
    let mut rt = runtime();
    open_picker(&mut rt);
    update(&mut rt, AppMsg::PickerTone(3)); // Medium
    let wave = rt
        .state
        .picker
        .rows()
        .iter()
        .position(|e| e.shortcodes().any(|s| s == "wave"));
    let Some(index) = wave else {
        panic!("the popular grid has 👋");
    };
    update(&mut rt, AppMsg::PickerPick(index));
    assert_eq!(rt.state.composer.text, "👋🏽");
}

#[test]
fn the_picker_opens_above_the_reply_bar_not_over_it() {
    let mut rt = runtime();
    update(
        &mut rt,
        AppMsg::ReplyTo {
            sender: "Hugo Okafor".into(),
            excerpt: "we're outside".into(),
            msg_id: Some("cur-3".into()),
        },
    );
    open_picker(&mut rt);
    for _ in 0..50 {
        rt.frame(1.0 / 60.0);
    }
    let composer = rect(&rt, ComposerBoxKey::raw().as_str());
    let bar = rect(&rt, ModeBarKey::raw().as_str());
    let picker = rect(&rt, PickerKey::raw().as_str());
    assert!(
        picker[1] + picker[3] <= bar[1] + 0.5,
        "the picker clears the reply bar, not just the input row"
    );
    let gap = composer[1] - (picker[1] + picker[3]);
    assert!(
        (gap - 8.0).abs() < 1.5,
        "the composer box is the anchor, bar included: gap {gap}"
    );
}

// ---------------------------------------------------------------------------
// Attachments (mock, no dialog) and the length budget
// ---------------------------------------------------------------------------

#[test]
fn the_attachments_menu_stages_a_mock_photo_and_submit_sends_it() {
    let mut rt = runtime();
    let composer = rect(&rt, ComposerBoxKey::raw().as_str());
    update(&mut rt, AppMsg::ToggleAttach);
    assert!(
        rt.presented(AttachMenuKey::raw().as_str()).is_some(),
        "the menu mounts"
    );
    let menu = rect(&rt, AttachMenuKey::raw().as_str());
    assert!(
        menu[1] + menu[3] <= composer[1] + 0.5,
        "the attachments menu opens above the composer, like the picker"
    );

    update(&mut rt, AppMsg::StageAttach(AttachKind::Photo));
    assert!(!rt.state.attach_menu, "a pick closes the menu");
    let staged = rt.state.staged.clone().expect("the photo is staged");
    assert_eq!(staged.kind, AttachKind::Photo);
    assert!(staged.photo.is_some());
    assert!(
        rt.presented(StagedChipKey::raw().as_str()).is_some(),
        "the staged chip is visible above the input"
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.presented(AttachMenuKey::raw().as_str()).is_none(),
        "the closed menu unmounts after its transition"
    );

    let before = rt.state.timeline.len();
    update(&mut rt, AppMsg::Submit);
    assert_eq!(rt.state.timeline.len(), before + 1);
    let sent = rt.state.timeline.last();
    assert_eq!(sent.map(|m| m.media.clone()), Some(Media::Image));
    assert!(sent.and_then(|m| m.photo).is_some());
    assert!(rt.state.staged.is_none(), "the chip clears after sending");
    assert!(rt.state.composer.text.is_empty());
    assert!(rt.state.composer.focused);
}

#[test]
fn escape_closes_the_attachments_menu_only() {
    let mut rt = runtime();
    type_text(&mut rt, "hi there");
    update(&mut rt, AppMsg::ToggleAttach);
    key(&mut rt, Key::Escape);
    assert!(!rt.state.attach_menu, "Escape closes the menu");
    assert_eq!(rt.state.composer.text, "hi there");
    assert!(rt.state.composer.focused);
}

#[test]
fn a_staged_attachment_can_be_removed() {
    let mut rt = runtime();
    update(&mut rt, AppMsg::ToggleAttach);
    update(&mut rt, AppMsg::StageAttach(AttachKind::File));
    assert!(rt.state.staged.is_some());
    update(&mut rt, AppMsg::RemoveAttach);
    assert!(rt.state.staged.is_none());
    let before = rt.state.timeline.len();
    update(&mut rt, AppMsg::Submit);
    assert_eq!(
        rt.state.timeline.len(),
        before,
        "nothing is sent without text"
    );
}

#[test]
fn a_long_draft_shows_its_count_and_the_limit_is_refused() {
    let mut rt = runtime();
    // Characters, not bytes: 700 emoji are 2 800 bytes.
    rt.state.composer.replace_text("😀".repeat(COUNT_AT));
    rt.update(|s, tx| s.update(AppMsg::ComposeChanged, tx));
    rt.frame(1.0 / 60.0);
    assert!(
        rt.presented(ComposerCountKey::raw().as_str()).is_some(),
        "a long draft shows the counter"
    );

    rt.state.composer.replace_text("x".repeat(MAX_CHARS + 1));
    let before = rt.state.timeline.len();
    update(&mut rt, AppMsg::Submit);
    assert_eq!(
        rt.state.timeline.len(),
        before,
        "past the body limit nothing is sent"
    );
    assert_eq!(rt.state.composer.text.len(), MAX_CHARS + 1);
}
