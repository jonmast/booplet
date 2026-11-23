//! Stickers: an image with no bubble, and never a blank box.
//!
//! A sticker is the one bubble variant with no chrome — no fill, no sender line,
//! no meta. That makes a *failure* look like a hole in the conversation, so every
//! state has an answer: the decoded texture when the bytes arrived, the reserved
//! box with its blurhash colours and a `STICKER` chip while they are on their
//! way, the emoji at poster size for a Unicode sticker, and the sticker's caption
//! for anything else (an unsupported format, a sticker from a bridge that sent no
//! image).
//!
//! All four states are pressable and open the same lightbox as a photo, so a
//! sticker can be looked at full size and saved.

use booplet_ui_model::model::{Media, Msg};
use rune::{Color, El, TextStyle, col, el, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{MatchedPhotoKey, MediaKey};
use crate::theme::Skin;

/// The square a sticker draws in.
pub const STICKER_BOX: f32 = 132.0;

/// Whether the row is a sticker with a picture (a texture or a mock photo).
fn pictographic(_s: &AppState, msg: &Msg) -> bool {
    msg.photo.is_some() || msg.media_spec.is_some()
}

/// An emoji sticker: a short body and no image. Drawn from the colour emoji font.
fn emoji_body(msg: &Msg) -> Option<String> {
    let body = msg.body.trim();
    if body.is_empty() || body.chars().count() > 4 {
        return None;
    }
    let pictographic = msg
        .body
        .trim()
        .chars()
        .any(|c| !c.is_ascii() && !c.is_alphanumeric());
    pictographic.then(|| body.to_string())
}

/// The sticker's own body: picture, emoji or a labelled card.
pub fn bubble(s: &AppState, msg: &Msg, sk: &Skin) -> El {
    let open_id = msg.id.clone();
    let opened = s.lightbox.as_deref() == Some(msg.id.as_str());
    let label = "Sticker";
    let press = move |s: &mut AppState, tx: &mut rune::Tx| {
        s.update(
            AppMsg::Media(crate::media_viewer::MediaMsg::Open(open_id.clone())),
            tx,
        )
    };

    if pictographic(s, msg) {
        let ratio = {
            #[cfg(not(feature = "live"))]
            {
                match msg.photo {
                    Some(index) => crate::photos::aspect(index),
                    None => crate::timeline_media::aspect_of(msg),
                }
            }
            #[cfg(feature = "live")]
            {
                crate::timeline_media::aspect_of(msg)
            }
        }
        .max(0.6);
        let (w, h) = crate::timeline_media::single_box(ratio.min(1.6), STICKER_BOX + 16.0);
        let (w, h) = (w.max(96.0), h.max(96.0));
        if opened {
            // The picture flew to the lightbox; keep its slot so the row holds.
            return el().size(w, h);
        }
        // A mock photo is its own pixels; a live sticker is decoded when the bytes
        // arrive. Either way the chip is only for a sticker still on its way.
        let decoded = msg.photo.is_some() || s.bubble_image(msg, STICKER_BOX + 16.0).is_some();
        let body = el()
            .w(w)
            .h(h)
            .rotate(-0.015)
            .shadow(
                10.0,
                18.0,
                Color::BLACK.alpha(if sk.dark { 0.45 } else { 0.22 }),
            )
            .child(crate::timeline_media::picture(
                s,
                msg,
                w,
                h,
                12.0,
                sk,
                sk.dim,
                STICKER_BOX + 16.0,
            ));
        let mut out = el()
            .key(MediaKey::new(format!("{}-0", msg.id)).as_str())
            .matched(MatchedPhotoKey::new(&msg.id))
            .size(w, h)
            .center()
            .press_scale(0.97)
            .focusable(false)
            .label(label)
            .on_press_tx(press)
            .child(body);
        if !decoded {
            // Nothing has arrived yet: name the format instead of leaving a hole.
            out = out.child(
                el().absolute(6.0, h - 22.0)
                    .h(16.0)
                    .px(6.0)
                    .radius(8.0)
                    .fill(Color::BLACK.alpha(0.42))
                    .center()
                    .child(
                        text("STICKER")
                            .font(TextStyle::new(8.5, 700.0))
                            .color(Color::WHITE.alpha(0.95)),
                    ),
            );
        }
        return out;
    }

    if let Some(emoji) = emoji_body(msg) {
        if opened {
            return el().size(STICKER_BOX, STICKER_BOX);
        }
        return el()
            .key(MediaKey::new(format!("{}-0", msg.id)).as_str())
            .size(STICKER_BOX, STICKER_BOX)
            .center()
            .press_scale(0.96)
            .focusable(false)
            .label(label)
            .on_press_tx(press)
            .child(
                text(emoji)
                    .font(TextStyle::new(96.0, 400.0))
                    .color(sk.text)
                    .rotate(-0.06),
            );
    }

    // A sticker we cannot draw: a folded card with its label, not an empty bubble.
    let caption = if msg.body.trim().is_empty() {
        "Sticker".to_string()
    } else {
        msg.body.trim().to_string()
    };
    if opened {
        return el().size(STICKER_BOX, STICKER_BOX);
    }
    el().key(MediaKey::new(format!("{}-0", msg.id)).as_str())
        .size(STICKER_BOX, STICKER_BOX)
        .center()
        .press_scale(0.97)
        .focusable(false)
        .label(label)
        .on_press_tx(press)
        .child(
            col()
                .size(STICKER_BOX - 16.0, STICKER_BOX - 16.0)
                .radius(18.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .shadow(8.0, 16.0, Color::BLACK.alpha(0.25))
                .center()
                .gap(4.0)
                .child(
                    text("STICKER")
                        .font(TextStyle::new(8.5, 700.0))
                        .color(sk.faint),
                )
                .child(
                    text(caption)
                        .font(TextStyle::new(11.5, 600.0))
                        .color(sk.dim)
                        .truncate_middle(),
                ),
        )
}

/// Whether `msg` is a sticker at all (the bubble path asks).
pub fn is_sticker(msg: &Msg) -> bool {
    msg.media == Media::Sticker
}

#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;

    fn sticker(body: &str) -> Msg {
        let mut msg = Msg::new("s1", "Maya", body, false, 1_700_000_000);
        msg.media = Media::Sticker;
        msg
    }

    #[test]
    fn an_emoji_sticker_is_text_and_a_caption_sticker_is_not() {
        assert_eq!(emoji_body(&sticker("🎉")).as_deref(), Some("🎉"));
        assert_eq!(emoji_body(&sticker("nice one")), None);
        assert_eq!(emoji_body(&sticker("")), None);
        // A four-glyph sticker is still a sticker.
        assert!(emoji_body(&sticker("🎉🎊🥳✨")).is_some());
    }

    #[test]
    fn a_sticker_with_a_photo_is_pictographic() {
        let mut msg = sticker("");
        assert!(!pictographic(&AppState::fixture(), &msg));
        msg.photo = Some(1);
        assert!(pictographic(&AppState::fixture(), &msg));
        assert!(is_sticker(&msg));
    }
}
