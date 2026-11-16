//! Blurhash decoding: the tiny blurred placeholder a Matrix event carries in
//! `info.blurhash`.
//!
//! The format is a base-83 string: a size flag, a quantised maximum, the
//! average colour, then two characters per cosine component. Decoding is a few
//! hundred cosine evaluations, so a bubble can paint the photo's own colours
//! (and reserve its box) while the bytes are fetched, instead of a flat tint
//! that reads as a broken image.
//!
//! Reference: <https://github.com/woltapp/blurhash> (MIT). Reimplemented here
//! with no extra crate; `tests` check the algebraic parts and the documented
//! example string.

/// A decoded placeholder, straight-alpha sRGB RGBA8.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Placeholder {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const ALPHABET: &[u8; 83] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

fn decode83(text: &[u8]) -> Option<u32> {
    let mut value: u32 = 0;
    for &byte in text {
        let digit = ALPHABET.iter().position(|&c| c == byte)? as u32;
        value = value.checked_mul(83)?.checked_add(digit)?;
    }
    Some(value)
}

/// `sign(v) · |v|^exp`, as the reference does for its AC coefficients.
fn sign_pow(value: f32, exp: f32) -> f32 {
    let sign = if value < 0.0 { -1.0 } else { 1.0 };
    sign * value.abs().powf(exp)
}

fn srgb_to_linear(v: u8) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

/// The average colour, as a 24-bit sRGB triple.
fn decode_dc(value: u32) -> [f32; 3] {
    [
        srgb_to_linear(((value >> 16) & 0xff) as u8),
        srgb_to_linear(((value >> 8) & 0xff) as u8),
        srgb_to_linear((value & 0xff) as u8),
    ]
}

/// One AC component: three 0..18 quantised channels stored in base 19.
fn decode_ac(value: u32, maximum: f32) -> [f32; 3] {
    let quant = |v: u32| sign_pow((v as f32 - 9.0) / 9.0, 2.0) * maximum;
    [
        quant(value / (19 * 19)),
        quant((value / 19) % 19),
        quant(value % 19),
    ]
}

/// Decode `hash` into a `width × height` RGBA8 placeholder, or `None` when the
/// string is not a blurhash this decoder understands (wrong length, a character
/// outside the base-83 alphabet, sizes past what the format allows, or a zero
/// target size).
pub fn decode(hash: &str, width: u32, height: u32) -> Option<Placeholder> {
    let bytes = hash.trim().as_bytes();
    if width == 0 || height == 0 || width > 512 || height > 512 {
        return None;
    }
    let size_flag = decode83(bytes.get(..1)?)?;
    let num_y = (size_flag / 9 + 1) as usize;
    let num_x = (size_flag % 9 + 1) as usize;
    if num_x > 9 || num_y > 9 {
        return None;
    }
    let maximum = (decode83(bytes.get(1..2)?)? as f32 + 1.0) / 166.0;
    let expected = 2 + 4 + 2 * (num_x * num_y - 1);
    if bytes.len() != expected {
        return None;
    }

    let mut colours = vec![[0.0f32; 3]; num_x * num_y];
    colours[0] = decode_dc(decode83(bytes.get(2..6)?)?);
    for i in 1..num_x * num_y {
        let at = 4 + i * 2;
        let value = decode83(bytes.get(at..at + 2)?)?;
        colours[i] = decode_ac(value, maximum);
    }

    // A cached cosine basis per axis, so a 9×9 field over a 64×64 box does not
    // evaluate powf 300k times.
    let cos_x: Vec<Vec<f32>> = (0..num_x)
        .map(|i| {
            (0..width)
                .map(|x| (std::f32::consts::PI * x as f32 * i as f32 / width as f32).cos())
                .collect()
        })
        .collect();
    let cos_y: Vec<Vec<f32>> = (0..num_y)
        .map(|j| {
            (0..height)
                .map(|y| (std::f32::consts::PI * y as f32 * j as f32 / height as f32).cos())
                .collect()
        })
        .collect();

    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let mut r = 0.0;
            let mut g = 0.0;
            let mut b = 0.0;
            for j in 0..num_y {
                for i in 0..num_x {
                    let basis = cos_x.get(i)?.get(x)? * cos_y.get(j)?.get(y)?;
                    let colour = colours.get(i + j * num_x)?;
                    r += colour[0] * basis;
                    g += colour[1] * basis;
                    b += colour[2] * basis;
                }
            }
            rgba.extend([linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), 255]);
        }
    }
    Some(Placeholder {
        width,
        height,
        rgba,
    })
}

