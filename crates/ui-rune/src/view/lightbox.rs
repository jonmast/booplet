//! The media lightbox: a photo, clip or sticker at full size, its gallery, and
//! the transport for the one that moves.
//!
//! `El::matched` flies the picture itself out of its bubble into this overlay and
//! back, so the overlay only fades (`motion::overlay_fade`); the picture keeps
//! `MatchedPhotoKey(message id)` in both places, and the bubble holds its slot
//! while the lightbox owns the picture (P2's `timeline_media::tile`).
//!
//! The overlay is one focusable modal. Its own `on_key` takes Escape (close) and
//! the arrows (gallery), which is why it takes focus when it opens: those keys
//! must not reach the timeline behind it. Every layer above it (the shortcut
//! sheet, settings, the wizard) dismisses through its own path, so Escape closes
//! exactly one layer — this one when it is the topmost.
//!
//! Zoom is `El::scale` and pan is `El::offset`, never a layout change: siblings
//! keep their places, the picture scales about its own centre, and the pan is
//! clamped to the zoomed overflow so the picture cannot be dragged out of its
//! stage.

use booplet_ui_model::model::Media;
use rune::{Color, El, Key, SurfaceFit, TextStyle, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    LightboxKey, MatchedPhotoKey, MediaCloseKey, MediaFilmKey, MediaFitKey, MediaNextKey,
    MediaPrevKey, MediaSaveKey, MediaStageKey, MediaThumbKey, MediaTitleKey, MediaZoomInKey,
    MediaZoomLabelKey, MediaZoomOutKey,
};
use crate::media_video::{self};
use crate::media_viewer::{Item, MediaMsg};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;

/// The gap the picture keeps from the window's edges (header and filmstrip).
const STAGE_INSET_X: f32 = 88.0;
const STAGE_INSET_Y: f32 = 128.0;
/// A thumbnail in the filmstrip.
const THUMB_W: f32 = 56.0;
const THUMB_H: f32 = 40.0;

fn send(s: &mut AppState, tx: &mut rune::Tx, msg: MediaMsg) {
    s.update(AppMsg::Media(msg), tx);
}

/// The overlay.
pub fn lightbox(s: &AppState, sk: &Skin, w: f32, h: f32, max_bubble: f32) -> El {
    let Some(item) = s.viewer.current().cloned() else {
        return el();
    };
    let total = s.viewer.items.len();
    let index = s.viewer.at;
    let (pw, ph) = fit_box(w, h, item.aspect);
    let zoom = s.viewer.zoom.max(1.0);
    let overflow = [
        (pw * (zoom - 1.0) / 2.0).max(0.0),
        (ph * (zoom - 1.0) / 2.0).max(0.0),
    ];
    let pan = [
        s.viewer.pan[0].clamp(-overflow[0], overflow[0]),
        s.viewer.pan[1].clamp(-overflow[1], overflow[1]),
    ];

    let mut root = col()
        .key(LightboxKey::raw().as_str())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(0.82))
        .backdrop_blur(18.0)
        .focusable(true)
        .on_key(|s: &mut AppState, e: &rune::KeyEvent, tx: &mut rune::Tx| lightbox_key(s, e, tx))
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| {
            s.quiet(AppMsg::Media(MediaMsg::Close))
        });

    root = root.child(header(s, &item, index, total));
    root = root.child(stage(s, sk, &item, pw, ph, zoom, pan, max_bubble, total, w));
    for extra in footer(s, sk, &item) {
        root = root.child(extra);
    }
    if total > 1 {
        root = root.child(filmstrip(s, total, w));
    }
    root
}

/// The fit box for `aspect` inside the stage's inset.
pub fn fit_box(w: f32, h: f32, aspect: f32) -> (f32, f32) {
    let max_w = (w - STAGE_INSET_X).max(120.0);
    let max_h = (h - STAGE_INSET_Y).max(120.0);
    let aspect = aspect.clamp(0.2, 2.5);
    let mut pw = max_w;
    let mut ph = pw * aspect;
    if ph > max_h {
        ph = max_h;
        pw = ph / aspect;
    }
    (pw.round(), ph.round())
}

