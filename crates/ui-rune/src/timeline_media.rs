//! Media bubbles: one image, a gallery grid, a video poster, a voice note, a
//! sticker and a file card.
//!
//! The mock carries procedural photos (`Msg::photo`); a live row carries a
//! [`MediaSpec`] whose bytes package P8/P6 fetch. Until a texture is available
//! both paths paint the same *reserved* box — an aspect-correct gradient with a
//! camera or play glyph — so a loading row never reflows the timeline and never
//! leaves a hole. Sizes come from the aspect, capped so a tall portrait or a
//! panorama cannot take the whole window.

use beeper_lite_ui_model::mock::PHOTO_RATIO;
use beeper_lite_ui_model::model::{Media, Msg};
use rune::{Color, El, TextStyle, SurfaceFit, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{MatchedPhotoKey, MediaKey};
use crate::theme::{Skin, avatar_color};

/// The widest a single image draws, even in a very wide window.
const MAX_IMAGE_W: f32 = 360.0;
/// The tallest a single image draws; a 3:4 portrait is cropped by the box.
const MAX_IMAGE_H: f32 = 340.0;
/// The smallest reserved height, so a 16:9 clip still shows a frame.
const MIN_IMAGE_H: f32 = 96.0;

/// Height / width for one message: the live spec's `info.w/h` when the backend
/// has it, else the mock photo's ratio.
pub fn aspect_of(msg: &Msg) -> f32 {
    if let Some(spec) = &msg.media_spec {
        return spec.aspect.clamp(0.2, 2.5);
    }
    match msg.photo {
        Some(index) => PHOTO_RATIO
            .get(index)
            .copied()
            .unwrap_or(1.0)
            .clamp(0.2, 2.5),
        None => 1.0,
    }
}

/// The box a single image reserves: `max_w` wide at its aspect, capped.
pub fn single_box(ratio: f32, max_w: f32) -> (f32, f32) {
    let w = (max_w * 0.92).min(MAX_IMAGE_W);
    let h = (w * ratio).clamp(MIN_IMAGE_H, MAX_IMAGE_H);
    let w = if h >= MAX_IMAGE_H { (MAX_IMAGE_H / ratio).min(w) } else { w };
    (w.round(), h.round())
}

/// The box a gallery reserves: `max_w` wide, a fixed share of it tall.
pub fn gallery_box(max_w: f32) -> (f32, f32) {
    let w = (max_w * 0.92).min(MAX_IMAGE_W + 60.0);
    (w.round(), (w * 0.72).round().min(320.0))
}

/// `0:12`, with an hour part only when it has one.
pub fn duration_label(ms: Option<u64>) -> String {
    let total = ms.unwrap_or(0) / 1000;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `880 B`, `12 KB`, `1.4 MB` — a file card's subtitle.
pub fn size_label(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} B")
    } else if b < KB * KB {
        format!("{:.0} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{:.2} GB", b / (KB * KB * KB))
    }
}

