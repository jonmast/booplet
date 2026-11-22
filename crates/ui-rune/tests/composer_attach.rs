#![cfg(not(feature = "live"))]

//! Batch B: attachments through the picker seam, the staged row, the size gate
//! and the caption.
//!
//! Every test here installs [`booplet_rune::attachment::FakePicker`] (the
//! `AppState` constructors do by default). No test can construct the real
//! picker: its constructor asserts under the harness and `pick` returns before
//! any subprocess (see `attachment/picker.rs`), and the in-process driver never
//! spawns a process.
//!
//! What is proved:
//! * the menu opens the picker seam and stages a real fixture (name, size);
//! * a cancel stages nothing;
//! * the staged row's thumbnail/size elements mount, and ✕ / Escape remove it
//!   while the draft survives (Escape's layer order: menu, mode, attachment);
//! * a drop and a pasted PNG take the same staging path;
//! * a file over the backend's media budget is refused before staging, with the
//!   reason in the toast;
//! * Submit sends one media row whose caption is the draft, with the sending
//!   tick and an upload ring that advances on the frame clock.

use std::path::PathBuf;
use std::sync::Arc;

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::attachment::{FakePicker, PickedFile};
use booplet_rune::compose_mode::AttachKind;
use booplet_rune::keys::{
    AttachMenuKey, ComposerDropHintKey, StagedChipKey, StagedSizeKey, StagedThumbKey,
};
use booplet_rune::view;
use booplet_ui_model::model::{Media, Tick};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