fn header(s: &AppState, item: &Item, index: usize, total: usize) -> El {
    let close = round_button(
        MediaCloseKey::raw().as_str(),
        "✕",
        "Close  ·  Esc",
        |s, tx| send(s, tx, MediaMsg::Close),
    );
    let subtitle = if item.caption.is_empty() {
        if item.is_video() {
            media_video::subtitle(item)
        } else {
            item.sender.clone()
        }
    } else {
        format!("{} · {}", item.sender, item.caption)
    };
    let title = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .child(
            text(format!("{}  ·  {} of {}", item.label(), index + 1, total))
                .key(MediaTitleKey::raw().as_str())
                .font(TextStyle::new(13.0, 650.0))
                .color(Color::WHITE),
        )
        .child(
            text(subtitle)
                .font(TextStyle::new(10.5, 400.0))
                .color(Color::WHITE.alpha(0.62))
                .truncate_middle(),
        );

    let mut controls = row().gap(4.0).items_center();
    if !item.is_video() {
        controls = controls
            .child(round_button(
                MediaZoomOutKey::raw().as_str(),
                "−",
                "Zoom out",
                |s, tx| send(s, tx, MediaMsg::Zoom(1.0 / 1.25)),
            ))
            .child(
                el().key(MediaFitKey::raw().as_str())
                    .h(28.0)
                    .px(10.0)
                    .radius(14.0)
                    .hover(Color::WHITE.alpha(0.12))
                    .center()
                    .press_scale(0.96)
                    .tip("Zoom to fit")
                    .button()
                    .on_press_tx(|s: &mut AppState, tx: &mut rune::Tx| send(s, tx, MediaMsg::Fit))
                    .child(
                        text(if s.viewer.zoom <= 1.001 {
                            "Fit".to_string()
                        } else {
                            format!("{:.0}%", s.viewer.zoom * 100.0)
                        })
                        .key(MediaZoomLabelKey::raw().as_str())
                        .font(TextStyle::new(11.0, 600.0).features("'tnum' 1"))
                        .color(Color::WHITE.alpha(0.9)),
                    ),
            )
            .child(round_button(
                MediaZoomInKey::raw().as_str(),
                "+",
                "Zoom in",
                |s, tx| send(s, tx, MediaMsg::Zoom(1.25)),
            ));
    }
    if item.has_bytes() {
        controls = controls.child(round_button(
            MediaSaveKey::raw().as_str(),
            "⤓",
            "Save to Downloads",
            |s, tx| send(s, tx, MediaMsg::Save),
        ));
    }

    row()
        .w_full()
        .items_center()
        .gap(10.0)
        .px(14.0)
        .py(4.0)
        .child(close)
        .child(title)
        .child(controls)
}

fn round_button(
    key: &str,
    glyph: &str,
    label: &str,
    on_press: fn(&mut AppState, &mut rune::Tx),
) -> El {
    el().key(key)
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(Color::WHITE.alpha(0.10))
        .hover(Color::WHITE.alpha(0.18))
        .center()
        .press_scale(0.92)
        .tip(label)
        .button()
        .on_press_tx(on_press)
        .child(
            text(glyph.to_string())
                .font(TextStyle::new(13.0, 600.0))
                .color(Color::WHITE.alpha(0.92))
                .a11y_hidden(),
        )
}

