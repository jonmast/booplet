//! Video in the lightbox: the poster frame, the transport, and an honest fallback.
//!
//! The brief rules out GStreamer and this crate has no video decoder, so a clip's
//! *pixels* come from the poster the bridge sent (the same texture the bubble
//! shows). Nothing here extracts a frame from the clip: that would need a video
//! decoder, and the bridge's thumbnail/blurhash is the cheap poster this port
//! already has.
//!
//! Two things can still happen with the moving picture:
//!
//! * **A saved clip plays in place** where Rune has a media backend (macOS,
//!   Windows): [`crate::media_viewer`] hands the saved file to `rune::Player`,
//!   and this module draws it with `El::video` plus a transport bound to the
//!   player's own clock.
//! * **Everywhere else** (Linux: Rune's player reports `Failed` and Batch C rules
//!   out a decoder) the panel offers Save and **Open in player**. The handoff is
//!   behind [`ExternalPlayer`]: [`SystemExternal`] runs `xdg-open` on a saved
//!   copy in the user's temp folder, while tests and headless scenes install
//!   [`FakeExternal`], which records the path and never spawns anything. The real
//!   implementation panics under the test harness, exactly like the file picker.
//!
//! The panel is also where a video's length lives, so a clip reads as a clip even
//! with no decoder.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use booplet_ui_model::model::Media;
use rune::{Color, El, TextStyle, col, el, row, text};

use crate::tooltip::Tip;

use crate::app::{AppMsg, AppState};
use crate::keys::{MediaOpenKey, MediaPanelSaveKey, MediaSeekKey, MediaVideoPlayKey};
use crate::media_viewer::{Item, MediaMsg};
use crate::theme::Skin;

/// Play/pause for the saved clip.
pub fn transport(s: &AppState, item: &Item, sk: &Skin) -> El {
    let playing = s.viewer.player().is_some_and(|p| p.is_playing());
    let elapsed = s.viewer.player().map(|p| p.time()).unwrap_or(0.0);
    let total = item
        .duration_ms
        .map(|ms| ms as f64 / 1000.0)
        .or_else(|| s.viewer.player().and_then(|p| p.duration()))
        .unwrap_or(0.0);
    let progress = if total > 0.0 {
        (elapsed / total).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let bar_w = 260.0;
    row()
        .gap(10.0)
        .items_center()
        .px(12.0)
        .py(8.0)
        .radius(18.0)
        .fill(Color::BLACK.alpha(0.45))
        .child(
            el().key(MediaVideoPlayKey::raw().as_str())
                .size(28.0, 28.0)
                .radius(14.0)
                .fill(Color::WHITE.alpha(0.16))
                .center()
                .press_scale(0.92)
                .tip(if playing { "Pause clip" } else { "Play clip" })
                .on_press_tx(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.update(AppMsg::Media(MediaMsg::VideoToggle), tx)
                })
                .child(
                    text(if playing { "❚❚" } else { "▶" })
                        .font(TextStyle::new(10.0, 600.0))
                        .color(Color::WHITE)
                        .a11y_hidden(),
                ),
        )
        .child(
            el().key(MediaSeekKey::raw().as_str())
                .w(bar_w)
                .h(18.0)
                .clip_rounded(9.0)
                .child(
                    el().w_full()
                        .h(3.0)
                        .radius(1.5)
                        .fill(Color::WHITE.alpha(0.28)),
                )
                .child(
                    el().w((bar_w * progress).max(2.0))
                        .h(3.0)
                        .radius(1.5)
                        .fill(sk.accent),
                )
                .on_drag(|s: &mut AppState, d: &mut rune::Drag, tx: &mut rune::Tx| {
                    if d.phase == rune::Phase::Up || d.w <= 0.0 {
                        return;
                    }
                    s.update(
                        AppMsg::Media(MediaMsg::VideoSeek((d.x / d.w).clamp(0.0, 1.0))),
                        tx,
                    );
                }),
        )
        .child(
            text(format!(
                "{} / {}",
                crate::timeline_media::duration_label(Some((elapsed * 1000.0) as u64)),
                crate::timeline_media::duration_label(Some((total * 1000.0) as u64))
            ))
            .font(TextStyle::new(10.5, 500.0).features("'tnum' 1"))
            .color(Color::WHITE.alpha(0.85)),
        )
}