fn runtime() -> Runtime<AppState> {
    let state = AppState::fixture();
    let mut rt = Runtime::new(state, view, (1000.0, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn update(rt: &mut Runtime<AppState>, msg: AppMsg) {
    rt.update(|s, tx| s.update(msg, tx));
    rt.frame(1.0 / 60.0);
}

fn key(rt: &mut Runtime<AppState>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn fixture(kind: AttachKind) -> PickedFile {
    PickedFile::fixture(kind.pick_kind())
}

fn staged_fixture(rt: &mut Runtime<AppState>, kind: AttachKind) {
    update(rt, AppMsg::ToggleAttach);
    update(rt, AppMsg::StageAttach(kind));
}

#[test]
fn the_menu_stages_a_real_fixture_with_its_name_and_size() {
    let mut rt = runtime();
    update(&mut rt, AppMsg::ToggleAttach);
    assert!(
        rt.presented(AttachMenuKey::raw().as_str()).is_some(),
        "the attach menu mounts"
    );
    update(&mut rt, AppMsg::StageAttach(AttachKind::Photo));
    assert!(!rt.state.attach_menu, "a pick closes the menu");
    let staged = rt.state.staged.as_ref().expect("the fixture is staged");
    assert_eq!(
        staged.name, "attach-photo.png",
        "the picker's real file name"
    );
    assert_eq!(staged.size, fixture(AttachKind::Photo).size);
    assert!(staged.path.is_some(), "a picked file keeps its path");
    assert!(staged.bytes.is_none());
    assert_eq!(staged.mime(), "image/png");
    assert!(
        rt.presented(StagedChipKey::raw().as_str()).is_some(),
        "the staged row is visible above the input"
    );
    assert!(
        rt.presented(StagedThumbKey::raw().as_str()).is_some(),
        "the image's thumbnail tile is the row's leading element"
    );
    assert!(
        rt.presented(StagedSizeKey::raw().as_str()).is_some(),
        "the row says the kind and the size"
    );
    assert!(
        rt.state.composer.focused,
        "staging returns focus to the draft for the caption"
    );
}

#[test]
fn a_cancelled_picker_stages_nothing() {
    let mut rt = runtime();
    rt.state.file_picker = Box::new(FakePicker::cancelling());
    update(&mut rt, AppMsg::ToggleAttach);
    update(&mut rt, AppMsg::StageAttach(AttachKind::File));
    assert!(rt.state.staged.is_none(), "a cancel leaves no row");
    assert!(
        rt.presented(StagedChipKey::raw().as_str()).is_none(),
        "and nothing mounts"
    );
}

#[test]
fn remove_and_escape_drop_the_row_but_not_the_draft() {
    let mut rt = runtime();
    rt.state.composer.replace_text("keep this caption");
    staged_fixture(&mut rt, AttachKind::File);
    assert!(rt.state.staged.is_some());

    update(&mut rt, AppMsg::RemoveAttach);
    assert!(rt.state.staged.is_none(), "✕ removes the staged row");
    assert_eq!(rt.state.composer.text, "keep this caption");

    staged_fixture(&mut rt, AttachKind::File);
    key(&mut rt, Key::Escape);
    assert!(
        rt.state.staged.is_none(),
        "Escape's attachment layer removes the row"
    );
    assert_eq!(
        rt.state.composer.text, "keep this caption",
        "Escape drops one layer: the draft survives"
    );
    assert!(rt.state.composer.focused);
}

#[test]
fn escape_still_closes_the_menu_before_touching_a_staged_row() {
    let mut rt = runtime();
    staged_fixture(&mut rt, AttachKind::File);
    update(&mut rt, AppMsg::ToggleAttach);
    assert!(rt.state.attach_menu);
    key(&mut rt, Key::Escape);
    assert!(!rt.state.attach_menu, "the top layer (menu) closed first");
    assert!(rt.state.staged.is_some(), "the staged row is still there");
}

#[test]
fn a_dropped_file_stages_and_a_second_drop_joins_the_same_send() {
    let mut rt = runtime();
    let first = fixture(AttachKind::File);
    let second = fixture(AttachKind::Photo);
    rt.update(|s, tx| s.stage_dropped(std::slice::from_ref(&first.path), tx));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.staged.as_ref().map(|s| s.name.as_str()),
        Some("attach-notes.pdf")
    );
    assert_eq!(
        rt.state.staged.as_ref().map(|s| s.kind),
        Some(AttachKind::File),
        "the kind comes from the extension, not a menu"
    );
    rt.update(|s, tx| s.stage_dropped(std::slice::from_ref(&second.path), tx));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.staged.as_ref().map(|s| s.name.as_str()),
        Some("attach-notes.pdf"),
        "the first file keeps the chip"
    );
    assert_eq!(
        rt.state.staged_more.first().map(|s| s.name.as_str()),
        Some("attach-photo.png"),
        "the second file joins the same send"
    );
    assert_eq!(
        rt.state.staged_more.first().map(|s| s.kind),
        Some(AttachKind::Photo)
    );
}

#[test]
fn the_drop_hint_uses_its_typed_key_while_a_file_is_over_the_composer() {
    let mut rt = runtime();
    let key = ComposerDropHintKey::raw();
    assert!(
        rt.presented(key.as_str()).is_none(),
        "the hint is not mounted at rest"
    );
    update(&mut rt, AppMsg::DropHover(true));
    assert!(
        rt.presented(key.as_str()).is_some(),
        "a drag over the composer mounts the drop hint"
    );
    update(&mut rt, AppMsg::DropHover(false));
    for i in 0..40 {
        rt.frame(1.0 / 60.0);
        if i % 5 == 0 {
            eprintln!("f{i} presented={:?}", rt.presented(key.as_str()));
        }
    }
    assert!(rt.presented(key.as_str()).is_none());
}

#[test]
fn a_pasted_png_stages_as_an_image_with_its_bytes() {
    let mut rt = runtime();
    // The smallest valid-looking PNG header is enough for the staging gate; the
    // clipboard hands PNG bytes and Rune's decoder is not involved in a test.
    let png: Arc<[u8]> = Arc::from(&b"\x89PNG\r\n\x1a\npasted"[..]);
    rt.update(|s, tx| s.stage_pasted(png.clone(), tx));
    rt.frame(1.0 / 60.0);
    let staged = rt.state.staged.as_ref().expect("the paste staged");
    assert_eq!(staged.kind, AttachKind::Photo);
    assert_eq!(staged.name, "pasted-image-1.png");
    assert_eq!(staged.size, png.len() as u64);
    assert_eq!(staged.mime(), "image/png", "a pasted image is always PNG");
    assert_eq!(staged.read().map(|b| b.len()).ok(), Some(png.len()));
}

#[test]
fn a_file_over_the_server_budget_is_refused_before_it_is_staged() {
    let mut rt = runtime();
    let limit = rt.state.max_upload_size();
    rt.state.file_picker = Box::new(FakePicker::returning([PickedFile::with_size(
        "/tmp/huge.bin",
        "huge.bin",
        limit + 1,
    )]));
    update(&mut rt, AppMsg::StageAttach(AttachKind::File));
    assert!(
        rt.state.staged.is_none(),
        "the over-budget file never becomes a row"
    );
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("server allows") && t.text.contains("MB")),
        "the toast names the size and the server's limit: {:?}",
        rt.state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );
}

