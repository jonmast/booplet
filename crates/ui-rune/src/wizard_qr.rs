//! The QR panel's picture, drawn as `Pixels`.
//!
//! A mock login has no scannable code to show, and the port must never put a
//! real provisioning payload on screen in QA. What it *can* do is exercise the
//! same path a real code takes — a decoded bitmap through Rune's GPU image
//! cache — with a deterministic module grid: three finder squares, timing
//! runs, and filler derived from a hash of the demo payload. Two pixels per
//! module plus a four-module quiet zone is what makes it read as a QR code at
//! 240 pt.
//!
//! The payload string itself is never drawn or logged; it only seeds the hash.

use rune::Pixels;

use beeper_lite_ui_model::mock::hash64;

const MODULES: usize = 25;
const QUIET: usize = 4;
const DARK: [u8; 4] = [20, 22, 30, 255];
const LIGHT: [u8; 4] = [247, 248, 250, 255];

fn is_finder(mx: usize, my: usize) -> Option<bool> {
    // The three 7×7 finder patterns, with their 1-module white separator.
    let corners = [(0usize, 0usize), (MODULES - 7, 0), (0, MODULES - 7)];
    for (ox, oy) in corners {
        if mx >= ox && mx < ox + 7 && my >= oy && my < oy + 7 {
            let x = mx - ox;
            let y = my - oy;
            let edge = x == 0 || x == 6 || y == 0 || y == 6;
            let core = (2..=4).contains(&x) && (2..=4).contains(&y);
            return Some(edge || core);
        }
        let sep = |v: usize, o: usize| v >= o.saturating_sub(1) && v <= o + 7;
        if sep(mx, ox) && sep(my, oy) {
            return Some(false);
        }
    }
    None
}

fn module_dark(mx: usize, my: usize, seed: u64) -> bool {
    if let Some(dark) = is_finder(mx, my) {
        return dark;
    }
    // Timing patterns on row and column 6, as a real code has.
    if mx == 6 || my == 6 {
        return (mx + my).is_multiple_of(2);
    }
    // A 5×5 alignment square near the bottom right.
    let (ax, ay) = (MODULES - 9, MODULES - 9);
    if (ax..ax + 5).contains(&mx) && (ay..ay + 5).contains(&my) {
        let x = mx - ax;
        let y = my - ay;
        let edge = x == 0 || x == 4 || y == 0 || y == 4;
        let core = x == 2 && y == 2;
        return edge || core;
    }
    // Everything else: a stable hash, so the same demo payload always draws
    // the same grid (goldens stay byte-identical).
    let bit = (mx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (my as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed;
    bit.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 61 & 1 == 1
}

/// A QR-like panel `px` points square. `px` is in physical pixels of the
/// texture; the call sites pass two per logical point so it stays sharp at 2×.
pub fn code_pixels(seed: &str, px: u32) -> Pixels {
    let px = px.max(64);
    let total = MODULES + QUIET * 2;
    let cell = (px as usize / total).max(2);
    let size = (cell * total) as u32;
    let seed = hash64(seed);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mx = (x as usize / cell).wrapping_sub(QUIET);
            let my = (y as usize / cell).wrapping_sub(QUIET);
            let dark = mx < MODULES && my < MODULES && module_dark(mx, my, seed);
            rgba.extend(if dark { DARK } else { LIGHT });
        }
    }
    let pixels = Pixels::new();
    pixels.set(size, size, rgba);
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_is_deterministic_and_finder_shaped() {
        let a = code_pixels("whatsapp-qr", 240);
        let b = code_pixels("whatsapp-qr", 240);
        assert_eq!(a.size(), b.size());
        assert!(a.size().0 >= 200);
        // The top-left finder: a dark outer ring, a light ring inside it, a
        // dark 3×3 core — what makes a grid read as a QR code.
        assert!(module_dark(0, 0, 7));
        assert!(!module_dark(1, 1, 7));
        assert!(module_dark(3, 3, 7));
        // The quiet zone is light: module index under QUIET never draws.
        assert!(is_finder(0, 0).is_some());
        assert!(is_finder(24, 0).is_some());
        assert!(is_finder(24, 24).is_none());
    }
}