/// The fallback card: why there is no picture, and the way to get the file.
pub fn fallback(s: &AppState, item: &Item, _sk: &Skin) -> El {
    let saved = s.viewer.saved.as_ref().map(|path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "the file".into())
    });
    let mut card = col()
        .max_w(460.0)
        .gap(6.0)
        .items_center()
        .px(16.0)
        .py(12.0)
        .radius(14.0)
        .fill(Color::BLACK.alpha(0.5))
        .border(1.0, Color::WHITE.alpha(0.14))
        .child(
            text("Video can't play in this build")
                .font(TextStyle::new(12.5, 600.0))
                .color(Color::WHITE.alpha(0.95)),
        )
        .child(
            text(
                "Save the clip and open it in your video player — on macOS and Windows it plays \
                 here instead.",
            )
            .font(TextStyle::new(11.0, 400.0))
            .color(Color::WHITE.alpha(0.72))
            .wrap()
            .max_w(420.0),
        );
    let mut actions = row().gap(8.0).items_center();
    if let Some(name) = saved {
        card = card.child(
            text(format!("Saved {name}"))
                .font(TextStyle::new(11.0, 500.0))
                .color(Color::WHITE.alpha(0.9)),
        );
        actions = actions.child(open_button("Open in player"));
    } else if item.has_bytes() {
        actions = actions.child(
            el().key(MediaPanelSaveKey::raw().as_str())
                .h(26.0)
                .px(12.0)
                .radius(13.0)
                .fill(Color::WHITE.alpha(0.14))
                .center()
                .press_scale(0.96)
                .label("Save the clip")
                .on_press_tx(|s: &mut AppState, tx: &mut rune::Tx| {
                    s.update(AppMsg::Media(MediaMsg::Save), tx)
                })
                .child(
                    text("Save…")
                        .font(TextStyle::new(11.5, 600.0))
                        .color(Color::WHITE),
                ),
        );
        // The handoff needs the clip's bytes: a mock video has a procedural
        // poster, not an MP4, so it offers Save only.
        if s.viewer.has_blob() {
            actions = actions.child(open_button("Open in player"));
        }
    }
    card.child(actions)
}

/// The handoff button. One label for the card and the saved row.
fn open_button(label: &'static str) -> El {
    el().key(MediaOpenKey::raw().as_str())
        .h(26.0)
        .px(12.0)
        .radius(13.0)
        .fill(Color::WHITE.alpha(0.9))
        .center()
        .press_scale(0.96)
        .label("Open the clip in the system video player")
        .on_press_tx(|s: &mut AppState, tx: &mut rune::Tx| {
            s.update(AppMsg::Media(MediaMsg::OpenExternal), tx)
        })
        .child(
            text(label)
                .font(TextStyle::new(11.5, 600.0))
                .color(Color::BLACK.alpha(0.82)),
        )
}

/// Whether the lightbox should draw the player instead of the poster.
pub fn plays_here(s: &AppState) -> bool {
    s.viewer.player_ready()
}

// ---------------------------------------------------------------------------
// The external-player seam
// ---------------------------------------------------------------------------

/// Hand a saved clip to the desktop's own video player.
///
/// The lightbox writes the bytes to a file first (Downloads when the user chose
/// Save, otherwise the app's temp handoff folder) and passes the path here. No
/// test may run [`SystemExternal`]; [`FakeExternal`] only records the path.
pub trait ExternalPlayer {
    fn label(&self) -> &'static str;
    fn open(&self, path: &Path) -> Result<(), String>;
}

/// The recording fake: no process, no window, no portal.
#[derive(Default)]
pub struct FakeExternal {
    opened: Arc<Mutex<Vec<PathBuf>>>,
    /// Make `open` fail, to prove the toast path.
    pub fail: bool,
}

