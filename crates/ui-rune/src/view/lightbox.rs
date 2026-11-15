//! The photo lightbox. `El::matched` flies the picture itself out of its bubble
//! into this overlay and back; the overlay only fades.

use rune::{Color, El, TextStyle, SurfaceFit, col, el, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{LightboxKey, MatchedPhotoKey};
use crate::motion;
use crate::theme::Skin;

pub fn lightbox(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let id = s.lightbox.clone().unwrap_or_default();
    let msg = s.timeline.iter().find(|m| m.id == id);
    let index = msg
        .and_then(|m| m.photo)
        .unwrap_or(0)
        .min(s.photos.len().saturating_sub(1));
    let ratio = beeper_lite_ui_model::mock::PHOTO_RATIO
        .get(index)
        .copied()
        .unwrap_or(1.0);
    let (mut pw, mut ph) = (w - 120.0, h - 160.0);
    if pw / ph > ratio {
        pw = ph * ratio;
    } else {
        ph = pw / ratio;
    }
    let picture = el()
        .key(MatchedPhotoKey::new(&id))
        .matched(MatchedPhotoKey::new(&id))
        .w(pw.round())
        .h(ph.round())
        .radius(14.0)
        .clip_rounded(14.0)
        .shadow(24.0, 70.0, Color::BLACK.alpha(0.65))
        .pixels_fit(&s.photos[index], SurfaceFit::Fit);
    col()
        .key(LightboxKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(0.72))
        .backdrop_blur(14.0)
        .center()
        .gap(12.0)
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| s.quiet(AppMsg::CloseLightbox))
        .child(picture)
        .child(
            text(msg.map(|m| m.body.clone()).unwrap_or_default())
                .font(TextStyle::new(12.5, 400.0))
                .color(sk.text.alpha(0.9)),
        )
}