#[allow(clippy::too_many_arguments)]
fn stage(
    s: &AppState,
    sk: &Skin,
    item: &Item,
    pw: f32,
    ph: f32,
    zoom: f32,
    pan: [f32; 2],
    max_bubble: f32,
    total: usize,
    window_w: f32,
) -> El {
    let picture = el()
        .key(MatchedPhotoKey::new(&item.id).as_str())
        .matched(MatchedPhotoKey::new(&item.id).as_str())
        .origin(0.5, 0.5)
        .w(pw)
        .h(ph)
        .radius(12.0)
        .clip_rounded(12.0)
        .shadow(26.0, 70.0, Color::BLACK.alpha(0.6))
        .scale(zoom)
        .offset(pan[0], pan[1])
        .on_drag(
            |s: &mut AppState, d: &mut rune::Drag, tx: &mut rune::Tx| match d.phase {
                rune::Phase::Down => s.update(AppMsg::Media(MediaMsg::DragStart), tx),
                rune::Phase::Move => {
                    s.update(AppMsg::Media(MediaMsg::Pan { dx: d.dx, dy: d.dy }), tx)
                }
                rune::Phase::Up => s.update(AppMsg::Media(MediaMsg::DragEnd), tx),
            },
        )
        .child(picture(s, sk, item, pw, ph, max_bubble));

    // The arrows are the stage's own children, before the picture in paint order:
    // a picture flying out of its bubble flies *over* them.
    let mut stage = el()
        .key(MediaStageKey::raw().as_str())
        .grow(1.0)
        .w_full()
        .clip_rounded(0.0)
        .center();
    if total > 1 {
        stage = stage
            .child(
                el().absolute(8.0, 0.0)
                    .h_full()
                    .w(44.0)
                    .center()
                    .child(round_button(
                        MediaPrevKey::raw().as_str(),
                        "‹",
                        "Previous",
                        |s, tx| send(s, tx, MediaMsg::Step(-1)),
                    )),
            )
            .child(
                el().absolute((window_w - 52.0).max(52.0), 0.0)
                    .h_full()
                    .w(44.0)
                    .center()
                    .child(round_button(
                        MediaNextKey::raw().as_str(),
                        "›",
                        "Next",
                        |s, tx| send(s, tx, MediaMsg::Step(1)),
                    )),
            );
    }
    stage.child(picture)
}

/// Under the stage: the video fallback card, the transport for a clip that plays
/// here, or the HEIC note. Empty when the picture explains itself.
fn footer(s: &AppState, sk: &Skin, item: &Item) -> Vec<El> {
    let mut out = Vec::new();
    if item.is_video() {
        if media_video::plays_here(s) {
            out.push(
                row()
                    .w_full()
                    .justify_center()
                    .child(media_video::transport(s, item, sk)),
            );
        } else {
            out.push(
                row()
                    .w_full()
                    .justify_center()
                    .child(media_video::fallback(s, item, sk)),
            );
        }
    }
    if let Some(line) = s.viewer.still.as_ref().and_then(crate::media_heic::note) {
        out.push(
            row().w_full().justify_center().child(
                el().max_w(560.0)
                    .px(12.0)
                    .py(6.0)
                    .radius(12.0)
                    .fill(Color::BLACK.alpha(0.45))
                    .child(
                        text(line)
                            .font(TextStyle::new(11.0, 500.0))
                            .color(Color::WHITE.alpha(0.85))
                            .wrap(),
                    ),
            ),
        );
    }
    out
}

/// The picture itself: decoded texture, mock photo, emoji sticker, or a
/// placeholder in the photo's own colours.
fn picture(s: &AppState, sk: &Skin, item: &Item, pw: f32, ph: f32, max_bubble: f32) -> El {
    if item.is_video()
        && let Some(player) = s.viewer.player()
        && s.viewer.player_ready()
    {
        return el().w(pw).h(ph).child(
            el().absolute(0.0, 0.0)
                .size(pw, ph)
                .video(player, SurfaceFit::Fit),
        );
    }
    if let Some(pixels) = s
        .viewer
        .pixels()
        .or_else(|| {
            item.spec.as_ref().and_then(|spec| {
                s.media_pixels(&spec.cache_key(crate::media_live::bubble_px(
                    max_bubble,
                    crate::media_live::REQUEST_SCALE,
                )))
            })
        })
        .or_else(|| s.viewer.thumb_pixels(item))
    {
        let out = el().w(pw).h(ph).pixels_fit(pixels, SurfaceFit::Fit);
        return if item.is_video() {
            out.child(play_badge(pw.min(ph) * 0.12, Color::BLACK.alpha(0.34)))
                .child(duration_chip(item, pw, ph))
        } else {
            out
        };
    }
    if let Some(emoji) = emoji_sticker(item) {
        return el().w(pw).h(ph).center().child(
            text(emoji)
                .font(TextStyle::new((ph * 0.58).min(pw * 0.58), 400.0))
                .color(sk.text)
                .rotate(-0.04),
        );
    }
    // No bytes yet (or a build without a HEIC decoder): the photo's own blurred
    // colours, at full size, with a camera glyph — never a black rectangle.
    let tint = item
        .spec
        .as_ref()
        .and_then(|spec| spec.blurhash.as_deref())
        .and_then(crate::timeline_blurhash::average)
        .unwrap_or_else(|| crate::theme::avatar_color(crate::util::hash64(&item.id), sk.dark));
    let mut plate = el()
        .w(pw)
        .h(ph)
        .gradient(
            tint.mix(Color::BLACK, 0.30).alpha(0.94),
            tint.mix(Color::BLACK, 0.62).alpha(0.94),
        )
        .center();
    if !item.is_video() {
        plate = plate.child(
            text("▣")
                .font(TextStyle::new(pw.min(ph) * 0.13, 500.0))
                .color(Color::WHITE.alpha(0.85))
                .a11y_hidden(),
        );
    }
    if item.is_video() {
        plate
            .child(play_badge(pw.min(ph) * 0.11, Color::BLACK.alpha(0.38)))
            .child(duration_chip(item, pw, ph))
    } else if item.spec.as_ref().is_some_and(|spec| {
        spec.mimetype
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains("hei"))
    }) {
        // A HEIC still with no decoder says which format it is.
        plate.child(
            el().absolute((pw - 44.0).max(0.0), 8.0)
                .h(18.0)
                .px(6.0)
                .radius(9.0)
                .fill(Color::BLACK.alpha(0.5))
                .center()
                .child(
                    text("HEIC")
                        .font(TextStyle::new(9.5, 700.0))
                        .color(Color::WHITE.alpha(0.95)),
                ),
        )
    } else {
        plate
    }
}

