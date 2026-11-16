//! Three deterministic procedural photos for the mock timeline.
//!
//! Real `Pixels` through Rune's GPU image path (the same path a decoded JPEG
//! takes), so the snapshots exercise texture upload and the lightbox's
//! `matched` flight. The live backend supplies decoded media instead (package
//! P8); this module is mock-only.

use rune::Pixels;

use beeper_lite_ui_model::mock::PHOTO_RATIO;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn srgb(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// A synthetic photo: sky gradient, sun with a glow, a horizon and shaded
/// ground. Reads as a photograph at bubble size, is deterministic, and costs
/// ~10 ms for the set.
fn photo(w: u32, h: u32, kind: usize) -> Pixels {
    let rgba = photo_rgba(w, h, kind);
    let p = Pixels::new();
    p.set(w, h, rgba);
    p
}

/// The same photo as straight RGBA8, for the PNG the lightbox's Save writes.
fn photo_rgba(w: u32, h: u32, kind: usize) -> Vec<u8> {
    // sky top, sky at the horizon, ground, sun, sun x (0..1).
    let (top, low, ground, sun, sx) = match kind {
        0 => (
            [0.10, 0.13, 0.30],
            [0.98, 0.55, 0.30],
            [0.09, 0.08, 0.14],
            [1.0, 0.92, 0.72],
            0.68,
        ),
        1 => (
            [0.28, 0.55, 0.68],
            [0.78, 0.90, 0.86],
            [0.05, 0.22, 0.20],
            [1.0, 0.99, 0.88],
            0.32,
        ),
        _ => (
            [0.42, 0.52, 0.72],
            [1.0, 0.86, 0.55],
            [0.55, 0.36, 0.18],
            [1.0, 0.95, 0.75],
            0.50,
        ),
    };
    let ar = w as f32 / h as f32;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            let horizon = 0.56 + 0.035 * (u * 5.5 + kind as f32 * 1.7).sin();
            let mut c = if v < horizon {
                let t = (v / horizon).powf(1.7);
                mix(top, low, t)
            } else {
                let t = ((v - horizon) / (1.0 - horizon)).powf(1.25);
                mix(ground, [0.03, 0.03, 0.05], t * 0.85)
            };
            // Sun: a disc with a wide falloff, squashed to the picture's aspect.
            let d = (((u - sx) * ar).powi(2) + (v - horizon * 0.66).powi(2)).sqrt();
            let glow = (1.0 - d / 0.42).clamp(0.0, 1.0).powf(2.4);
            let disc = (1.0 - d / 0.045).clamp(0.0, 1.0).powf(0.5);
            c = mix(c, sun, (glow * 0.55).min(0.95));
            c = mix(c, sun, disc);
            // A brighter band right on the horizon (haze / water line).
            let band = (1.0 - ((v - horizon).abs() / 0.006)).clamp(0.0, 1.0);
            c = mix(
                c,
                [1.0, 0.97, 0.90],
                band * 0.35 * if kind == 1 { 0.4 } else { 1.0 },
            );
            rgba.extend([srgb(c[0]), srgb(c[1]), srgb(c[2]), 255]);
        }
    }
    rgba
}

/// A 3:2 dusk, a 3:4 portrait and a 16:9 panorama — the shapes the bubble
/// layout and the lightbox must handle.
pub fn photos() -> Vec<Pixels> {
    vec![photo(600, 400, 0), photo(420, 560, 1), photo(640, 360, 2)]
}

/// The full-size version of a photo, for the lightbox and for Save. The bubble's
/// copy is 600 px wide (a timeline draws a third of the window); a viewer fills
/// it, so it needs the real thing.
pub fn detail(index: usize) -> Pixels {
    let (w, h) = detail_size(index);
    photo(w, h, index.min(2))
}

/// The pixels Save writes: the same full-size photo as RGBA8.
pub fn save_rgba(index: usize) -> (u32, u32, Vec<u8>) {
    let (w, h) = detail_size(index);
    (w, h, photo_rgba(w, h, index.min(2)))
}

/// Height / width of the full-size photo, the form the viewer's fit box takes.
pub fn aspect(index: usize) -> f32 {
    let (w, h) = detail_size(index);
    if w == 0 { 1.0 } else { h as f32 / w as f32 }
}

fn detail_size(index: usize) -> (u32, u32) {
    match index.min(2) {
        0 => (1200, 800),
        1 => (840, 1120),
        _ => (1280, 720),
    }
}

pub fn ratio(index: usize) -> f32 {
    PHOTO_RATIO[index.min(PHOTO_RATIO.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_size_photo_keeps_its_ratio_and_has_pixels() {
        for index in 0..3 {
            let (w, h) = detail_size(index);
            assert_eq!((w, h), detail(index).size());
            let (rw, rh, rgba) = save_rgba(index);
            assert_eq!((rw, rh), (w, h));
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            let ratio = h as f32 / w as f32;
            assert!((ratio - ratio_of(index)).abs() < 0.01);
            assert!(rgba.chunks_exact(4).all(|px| px[3] == 255), "opaque");
        }
    }

    fn ratio_of(index: usize) -> f32 {
        let (w, h) = detail_size(index);
        h as f32 / w as f32
    }
}
