//! Scenes for the media package (`--scene media-*`): the lightbox, its gallery,
//! zoom/pan, a voice note mid-play, the four sticker states, a HEIC still and the
//! video fallback.
//!
//! Every scene uses the same close-up fixture the timeline scenes use
//! (`timeline_fixtures::media`), so the picture that opens is the picture the
//! bubble showed — the `matched` flight is the real one. Only the HEIC scene
//! feeds bytes: a 72-byte synthetic HEIF container (a `ftyp`, a `meta`/`ipco`/
//! `ispe`), which is enough for the container probe and for the decoder to say
//! what this build can do with it. No real photo is embedded.

use beeper_lite_ui_model::model::{Media, MediaSpec, Msg, Reaction};
use rune::El;

use crate::app::{AppMsg, AppState};
use crate::media_viewer::MediaMsg;
use crate::timeline_fixtures as fx;

fn show(s: &mut AppState, rows: Vec<Msg>) {
    s.timeline = rows;
    s.pages = 0;
    s.loading_older = false;
    s.actions_msg = None;
    s.flash = None;
}

fn open(s: &mut AppState, id: &str) {
    s.quiet(AppMsg::Media(MediaMsg::Open(id.to_string())));
}

/// A photo at full size, with the conversation's other pictures in the filmstrip.
pub fn photo(s: &mut AppState) {
    show(s, fx::media(s.now));
    open(s, "media-9");
}

/// The third picture of a gallery, then one step to the next: the arrows, the
/// filmstrip's active thumb and the "n of m" title all move.
pub fn gallery(s: &mut AppState) {
    show(s, fx::media(s.now));
    open(s, "media-2");
    s.quiet(AppMsg::Media(MediaMsg::Step(1)));
}

/// Zoomed to 200% and panned: the picture fills the stage and hangs off its edges.
pub fn zoom(s: &mut AppState) {
    show(s, fx::media(s.now));
    open(s, "media-9");
    s.quiet(AppMsg::Media(MediaMsg::Zoom(2.0)));
    s.quiet(AppMsg::Media(MediaMsg::DragStart));
    s.quiet(AppMsg::Media(MediaMsg::Pan { dx: 56.0, dy: 34.0 }));
    s.quiet(AppMsg::Media(MediaMsg::DragEnd));
}

/// A clip: poster frame, its length, and the fallback card with the Save action.
pub fn video(s: &mut AppState) {
    show(s, fx::media(s.now));
    open(s, "media-5");
}

/// The same clip after its bytes arrived: Save and **Open in player**. The
/// handoff itself is seam-tested; this scene is the visual half. The bytes are
/// the tiny MP4 fixture, not a user's clip.
pub fn video_open(s: &mut AppState) {
    show(s, fx::media(s.now));
    open(s, "media-5");
    if let Some(key) = s.viewer.want.clone() {
        s.quiet(AppMsg::MediaLoaded {
            key,
            bytes: std::sync::Arc::from(CLIP),
        });
    }
}

/// The 1 s, 160×120 MP4 the video-handoff test and scene stage.
const CLIP: &[u8] = include_bytes!("../tests/fixtures/clip.mp4");

/// A voice note playing at 42%: the played bars are the accent colour and the
/// label reads `0:05 / 0:12`. A three-row close-up: the conversation's own
/// fixture puts the note above the fold at a desktop size.
pub fn voice(s: &mut AppState) {
    let now = s.now;
    let mut rows = Vec::new();
    rows.push(Msg::new(
        "voice-1",
        "Maya Chen",
        "listen to this before the call",
        false,
        now - 300,
    ));
    let mut note = Msg::new("voice-2", "Maya Chen", "", false, now - 240);
    note.media = Media::Voice;
    let mut spec = MediaSpec {
        mxc: "mxc://mock/voice".into(),
        encrypted: None,
        kind: Media::Voice,
        aspect: 1.0,
        width: 0,
        height: 0,
        duration_ms: Some(12_400),
        blurhash: None,
        mimetype: Some("audio/ogg".into()),
        size: Some(41_200),
        avatar: false,
        thumbnail: None,
    };
    spec.kind = Media::Voice;
    note.media_spec = Some(spec);
    rows.push(note);
    rows.push(Msg::new("voice-3", "You", "on it", true, now - 120));
    show(s, rows);
    s.quiet(AppMsg::Media(MediaMsg::VoiceToggle("voice-2".into())));
    s.quiet(AppMsg::Media(MediaMsg::VoiceSeek {
        id: "voice-2".into(),
        fraction: 0.42,
    }));
}

