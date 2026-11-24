//! Deterministic fixture pictures for the mock's media path (booplet-80y).
//!
//! The mock account has contact avatars (booplet-ta9) but no media transport,
//! so a mock dialog painted the initials disc even for a contact that carries an
//! `mxc://` picture. This module is that transport's payload: a small, purely
//! generated PNG per avatar URI, served by [`crate::mock::MockBackend`] through
//! the same `BackendEvent::Media` → `AppMsg::MediaLoaded` flow a live avatar
//! takes. Nothing is read from disk or fetched, and the same URI always paints
//! the same picture, so fixtures and golden scenes stay deterministic.
//!
//! The encoder is the stored-deflate PNG the UI's `media_save` writes for mock
//! photos, kept here because `booplet-ui-model` must not depend on the Rune
//! crate. It produces a valid 8-bit RGBA image; the production encoder stays the
//! one place a saved file is written.

use crate::seed::hash64;

/// The fixture picture's edge in pixels. An avatar is drawn at 40–56 pt, so 64
/// covers the 2× snapshots without pretending to be a photo.
pub const AVATAR_PX: u32 = 64;

/// A deterministic abstract portrait for `mxc`: a seeded gradient, a head and a
/// shoulder. Every byte is a pure function of the URI.
pub fn avatar_png(mxc: &str) -> Vec<u8> {
    let seed = hash64(mxc);
    let hue = (seed % 360) as f32;
    let top = hsl(hue, 0.52, 0.64);
    let bottom = hsl((hue + 38.0) % 360.0, 0.48, 0.34);
    let face = hsl((hue + 12.0) % 360.0, 0.34, 0.82);
    let edge = hsl(hue, 0.55, 0.22);
    let n = AVATAR_PX as f32;
    let head_x = n * 0.5 + ((seed >> 9) % 7) as f32 - 3.0;
    let head_y = n * 0.42;
    let head_r = n * 0.27;
    let mut rgba = vec![0u8; (AVATAR_PX * AVATAR_PX * 4) as usize];
    for y in 0..AVATAR_PX {
        for x in 0..AVATAR_PX {
            let fx = x as f32;
            let fy = y as f32;
            let t = (fx + fy) / (2.0 * (n - 1.0));
            let mut rgb = mix(top, bottom, t);
            // The shoulders sit behind the head and fill the lower third.
            let shoulder =
                ((fx - head_x) / (n * 0.46)).powi(2) + ((fy - n * 1.02) / (n * 0.40)).powi(2);
            if shoulder < 1.0 {
                rgb = mix(rgb, edge, 0.72);
            }
            let dist = ((fx - head_x).powi(2) + (fy - head_y).powi(2)).sqrt();
            if dist < head_r {
                // A soft rim keeps the head readable against the gradient.
                let shade = (1.0 - dist / head_r).clamp(0.0, 1.0);
                rgb = mix(face, rgb, 0.12 + 0.18 * shade);
            } else if dist < head_r + 1.5 {
                rgb = mix(rgb, edge, 0.55);
            }
            let at = ((y * AVATAR_PX + x) * 4) as usize;
            rgba[at] = rgb[0];
            rgba[at + 1] = rgb[1];
            rgba[at + 2] = rgb[2];
            rgba[at + 3] = 255;
        }
    }
    encode_png(AVATAR_PX, AVATAR_PX, &rgba)
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let blend = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) as u8;
    [blend(a[0], b[0]), blend(a[1], b[1]), blend(a[2], b[2])]
}

/// HSL to RGB, all inputs in `0..=1` except the hue in degrees.
fn hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
    [to(r), to(g), to(b)]
}

/// An uncompressed-deflate PNG (filter 0 on every scanline). `rgba` is
/// `width * height * 4` bytes.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = width as usize * 4;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for row in rgba.chunks_exact(stride) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut out = Vec::with_capacity(raw.len() + 1024);
    out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, deflate, no filter, no interlace
    chunk(&mut out, b"IHDR", &ihdr);

    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut at = 0usize;
    while at < raw.len() {
        let len = (raw.len() - at).min(0xffff);
        let last = at + len == raw.len();
        zlib.push(if last { 1 } else { 0 }); // BFINAL, BTYPE = 00 (stored)
        zlib.extend_from_slice(&(len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[at..at + len]);
        at += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let mut crc_input = Vec::with_capacity(4 + body.len());
    crc_input.extend_from_slice(kind);
    crc_input.extend_from_slice(body);
    out.extend_from_slice(&crc_input);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunks(png: &[u8]) -> Vec<[u8; 4]> {
        let mut out = Vec::new();
        let mut at = 8;
        while at + 12 <= png.len() {
            let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap_or([0; 4])) as usize;
            let kind: [u8; 4] = png[at + 4..at + 8].try_into().unwrap_or([0; 4]);
            out.push(kind);
            at += 12 + len;
        }
        out
    }

    #[test]
    fn an_avatar_is_a_complete_png_and_the_same_uri_is_byte_identical() {
        let a = avatar_png("mxc://beeper.com/contact-chat-0000");
        assert_eq!(&a[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert_eq!(chunks(&a), vec![*b"IHDR", *b"IDAT", *b"IEND"]);
        let width = u32::from_be_bytes(a[16..20].try_into().unwrap_or([0; 4]));
        let height = u32::from_be_bytes(a[20..24].try_into().unwrap_or([0; 4]));
        assert_eq!((width, height), (AVATAR_PX, AVATAR_PX));
        assert_eq!(a, avatar_png("mxc://beeper.com/contact-chat-0000"));
        assert_ne!(a, avatar_png("mxc://beeper.com/contact-chat-0001"));
    }
}