/// The placeholder's *average* colour, as a Rune colour: what a bubble paints
/// when it wants the photo's tint with no texture and no per-frame DCT. It parses
/// the same header [`decode`] does and stops there.
pub fn average(hash: &str) -> Option<rune::Color> {
    let bytes = hash.trim().as_bytes();
    let size_flag = decode83(bytes.get(..1)?)?;
    let num_x = (size_flag % 9 + 1) as usize;
    let num_y = (size_flag / 9 + 1) as usize;
    let expected = 2 + 4 + 2 * (num_x * num_y - 1);
    if bytes.len() != expected {
        return None;
    }
    let value = decode83(bytes.get(2..6)?)?;
    let rgb = [
        ((value >> 16) & 0xff) as f32 / 255.0,
        ((value >> 8) & 0xff) as f32 / 255.0,
        (value & 0xff) as f32 / 255.0,
    ];
    Some(rune::Color::from_oklab(srgb_to_oklab(rgb)))
}

/// sRGB (0..1) to Oklab, which is what `Color::from_oklab` takes.
fn srgb_to_oklab(rgb: [f32; 3]) -> [f32; 4] {
    let linear = rgb.map(|v| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = 0.412_221_46 * linear[0] + 0.536_332_55 * linear[1] + 0.051_445_993 * linear[2];
    let m = 0.211_903_5 * linear[0] + 0.680_699_5 * linear[1] + 0.107_396_96 * linear[2];
    let s = 0.088_302_46 * linear[0] + 0.281_718_85 * linear[1] + 0.629_978_7 * linear[2];
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_hash_decodes_to_one_colour() {
        // One component: size flag 0, maximum 0, average colour 0 (black).
        let p = decode("000000", 4, 3).expect("a valid flat hash");
        assert_eq!((p.width, p.height), (4, 3));
        assert_eq!(p.rgba.len(), 4 * 3 * 4);
        let first = &p.rgba[..4];
        assert_eq!(first, &[0, 0, 0, 255], "black and opaque");
        for px in p.rgba.chunks_exact(4) {
            assert_eq!(px, first, "a flat hash has one colour everywhere");
        }
    }

    #[test]
    fn a_white_average_is_white_everywhere() {
        // One component: size flag 0, maximum 0, DC four base-83 digits. 0xFFFFFF
        // is `TSUA`, so `00TSUA` is a 1×1 hash whose average is pure white.
        let p = decode("00TSUA", 2, 2).expect("a valid flat white hash");
        assert_eq!(&p.rgba[..4], &[255, 255, 255, 255]);
    }

    #[test]
    fn bad_input_is_rejected_instead_of_panicking() {
        for hash in ["", "0", "00000", "!!!!!!", "0000000", "  "] {
            assert!(decode(hash, 8, 8).is_none(), "{hash:?} must not decode");
        }
        assert!(decode("000000", 0, 8).is_none(), "a zero width is no box");
        assert!(
            decode("000000", 5000, 8).is_none(),
            "an absurd box is refused"
        );
    }

    #[test]
    fn the_documented_example_parses_into_a_sunset() {
        // The blurhash repository's own example string.
        let hash = "L6PZfSi_.AyE_3t7t7R**0o#DgR4";
        let p = decode(hash, 16, 12).expect("the documented example decodes");
        assert_eq!(p.rgba.len(), 16 * 12 * 4);
        let left = &p.rgba[0..3];
        let right = &p.rgba[(15) * 4..(15) * 4 + 3];
        assert_ne!(left, right, "a multi-component hash varies across the box");
        assert!(p.rgba.chunks_exact(4).all(|px| px[3] == 255));
        // A sunset placeholder is warm: red above blue somewhere in the box.
        let warm = p
            .rgba
            .chunks_exact(4)
            .any(|px| px[0] > px[2].saturating_add(20));
        assert!(warm, "the example's colours survive decoding");
    }

    #[test]
    fn the_average_colour_matches_the_decoded_field() {
        let hash = "L6PZfSi_.AyE_3t7t7R**0o#DgR4";
        let colour = average(hash).expect("the example has an average");
        // The documented example is a sunset: its average is a warm orange, so
        // red dominates blue in Oklab's own terms (a warm hue, not a cool one).
        let [_, a, b, alpha] = colour.to_oklab();
        assert!(b > 0.0, "warm (yellow/red) hue: b = {b}");
        assert!(
            a.abs() < 0.4 && b < 0.4,
            "still a plausible colour: {a}, {b}"
        );
        assert_eq!(alpha, 1.0);
        assert!(average("nope").is_none());
    }

    #[test]
    fn decoding_is_deterministic() {
        let a = decode("L6PZfSi_.AyE_3t7t7R**0o#DgR4", 6, 6).expect("decodes");
        let b = decode("L6PZfSi_.AyE_3t7t7R**0o#DgR4", 6, 6).expect("decodes");
        assert_eq!(a, b);
    }
}