impl FakeExternal {
    /// A fake plus the shared list of paths it was asked to open.
    pub fn recording() -> (FakeExternal, Arc<Mutex<Vec<PathBuf>>>) {
        let opened = Arc::new(Mutex::new(Vec::new()));
        (
            FakeExternal {
                opened: Arc::clone(&opened),
                fail: false,
            },
            opened,
        )
    }

    pub fn opened(&self) -> Arc<Mutex<Vec<PathBuf>>> {
        Arc::clone(&self.opened)
    }
}

impl ExternalPlayer for FakeExternal {
    fn label(&self) -> &'static str {
        "fake external player"
    }

    fn open(&self, path: &Path) -> Result<(), String> {
        if self.fail {
            return Err("the fake player refused".into());
        }
        if let Ok(mut opened) = self.opened.lock() {
            opened.push(path.to_path_buf());
        }
        Ok(())
    }
}

/// The real handoff: `xdg-open` with the saved file. `xdg-open` returns once the
/// desktop has launched (or chosen) the player, so the UI thread is not left
/// waiting on the film.
pub struct SystemExternal;

impl SystemExternal {
    /// The binary's handoff. Panics under the test harness by design.
    pub fn new() -> SystemExternal {
        refuse_in_tests();
        SystemExternal
    }
}

/// The same second line of defence as the picker and the audio sink.
#[allow(clippy::panic)] // The one permitted panic: a seam guard, like the picker's.
fn refuse_in_tests() {
    if crate::attachment::picker::tests_active() || crate::settings::tooling_run() {
        panic!(
            "SystemExternal must never be constructed or run in tests or headless \
             runs; install media_video::FakeExternal instead"
        );
    }
}

impl ExternalPlayer for SystemExternal {
    fn label(&self) -> &'static str {
        "system player"
    }

    fn open(&self, path: &Path) -> Result<(), String> {
        refuse_in_tests();
        #[cfg(target_os = "linux")]
        let mut command = std::process::Command::new("xdg-open");
        #[cfg(target_os = "macos")]
        let mut command = std::process::Command::new("open");
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        return Err("Opening a clip in the system player is not wired on this platform".into());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let status = command
                .arg(path)
                .status()
                .map_err(|e| format!("Could not start the system player: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err("The system player could not open the clip".into())
            }
        }
    }
}

/// A video item's label line (`Video · 0:42`); empty for a still, whose header
/// line is its sender instead.
pub fn subtitle(item: &Item) -> String {
    if item.kind != Media::Video {
        return String::new();
    }
    let mut out = String::from(item.label());
    if let Some(ms) = item.duration_ms {
        out.push_str(" · ");
        out.push_str(&crate::timeline_media::duration_label(Some(ms)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Item {
        Item {
            id: "v1".into(),
            kind: Media::Video,
            aspect: 0.5625,
            photo: Some(2),
            spec: None,
            duration_ms: Some(42_000),
            caption: String::new(),
            sender: "Maya".into(),
        }
    }

    #[test]
    fn a_video_subtitle_carries_its_length() {
        assert_eq!(subtitle(&item()), "Video · 0:42");
        let mut sticker = item();
        sticker.kind = Media::Sticker;
        assert_eq!(subtitle(&sticker), "", "a still's line is its sender");
    }

    #[test]
    fn the_fake_external_player_records_a_path_and_can_refuse() {
        let (fake, opened) = FakeExternal::recording();
        fake.open(Path::new("/tmp/beeper-clip.mp4"))
            .expect("recorded");
        assert_eq!(
            opened.lock().map(|p| p.clone()).unwrap_or_default(),
            vec![PathBuf::from("/tmp/beeper-clip.mp4")]
        );
        let refusing = FakeExternal {
            fail: true,
            ..FakeExternal::default()
        };
        assert!(refusing.open(Path::new("/tmp/x.mp4")).is_err());
    }

    #[test]
    #[should_panic(expected = "SystemExternal must never be constructed")]
    fn the_real_external_player_refuses_the_test_harness() {
        crate::attachment::picker::note_test_harness();
        let _ = SystemExternal::new();
    }
}