fn emoji_sticker(item: &Item) -> Option<String> {
    if item.kind != Media::Sticker || item.photo.is_some() || item.spec.is_some() {
        return None;
    }
    let body = item.caption.trim();
    (!body.is_empty() && body.chars().count() <= 4).then(|| body.to_string())
}

fn play_badge(size: f32, fill: Color) -> El {
    el().absolute(0.0, 0.0).w_full().h_full().center().child(
        el().size(size, size)
            .radius(size / 2.0)
            .fill(fill)
            .center()
            .child(
                text("▶")
                    .font(TextStyle::new(size * 0.36, 600.0))
                    .color(Color::WHITE)
                    .a11y_hidden(),
            ),
    )
}

fn duration_chip(item: &Item, pw: f32, ph: f32) -> El {
    let Some(ms) = item.duration_ms else {
        return el();
    };
    el().absolute((pw - 56.0).max(0.0), (ph - 26.0).max(0.0))
        .h(18.0)
        .px(6.0)
        .radius(9.0)
        .fill(Color::BLACK.alpha(0.5))
        .center()
        .child(
            text(crate::timeline_media::duration_label(Some(ms)))
                .font(TextStyle::new(10.0, 600.0))
                .color(Color::WHITE),
        )
}

/// The filmstrip. A narrow window shows a window of thumbnails around the
/// current one instead of clipping the ends (seven thumbs at 400 pt do not fit).
fn filmstrip(s: &AppState, total: usize, window_w: f32) -> El {
    let (first, last) = crate::media_viewer::strip_range(total, s.viewer.at, window_w);
    let mut strip = row()
        .key(MediaFilmKey::raw().as_str())
        .w_full()
        .h(THUMB_H + 10.0)
        .justify_center()
        .items_center()
        .gap(crate::media_viewer::FILM_GAP_PT)
        .py(4.0);
    if first > 0 {
        strip = strip.child(more_thumbs(first));
    }
    for index in first..last {
        let Some(item) = s.viewer.items.get(index) else {
            continue;
        };
        let active = index == s.viewer.at;
        let key = MediaThumbKey::new(&item.id);
        let mut thumb = el()
            .key(key.as_str())
            .size(THUMB_W, THUMB_H)
            .radius(7.0)
            .clip_rounded(7.0)
            .border(
                if active { 2.0 } else { 1.0 },
                if active {
                    Color::WHITE
                } else {
                    Color::WHITE.alpha(0.25)
                },
            )
            .press_scale(0.95)
            .tip(format!("{} {}", item.label(), index + 1))
            .button()
            .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                send(s, tx, MediaMsg::Thumb(index))
            });
        let tint = item
            .spec
            .as_ref()
            .and_then(|spec| spec.blurhash.as_deref())
            .and_then(crate::timeline_blurhash::average)
            .unwrap_or_else(|| crate::theme::avatar_color(crate::util::hash64(&item.id), true));
        // A real thumbnail, in order of what costs nothing new:
        //   1. a mock photo's pixels (already in memory),
        //   2. the timeline's bubble texture for the same blob (shared key, so a
        //      picture already on screen is never fetched twice),
        //   3. the viewer's own small strip texture, requested on open,
        //   4. the blurhash/tint gradient while any of those is still coming.
        #[cfg(not(feature = "live"))]
        let thumb_pixels = item
            .photo
            .and_then(|index| s.photos.get(index.min(s.photos.len().saturating_sub(1))));
        #[cfg(feature = "live")]
        let thumb_pixels: Option<&rune::Pixels> = None;
        let thumb_pixels = thumb_pixels
            .or_else(|| item.bubble_key().and_then(|key| s.media_pixels(&key)))
            .or_else(|| s.viewer.thumb_pixels(item));
        thumb = thumb.child(match thumb_pixels {
            Some(pixels) => el()
                .key(crate::keys::MediaThumbImageKey::new(&item.id).as_str())
                .transition(motion::overlay_fade())
                .size(THUMB_W, THUMB_H)
                .pixels_fit(pixels, SurfaceFit::Fill),
            None => el()
                .size(THUMB_W, THUMB_H)
                .gradient(tint.alpha(0.9), tint.alpha(0.55)),
        });
        if item.is_video() {
            thumb = thumb.child(
                el().absolute(0.0, 0.0)
                    .size(THUMB_W, THUMB_H)
                    .center()
                    .child(
                        text("▶")
                            .font(TextStyle::new(12.0, 600.0))
                            .color(Color::WHITE)
                            .a11y_hidden(),
                    ),
            );
        }
        strip = strip.child(thumb);
    }
    if last < total {
        strip = strip.child(more_thumbs(total - last));
    }
    strip
}