/// A seekable waveform: `n` amplitudes in `0.15..=1.0`, stable per message.
pub fn waveform(seed: u64, n: usize) -> Vec<f32> {
    (0..n)
        .map(|k| {
            // splitmix64's finalizer: two neighbouring message ids must not draw
            // the same bars, so the seed and the bar index are mixed apart.
            let mut x = seed
                .wrapping_add((k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
                .wrapping_add(0x2545_f491_4f6c_dd1d);
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^= x >> 31;
            let base = (x >> 40) as f32 / (1u32 << 24) as f32;
            // A slow swell, so a note reads as speech and not as noise.
            let swell = 0.55 + 0.45 * ((k as f32 / n.max(1) as f32) * 6.0).sin().abs();
            (0.15 + 0.85 * base * swell).clamp(0.12, 1.0)
        })
        .collect()
}

fn seed_of(id: &str) -> u64 {
    beeper_lite_ui_model::mock::hash64(id)
}

/// A photo, or the same box painted as a placeholder while the bytes load.
///
/// Order: the decoded texture the live media pipeline handed us (`AppState::
/// bubble_image`, keyed by `MediaSpec::cache_key`), then the mock's procedural
/// photo, then the event's own blurhash colours, then a neutral tint. The box is
/// always the photo's aspect, so nothing reflows when the bytes land.
fn picture(
    s: &AppState,
    msg: &Msg,
    w: f32,
    h: f32,
    radius: f32,
    sk: &Skin,
    dim: Color,
    max_w: f32,
) -> El {
    if let Some(image) = s.bubble_image(msg, max_w) {
        return el()
            .w(w)
            .h(h)
            .radius(radius)
            .clip_rounded(radius)
            .pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    let index = msg
        .photo
        .unwrap_or(0)
        .min(s.photos.len().saturating_sub(1));
    if msg.photo.is_some()
        && let Some(pixels) = s.photos.get(index)
    {
        return el()
            .w(w)
            .h(h)
            .radius(radius)
            .clip_rounded(radius)
            .pixels_fit(pixels, SurfaceFit::Fill);
    }
    let hash = msg
        .media_spec
        .as_ref()
        .and_then(|spec| spec.blurhash.as_deref())
        .and_then(crate::timeline_blurhash::average);
    let (top, bottom) = match hash {
        // A blurhash is the photo in miniature: its average colour, lightened at
        // the top and deepened at the bottom, reads as the blurred photo itself.
        Some(colour) => (
            colour.mix(Color::WHITE, 0.10).alpha(0.92),
            colour.mix(Color::BLACK, 0.22).alpha(0.92),
        ),
        None => {
            let tint = avatar_color(seed_of(&msg.id), sk.dark);
            (tint.alpha(0.85), tint.alpha(0.45))
        }
    };
    let mut tile = el()
        .w(w)
        .h(h)
        .radius(radius)
        .clip_rounded(radius)
        .gradient(top, bottom)
        .center()
        .child(photo_glyph(24.0, Color::WHITE.alpha(0.85), dim));
    // A HEIC has a decoder only in a `heic` build; saying which format it is
    // beats a placeholder that never explains itself.
    if is_heic(msg) {
        tile = tile.child(
            el()
                .absolute(6.0, h - 22.0)
                .h(16.0)
                .px(5.0)
                .radius(8.0)
                .fill(Color::BLACK.alpha(0.42))
                .center()
                .child(
                    text("HEIC")
                        .font(TextStyle::new(8.5, 700.0))
                        .color(Color::WHITE.alpha(0.92)),
                ),
        );
    }
    tile
}

/// The camera outline drawn on a placeholder (and behind a slow photo).
fn photo_glyph(size: f32, color: Color, dim: Color) -> El {
    let r = size * 0.16;
    el()
        .size(size, size * 0.8)
        .child(
            el()
                .size(size, size * 0.8)
                .radius(r)
                .border(1.6, color),
        )
        .child(
            el()
                .absolute(size * 0.5 - size * 0.16, size * 0.24 - size * 0.16)
                .size(size * 0.32, size * 0.32)
                .radius(size * 0.16)
                .border(1.6, color),
        )
        .child(
            el()
                .absolute(size * 0.18, size * 0.08)
                .size(size * 0.3, size * 0.14)
                .radius(size * 0.05)
                .fill(dim.alpha(0.5)),
        )
}

fn play_badge(size: f32, fill: Color, glyph: Color) -> El {
    el()
        .size(size, size)
        .radius(size / 2.0)
        .fill(fill)
        .shadow(2.0, 8.0, Color::BLACK.alpha(0.35))
        .center()
        .child(
            text("▶")
                .font(TextStyle::new(size * 0.36, 600.0))
                .color(glyph)
                .a11y_hidden(),
        )
}

/// One pressable tile. `matched` is set on the single image a lightbox open
/// corresponds to, so the `matched` flight has both halves.
fn tile(
    s: &AppState,
    msg: &Msg,
    key: MediaKey,
    w: f32,
    h: f32,
    radius: f32,
    sk: &Skin,
    dim: Color,
    matched: bool,
    max_w: f32,
) -> El {
    let open_id = msg.id.clone();
    let already_open = s.lightbox.as_deref() == Some(msg.id.as_str());
    if already_open {
        // The picture flew to the lightbox; keep its slot so the bubble holds.
        return el().w(w).h(h);
    }
    let video = msg.media == Media::Video;
    let mut body = picture(s, msg, w, h, radius, sk, dim, max_w);
    if video {
        body = el()
            .w(w)
            .h(h)
            .radius(radius)
            .clip_rounded(radius)
            .child(picture(s, msg, w, h, radius, sk, dim, max_w))
            .child(
                el()
                    .absolute(0.0, 0.0)
                    .size(w, h)
                    .center()
                    .child(play_badge(34.0, Color::BLACK.alpha(0.42), Color::WHITE)),
            )
            .child(
                el()
                    .absolute(w - 44.0, h - 22.0)
                    .h(16.0)
                    .px(5.0)
                    .radius(8.0)
                    .fill(Color::BLACK.alpha(0.5))
                    .center()
                    .child(
                        text(duration_label(msg.media_spec.as_ref().and_then(|m| m.duration_ms)))
                            .font(TextStyle::new(9.5, 600.0))
                            .color(Color::WHITE),
                    ),
            );
    }
    let mut out = el()
        .key(key.as_str())
        .w(w)
        .h(h)
        .radius(radius)
        .clip_rounded(radius)
        .press_scale(0.985)
        .fill(Color::TRANSPARENT)
        .label(if video { "Video" } else { "Photo" })
        .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
            s.update(AppMsg::OpenLightbox(open_id.clone()), tx)
        })
        .child(body);
    if matched {
        let key = MatchedPhotoKey::new(&msg.id);
        out = out.key(key.as_str()).matched(key);
    }
    out
}

/// The single-image bubble body (mock photo or reserved live tile).
pub fn single(s: &AppState, msg: &Msg, sk: &Skin, max_w: f32, mine: bool) -> El {
    let dim = if mine { Color::WHITE.alpha(0.8) } else { sk.dim };
    let (w, h) = single_box(aspect_of(msg), max_w);
    let key = MediaKey::new(format!("{}-0", msg.id));
    tile(s, msg, key, w, h, 12.0, sk, dim, true, max_w)
}

/// A gallery grid: 2 tiles side by side, 3 as one tall tile beside two stacked,
/// 4 as a 2×2. Every tile is pressable; the lightbox opens the tile's message.
pub fn gallery(s: &AppState, tiles: &[(usize, &Msg)], sk: &Skin, max_w: f32, mine: bool) -> El {
    let dim = if mine { Color::WHITE.alpha(0.8) } else { sk.dim };
    let (w, h) = gallery_box(max_w);
    let gap = 3.0;
    // Each cell is keyed by its message and its place in the grid (`0..n`), so
    // a test can name one cell and the key does not move when the run shifts.
    let cell = |ordinal: usize, msg: &Msg, tw: f32, th: f32, radius: f32| {
        tile(
            s,
            msg,
            MediaKey::new(format!("{}-{ordinal}", msg.id)),
            tw,
            th,
            radius,
            sk,
            dim,
            false,
            max_w,
        )
    };
    match tiles.len() {
        0 => el(),
        1 => match tiles.first() {
            Some((_, msg)) => cell(0, msg, w, h, 12.0),
            None => el(),
        },
        2 => {
            let tw = ((w - gap) / 2.0).round();
            let mut out = row().w(w).h(h).gap(gap);
            for (k, (_, msg)) in tiles.iter().enumerate() {
                out = out.child(cell(k, msg, tw, h, if k == 0 { 12.0 } else { 8.0 }));
            }
            out
        }
        3 => {
            let left_w = (w * 0.62).round();
            let right_w = (w - left_w - gap).round();
            let top_h = ((h - gap) / 2.0).round();
            let bottom_h = (h - top_h - gap).round();
            let mut right = col().w(right_w).h(h).gap(gap);
            for (k, (_, msg)) in tiles.iter().enumerate().skip(1) {
                right = right.child(cell(
                    k,
                    msg,
                    right_w,
                    if k == 1 { top_h } else { bottom_h },
                    8.0,
                ));
            }
            let mut out = row().w(w).h(h).gap(gap);
            if let Some((_, first)) = tiles.first() {
                out = out.child(cell(0, first, left_w, h, 12.0));
            }
            out.child(right)
        }
        _ => {
            let tw = ((w - gap) / 2.0).round();
            let th = ((h - gap) / 2.0).round();
            let mut top = row().w(w).h(th).gap(gap);
            let mut bottom = row().w(w).h((h - th - gap).round()).gap(gap);
            for (k, (_, msg)) in tiles.iter().enumerate().take(4) {
                let target = if k < 2 { &mut top } else { &mut bottom };
                *target = target.clone().child(cell(
                    k,
                    msg,
                    tw,
                    if k < 2 { th } else { (h - th - gap).round() },
                    8.0,
                ));
            }
            col().w(w).h(h).gap(gap).child(top).child(bottom)
        }
    }
}

/// A voice note: a play affordance, a waveform and the length.
pub fn voice(msg: &Msg, sk: &Skin, mine: bool) -> El {
    let fg = if mine { Color::WHITE } else { sk.text };
    let dim = if mine { Color::WHITE.alpha(0.72) } else { sk.dim };
    let bar = if mine {
        Color::WHITE.alpha(0.85)
    } else {
        sk.accent
    };
    let total = msg.media_spec.as_ref().and_then(|m| m.duration_ms).or(Some(12_000));
    let amps = waveform(seed_of(&msg.id), 25);
    let toast = |s: &mut AppState, _tx: &mut rune::Tx| {
        s.quiet(AppMsg::Toast(
            "Voice playback lands with the media package".into(),
        ))
    };
    row()
        .w_full()
        .h(34.0)
        .items_center()
        .gap(7.0)
        .child(
            el()
                .size(24.0, 24.0)
                .radius(12.0)
                .fill(if mine {
                    Color::WHITE.alpha(0.28)
                } else {
                    sk.accent.alpha(0.2)
                })
                .center()
                .press_scale(0.9)
                .label("Play voice message")
                .on_press_tx(toast)
                .child(
                    text("▶")
                        .font(TextStyle::new(9.0, 600.0))
                        .color(fg)
                        .a11y_hidden(),
                ),
        )
        .child(
            row()
                .key(crate::keys::VoiceWaveKey::new(&msg.id).as_str())
                .gap(2.0)
                .h(22.0)
                .items_center()
                .children(amps.into_iter().map(|a| {
                    el()
                        .w(2.0)
                        .h((4.0 + a * 16.0).round())
                        .radius(1.0)
                        .fill(bar.alpha(0.9))
                })),
        )
        .child(
            text(duration_label(total))
                .font(TextStyle::new(10.5, 500.0).features("'tnum' 1"))
                .color(dim),
        )
}

/// A file card: a document glyph, the name and a size.
pub fn file(msg: &Msg, sk: &Skin, mine: bool) -> El {
    let fg = if mine { Color::WHITE } else { sk.text };
    let dim = if mine { Color::WHITE.alpha(0.72) } else { sk.dim };
    let name = if msg.body.is_empty() {
        "file".to_string()
    } else {
        msg.body.clone()
    };
    let size = msg.media_spec.as_ref().and_then(|m| m.size);
    let subtitle = match size {
        Some(b) => format!("{} · {}", size_label(b), mime_short(&mime_hint(msg))),
        None => mime_short(&mime_hint(msg)),
    };
    let download = |s: &mut AppState, _tx: &mut rune::Tx| {
        s.quiet(AppMsg::Toast(
            "Downloads land with the media package".into(),
        ))
    };
    row()
        .w_full()
        .max_w(280.0)
        .gap(9.0)
        .items_center()
        .child(
            el()
                .size(32.0, 38.0)
                .radius(7.0)
                .fill(if mine {
                    Color::WHITE.alpha(0.16)
                } else {
                    sk.card
                })
                .border(1.0, if mine { Color::WHITE.alpha(0.3) } else { sk.border })
                .center()
                .child(
                    text("⤓")
                        .font(TextStyle::new(14.0, 600.0))
                        .color(fg)
                        .a11y_hidden(),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(name)
                        .font(TextStyle::new(12.5, 500.0))
                        .color(fg)
                        .truncate_middle(),
                )
                .child(
                    text(subtitle)
                        .font(TextStyle::new(10.5, 400.0))
                        .color(dim),
                ),
        )
        .child(
            el()
                .size(26.0, 26.0)
                .radius(13.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.92)
                .label("Save file")
                .on_press_tx(download)
                .child(
                    text("↓")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(dim)
                        .a11y_hidden(),
                ),
        )
}

/// A sticker: an image at sticker size with no bubble behind it. A sticker whose
/// bytes have not arrived keeps its box and says "Sticker", so it never reads as
/// an empty bubble; a mock sticker that carries an emoji draws it large.
pub fn sticker(s: &AppState, msg: &Msg, sk: &Skin) -> El {
    let body = msg.body.trim().to_string();
    let emoji = !body.is_empty() && body.chars().count() <= 4;
    let has_spec = msg.media_spec.is_some();
    if has_spec && !emoji {
        let (w, h) = single_box(aspect_of(msg).max(0.8), 148.0);
        let dim = sk.dim;
        return el()
            .w(w)
            .h(h)
            .child(picture(s, msg, w, h, 14.0, sk, dim, 148.0))
            .child(
                el()
                    .absolute(0.0, h - 22.0)
                    .h(16.0)
                    .px(6.0)
                    .radius(8.0)
                    .fill(Color::BLACK.alpha(0.42))
                    .center()
                    .child(
                        text("STICKER")
                            .font(TextStyle::new(8.5, 700.0))
                            .color(Color::WHITE.alpha(0.9)),
                    ),
            );
    }
    el()
        .size(116.0, 116.0)
        .center()
        .child(if emoji {
            // An emoji sticker draws from the colour emoji font, which is why the
            // family/ZWJ fix matters here too.
            text(body)
                .font(TextStyle::new(88.0, 400.0))
                .color(sk.text)
                .rotate(-0.06)
        } else {
            text(if body.is_empty() {
                "Sticker".to_string()
            } else {
                body
            })
            .font(TextStyle::new(12.0, 500.0))
            .color(sk.dim)
        })
}

/// `image/heic` → `HEIC`; anything unknown is a generic `file`.
fn mime_short(mime: &Option<String>) -> String {
    let Some(mime) = mime else {
        return "file".into();
    };
    let sub = mime.rsplit('/').next().unwrap_or(mime);
    let sub = sub.split([';', '+']).next().unwrap_or(sub);
    let sub = sub.trim();
    if sub.is_empty() {
        "file".into()
    } else {
        sub.to_ascii_uppercase()
    }
}

/// The MIME type the row knows, from the live spec. (`Media` alone cannot tell
/// a HEIC from a PNG.)
pub fn mime_hint(msg: &Msg) -> Option<String> {
    msg.media_spec.as_ref().and_then(|m| m.mimetype.clone())
}

/// Whether the row is a HEIC/HEIF still, by MIME type or by its container brand.
pub fn is_heic(msg: &Msg) -> bool {
    let mime = mime_hint(msg).unwrap_or_default().to_ascii_lowercase();
    mime.contains("heic") || mime.contains("heif") || mime.contains("heix")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tall_portrait_is_capped_and_a_panorama_keeps_its_width() {
        let (w, h) = single_box(3.0 / 4.0, 520.0);
        assert!(h <= MAX_IMAGE_H, "portrait capped: {h}");
        assert!(w <= MAX_IMAGE_W);
        let (pw, ph) = single_box(9.0 / 16.0, 520.0);
        assert!(ph < pw, "a 16:9 tile stays landscape");
        assert!(ph >= MIN_IMAGE_H);
    }

    #[test]
    fn duration_and_size_labels_read_like_beeper() {
        assert_eq!(duration_label(Some(12_000)), "0:12");
        assert_eq!(duration_label(Some(3_725_000)), "1:02:05");
        assert_eq!(duration_label(None), "0:00");
        assert_eq!(size_label(880), "880 B");
        assert_eq!(size_label(12 * 1024), "12 KB");
        assert_eq!(size_label(1_468_006), "1.4 MB");
    }

    #[test]
    fn a_waveform_is_stable_and_inside_its_band() {
        let a = waveform(42, 25);
        assert_eq!(a, waveform(42, 25));
        assert_ne!(a, waveform(43, 25));
        assert_eq!(a.len(), 25);
        assert!(a.iter().all(|v| (0.12..=1.0).contains(v)));
    }

    #[test]
    fn a_mime_type_becomes_a_short_badge() {
        assert_eq!(mime_short(&Some("image/heic".into())), "HEIC");
        assert_eq!(mime_short(&Some("video/mp4".into())), "MP4");
        assert_eq!(mime_short(&Some("application/pdf".into())), "PDF");
        assert_eq!(mime_short(&None), "file");
    }
}