/// All four sticker states in one screenful: an emoji, a live sticker whose bytes
/// are still coming, a sticker with a mock photo, and one we cannot draw.
pub fn stickers(s: &mut AppState) {
    let now = s.now;
    let mut rows = Vec::new();
    rows.push(Msg::new(
        "stk-1",
        "Maya Chen",
        "stickers from the group chat",
        false,
        now - 900,
    ));
    let mut emoji = Msg::new("stk-2", "Maya Chen", "🎉", false, now - 800);
    emoji.media = Media::Sticker;
    rows.push(emoji);

    let mut live = Msg::new("stk-3", "Tom Okafor", "", false, now - 700);
    live.media = Media::Sticker;
    live.media_spec = Some(sticker_spec(
        "image/webp",
        Some("L6PZfSi_.AyE_3t7t7R**0o#DgR4"),
    ));
    rows.push(live);

    let mut mock = Msg::new("stk-4", "You", "", true, now - 600);
    mock.media = Media::Sticker;
    mock.photo = Some(2);
    rows.push(mock);

    let mut unknown = Msg::new("stk-5", "Priya Raman", "party-parrot.gif", false, now - 500);
    unknown.media = Media::Sticker;
    unknown.reactions = vec![Reaction {
        emoji: "😂".into(),
        count: 2,
        mine: false,
        senders: vec!["Maya".into(), "Tom".into()],
    }];
    rows.push(unknown);
    show(s, rows);
}

/// A HEIC still whose only bytes are its container: the bubble reserves the
/// aspect, and the lightbox says which build can decode it.
pub fn heic(s: &mut AppState) {
    show(s, fx::heic(s.now));
    open(s, "heic-2");
    let key = s
        .viewer
        .want
        .clone()
        .unwrap_or_else(|| "view:media:mxc://mock/image:1280".to_string());
    s.quiet(AppMsg::MediaLoaded {
        key,
        bytes: std::sync::Arc::from(synthetic_heif(3024, 4032)),
    });
}

/// A caption sticker for the lightbox: the sticker itself at full size.
pub fn sticker_full(s: &mut AppState) {
    show(s, fx::media(s.now));
    open(s, "media-7");
}

fn sticker_spec(mime: &str, blurhash: Option<&str>) -> MediaSpec {
    MediaSpec {
        mxc: "mxc://mock/sticker".into(),
        encrypted: None,
        kind: Media::Sticker,
        aspect: 1.0,
        width: 512,
        height: 512,
        duration_ms: None,
        blurhash: blurhash.map(str::to_string),
        mimetype: Some(mime.into()),
        size: None,
        avatar: false,
        thumbnail: None,
    }
}

/// A minimal HEIF container: `ftyp`(heic) + `meta`/`iprp`/`ipco`/`ispe`.
/// Enough for `timeline_heic::probe` and for the decoder to report its build
/// state; it contains no image data, so every build says it cannot show pixels,
/// which is exactly the state the scene documents.
pub fn synthetic_heif(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut ftyp = Vec::new();
    ftyp.extend_from_slice(b"heic");
    ftyp.extend_from_slice(&0u32.to_be_bytes());
    ftyp.extend_from_slice(b"mif1");
    ftyp.extend_from_slice(b"heic");
    box_out(&mut out, b"ftyp", &ftyp);

    let mut ispe = Vec::new();
    ispe.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    ispe.extend_from_slice(&width.to_be_bytes());
    ispe.extend_from_slice(&height.to_be_bytes());
    let mut ipco = Vec::new();
    box_out(&mut ipco, b"ispe", &ispe);
    let mut iprp = Vec::new();
    box_out(&mut iprp, b"ipco", &ipco);
    let mut meta = Vec::new();
    meta.extend_from_slice(&0u32.to_be_bytes()); // FullBox
    box_out(&mut meta, b"iprp", &iprp);
    box_out(&mut out, b"meta", &meta);
    out
}

fn box_out(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
}

/// The `--scene` function type the binary registers (unused here; kept so a
/// future scene cannot drift from the shape).
#[allow(dead_code)]
type Scene = fn(&mut AppState) -> El;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_synthetic_heif_is_what_the_probe_and_the_decoder_see() {
        let bytes = synthetic_heif(3024, 4032);
        assert!(
            crate::timeline_heic::is_heif(&bytes),
            "the container is HEIF"
        );
        let probe = crate::timeline_heic::probe(&bytes).expect("an ispe box");
        assert_eq!((probe.width, probe.height), (3024, 4032));
        let still = crate::media_heic::still(&bytes).expect("claimed as HEIF");
        assert!(
            matches!(
                still,
                crate::media_heic::Still::Unsupported | crate::media_heic::Still::Failed(_)
            ),
            "a container with no image data never yields pixels: {still:?}"
        );
        assert!(crate::media_heic::note(&still).is_some());
    }

    #[test]
    fn the_gallery_scene_moves_one_item() {
        let mut state = AppState::fixture();
        state.composer.focused = false;
        gallery(&mut state);
        assert_eq!(
            state.viewer.current().map(|i| i.id.as_str()),
            Some("media-3")
        );
        assert_eq!(state.lightbox.as_deref(), Some("media-3"));
    }

    #[test]
    fn the_zoom_scene_is_zoomed_and_panned() {
        let mut state = AppState::fixture();
        zoom(&mut state);
        assert_eq!(state.viewer.zoom, 2.0);
        assert_eq!(state.viewer.pan, [56.0, 34.0]);
    }
}