/// `+3` where the filmstrip is trimmed, so the count is still honest.
fn more_thumbs(count: usize) -> El {
    el().h(THUMB_H)
        .px(7.0)
        .radius(7.0)
        .fill(Color::WHITE.alpha(0.08))
        .center()
        .tip(format!("{count} more"))
        .child(
            text(format!("+{count}"))
                .font(TextStyle::new(10.5, 600.0))
                .color(Color::WHITE.alpha(0.7)),
        )
}

/// The overlay's keys: Escape closes it, arrows walk the gallery, +/- zoom.
fn lightbox_key(s: &mut AppState, e: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
    match &e.key {
        Key::Escape => send(s, tx, MediaMsg::Close),
        Key::Left | Key::Up => send(s, tx, MediaMsg::Step(-1)),
        Key::Right | Key::Down => send(s, tx, MediaMsg::Step(1)),
        Key::Home => send(s, tx, MediaMsg::Thumb(0)),
        Key::End => {
            let last = s.viewer.items.len().saturating_sub(1);
            send(s, tx, MediaMsg::Thumb(last))
        }
        Key::Text(t) => match t.chars().next() {
            Some('+') | Some('=') => send(s, tx, MediaMsg::Zoom(1.25)),
            Some('-') | Some('_') => send(s, tx, MediaMsg::Zoom(1.0 / 1.25)),
            Some('0') => send(s, tx, MediaMsg::Fit),
            _ => return false,
        },
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portrait_fits_the_stage_height_and_a_panorama_its_width() {
        let (w, h) = fit_box(1200.0, 800.0, 1.5);
        assert!(h <= 800.0 - STAGE_INSET_Y + 1.0, "portrait: {h}");
        assert!((w / h - 1.0 / 1.5).abs() < 0.02);
        let (pw, ph) = fit_box(1200.0, 800.0, 0.5625);
        assert!(pw <= 1200.0 - STAGE_INSET_X + 1.0);
        assert!((pw / ph - 16.0 / 9.0).abs() < 0.02, "{pw}x{ph}");
    }
}
