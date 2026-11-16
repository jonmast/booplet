//! Video in the lightbox: the poster frame, the transport, and an honest fallback.
//!
//! The brief rules out GStreamer and this crate has no video decoder, so a clip's
//! *pixels* come from the poster the bridge sent (the same texture the bubble
//! shows). Two things can still happen with the moving picture:
//!
//! * **A saved clip plays in place** where Rune has a media backend (macOS,
//!   Windows): [`crate::media_viewer`] hands the saved file to `rune::Player`,
//!   and this module draws it with `El::video` plus a transport bound to the
//!   player's own clock.
//! * **Everywhere else** (Linux today — Rune's player reports `Failed` and the
//!   brief forbids an alternative) the panel says so in one line and offers
//!   Save, which writes the file next to the user's other downloads so it can be
//!   opened in their own player. That is the "open externally" half: the port
//!   never launches a process and never opens a portal from a test.
//!
//! The panel is also where a video's length lives, so a clip reads as a clip even
//! with no decoder.

use beeper_lite_ui_model::model::Media;
use rune::{Color, El, TextStyle, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{MediaPanelSaveKey, MediaSeekKey, MediaVideoPlayKey};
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
                .label(if playing { "Pause clip" } else { "Play clip" })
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
                "No GStreamer and no decoder in this port. Save the clip and open it in your \
                 video player — on macOS and Windows it plays here instead.",
            )
            .font(TextStyle::new(11.0, 400.0))
            .color(Color::WHITE.alpha(0.72))
            .wrap()
            .max_w(420.0),
        );
    if let Some(name) = saved {
        card = card.child(
            text(format!("Saved {name}"))
                .font(TextStyle::new(11.0, 500.0))
                .color(Color::WHITE.alpha(0.9)),
        );
    } else if item.has_bytes() {
        card = card.child(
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
    }
    card
}

/// Whether the lightbox should draw the player instead of the poster.
pub fn plays_here(s: &AppState) -> bool {
    s.viewer.player_ready()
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
}