#[test]
fn submit_sends_one_media_row_whose_caption_is_the_draft() {
    let mut rt = runtime();
    staged_fixture(&mut rt, AttachKind::Photo);
    rt.state.composer.replace_text("from the roof");
    rt.state.composer.focused = true;
    update(&mut rt, AppMsg::Submit);
    let sent = rt.state.timeline.last().expect("the local echo");
    assert_eq!(sent.media, Media::Image);
    assert_eq!(
        sent.body, "from the roof",
        "the draft is the attachment's caption"
    );
    assert!(sent.mine);
    assert_eq!(sent.tick, Tick::Sending, "the row starts pending");
    assert!(rt.state.staged.is_none(), "the row clears after sending");
    assert!(rt.state.composer.text.is_empty());

    // The upload ring is mounted beside the pending clock while the row sends.
    let id = sent.id.clone();
    let first = rt.state.upload_fraction(&id).expect("the ring starts");
    assert!((0.0..0.2).contains(&first), "fraction {first}");
    assert!(
        rt.state
            .timeline
            .last()
            .is_some_and(|m| m.tick == Tick::Sending),
        "the attachment echo is still pending (the ring's condition)"
    );
}

/// The ring is frame-driven: `upload_fraction` grows with the poll clock while
/// the echo is Sending, and the app drops it when the tick moves on. Driven by
/// explicit `poll(t)` calls so the timing is exact rather than wall-clock.
#[test]
fn the_upload_ring_advances_and_unmounts_when_the_send_lands() {
    let mut state = AppState::fixture();
    let mut tx = rune::Tx::default();
    state.update(AppMsg::ToggleAttach, &mut tx);
    state.update(AppMsg::StageAttach(AttachKind::Photo), &mut tx);
    state.composer.replace_text("ring test");
    state.update(AppMsg::Submit, &mut tx);
    let id = state.timeline.last().expect("the echo").id.clone();
    state.poll(10.0, &mut tx);
    let first = state.upload_fraction(&id).expect("started");
    state.poll(10.2, &mut tx);
    let tick = state.timeline.last().map(|m| m.tick);
    let later = state
        .upload_fraction(&id)
        .unwrap_or_else(|| panic!("ring gone; tick={tick:?} first={first}"));
    assert!(later > first, "the ring advances: {first} → {later}");
    assert!(later < 1.0, "the ring does not claim completion: {later}");
    state.poll(12.0, &mut tx);
    assert!(
        state.upload_fraction(&id).is_none(),
        "a landed send takes the ring down"
    );
}

#[test]
fn a_file_send_uses_the_file_name_when_there_is_no_caption() {
    let mut rt = runtime();
    staged_fixture(&mut rt, AttachKind::File);
    update(&mut rt, AppMsg::Submit);
    let sent = rt.state.timeline.last().expect("the local echo");
    assert_eq!(sent.media, Media::File);
    assert_eq!(sent.body, "attach-notes.pdf");
    assert!(sent.tick == Tick::Sending);
}

#[test]
fn the_staged_row_reads_the_kind_and_human_size() {
    let mut rt = runtime();
    staged_fixture(&mut rt, AttachKind::File);
    let staged = rt.state.staged.as_ref().expect("staged");
    let detail = staged.detail();
    assert!(detail.starts_with("File · "), "{detail}");
    assert!(
        detail.contains("B"),
        "a small fixture reads in bytes: {detail}"
    );
    assert!(
        staged.path.as_deref() == Some(PathBuf::from(fixture(AttachKind::File).path).as_path())
    );
}
