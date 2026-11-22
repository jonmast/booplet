//! Palette and type scale. One source of truth for every colour the view uses.

use rune::{Color, TextStyle, oklch, tok};

/// The first accent slot (iMessage-ish blue). The rail's network badges use
/// `tok::accent(net.accent_slot())`.
pub const ACCENT_SLOT: usize = 0;

#[derive(Clone)]
pub struct Skin {
    pub bg: Color,
    pub rail: Color,
    pub sidebar: Color,
    pub card: Color,
    pub border: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub hover: Color,
    pub accent: Color,
    pub accent_top: Color,
    pub accent_bottom: Color,
    pub danger: Color,
    pub dark: bool,
}

impl Skin {
    pub fn new(dark: bool) -> Skin {
        let t = tok::theme(dark);
        let accent = tok::accent(ACCENT_SLOT, dark);
        Skin {
            bg: t.bg,
            rail: if dark {
                oklch(0.16, 0.006, 265.0)
            } else {
                oklch(0.955, 0.004, 265.0)
            },
            sidebar: if dark {
                oklch(0.205, 0.004, 265.0)
            } else {
                oklch(0.985, 0.003, 265.0)
            },
            card: t.card,
            border: t.card_border,
            text: t.text,
            dim: t.text_secondary,
            // QA round 1 (P2-2): the old 0.62-alpha secondary tier composited to
            // 3.61:1 on the dark card and 2.53:1 on the light background. A solid
            // tier, measured by the test below, keeps the hierarchy and clears AA
            // on every surface it is drawn on.
            faint: if dark {
                oklch(0.63, 0.008, 265.0)
            } else {
                oklch(0.52, 0.01, 265.0)
            },
            hover: t.hover,
            accent,
            accent_top: if dark {
                oklch(0.64, 0.155, 252.0)
            } else {
                oklch(0.62, 0.16, 252.0)
            },
            accent_bottom: if dark {
                oklch(0.56, 0.165, 264.0)
            } else {
                oklch(0.55, 0.17, 264.0)
            },
            danger: if dark {
                oklch(0.66, 0.19, 25.0)
            } else {
                oklch(0.55, 0.20, 25.0)
            },
            dark,
        }
    }

    /// [`Skin::new`] with the user's accent slot (`rune::tok::ACCENT_NAMES`).
    ///
    /// Slot 0 is the shipped blue and keeps its hand-tuned gradient ends. Any
    /// other slot tints the accent and derives the gradient from it, so a purple
    /// or green accent does not keep blue edges on a pressed button. Every
    /// colour here is read on every frame, so a change crossfades through
    /// `Tx::color_motion` (see `settings::THEME_SPRING`).
    pub fn themed(dark: bool, accent_slot: usize) -> Skin {
        let mut skin = Skin::new(dark);
        let slot = accent_slot % tok::ACCENT_NAMES.len().max(1);
        if slot == ACCENT_SLOT {
            return skin;
        }
        let accent = tok::accent(slot, dark);
        skin.accent = accent;
        skin.accent_top = accent.mix(Color::WHITE, if dark { 0.16 } else { 0.12 });
        skin.accent_bottom = accent.mix(Color::BLACK, if dark { 0.10 } else { 0.14 });
        skin
    }

    pub fn body(&self) -> TextStyle {
        TextStyle::new(13.5, 400.0)
    }

    pub fn small(&self) -> TextStyle {
        TextStyle::new(11.0, 400.0)
    }
    pub fn strong(&self) -> TextStyle {
        TextStyle::new(13.5, 600.0)
    }
}

/// The fourteen avatar hues carried over from the GTK app, so a sender keeps
/// the same identity a returning user remembers.
const SENDER_HEX: [&str; 14] = [
    "#d9576b", "#cf7a2a", "#b8872b", "#3f9e63", "#2f8f86", "#3b82c4", "#5865d8", "#7a5bd0",
    "#a25bbd", "#c05a92", "#6b7f3c", "#4a7f9e", "#b25a4a", "#78624f",
];

/// A group timeline's sender name, seeded per person. The avatar palette is
/// tuned for filled discs, so as text it is mixed toward white on dark bubbles
/// and toward black on light ones until it clears WCAG AA.
pub fn sender_color(seed: u64, dark: bool) -> Color {
    let index = (seed % SENDER_HEX.len() as u64) as usize;
    let base = match rune::color::hex(SENDER_HEX.get(index).copied().unwrap_or("#7b7a86")) {
        Some(c) => c,
        None => t_dim(dark),
    };
    if dark {
        base.mix(Color::WHITE, 0.30)
    } else {
        base.mix(Color::BLACK, 0.42)
    }
}

fn t_dim(dark: bool) -> Color {
    tok::theme(dark).text_secondary
}

/// The hover wash over a reply quote or link-preview card inside a bubble. It
/// sits on the bubble's own fill,
/// so the incoming side uses `sk.hover`, the same 1.6 % white (dark) / 7 % ink
/// (light) veil every other hoverable surface in the app uses. `mine` sits on
/// the accent gradient and takes the lighter white wash the app's other accent
/// controls use.
///
/// Do not derive this with `Color::alpha()` on `sk.hover`: Rune's `alpha`
/// *replaces* the alpha rather than multiplying it, so `sk.hover.alpha(0.7)`
/// is a 70 % white wash on the dark card — the harsh reply-quote flash
/// reported as booplet-63a.
pub fn quote_hover(mine: bool, sk: &Skin) -> Color {
    if mine {
        Color::WHITE.alpha(0.08)
    } else {
        sk.hover
    }
}

/// The mention pill's fill: a burnt amber, deliberately not one of the six
/// accent slots (a mention must stay distinct from the unread count even when
/// the reader picks the orange accent).
///
/// White text on it clears WCAG AA 4.5:1 in both palettes — measured 6.27:1 in
/// the light theme and 5.12:1 in the dark one — and `tests` asserts it, because
/// the old orange accent(3) was only ~2:1 behind white.
pub fn mention_fill(dark: bool) -> Color {
    if dark {
        oklch(0.55, 0.14, 50.0)
    } else {
        oklch(0.50, 0.14, 50.0)
    }
}

/// Ink for a generated network badge glyph on a brand fill.
///
/// First-class networks draw their official logo on a brand tile
/// (`crate::network_marks`); this fallback (`Network::Other`) is a text glyph
/// ("·" or an initial), so it needs WCAG AA 4.5:1. White fails on every one of
/// the six brand accents (measured 2.4–4.3:1 in QA round 2, P3-3); this
/// near-black clears it on all six in both palettes, including the rail dot's
/// 90 % fill composited over the rail or sidebar. The test below measures every
/// slot rather than trusting this comment.
pub fn badge_ink() -> Color {
    oklch(0.14, 0.01, 265.0)
}

/// Two colours' WCAG contrast ratio (1:1 … 21:1). `Color::luminance` is a
/// linear-light luminance, so the sRGB relative-luminance formula applies
/// directly.
pub fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (a.luminance(), b.luminance());
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn avatar_color(seed: u64, dark: bool) -> Color {
    let hue = (seed % 360) as f32;
    oklch(if dark { 0.58 } else { 0.66 }, 0.085, hue)
}

pub fn avatar_top(seed: u64, dark: bool) -> Color {
    let hue = (seed % 360) as f32;
    oklch(if dark { 0.66 } else { 0.72 }, 0.10, hue + 12.0)
}

/// `MC`, `MK`, `?` — two initials from a display name.
pub fn initials(name: &str) -> String {
    let mut out = String::new();
    for (i, part) in name
        .split([' ', '·', '&', ','])
        .filter(|p| !p.is_empty())
        .enumerate()
    {
        if i > 1 {
            break;
        }
        if let Some(c) = part.chars().next() {
            if c.is_alphanumeric() {
                out.extend(c.to_uppercase());
            }
        }
    }
    if out.is_empty() { "?".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mention_pill_clears_wcag_aa_in_both_palettes() {
        for dark in [true, false] {
            let ratio = contrast(mention_fill(dark), Color::WHITE);
            assert!(
                ratio >= 4.5,
                "mention pill contrast on {} is {ratio:.2}:1, below 4.5:1",
                if dark { "dark" } else { "light" }
            );
        }
    }

    #[test]
    fn the_mention_fill_is_not_any_accent_slot() {
        // A user can pick any accent; the mention badge must stay its own
        // colour so it cannot be mistaken for the unread count.
        for dark in [true, false] {
            let mention = mention_fill(dark).hex();
            for slot in 0..tok::ACCENT_NAMES.len() {
                assert_ne!(
                    mention,
                    tok::accent(slot, dark).hex(),
                    "mention fill collides with accent slot {slot}"
                );
            }
        }
    }

    #[test]
    fn the_fallback_badge_glyph_clears_wcag_aa_on_accent_fills() {
        // QA round 2, P3-3: SMS 2.75:1 and WhatsApp 2.84:1 with white; the
        // other four were 4.03–4.29:1. The badge glyph is text, so the target is
        // 4.5:1, in both palettes, on the opaque avatar badge and on the rail's
        // 90 % dot composited over either surface it can sit on.
        //
        // First-class networks now draw their real logo on a brand tile
        // (`network_marks`), which is a logotype, not text. This still guards
        // the generated fallback: `Network::Other`, and any network added to
        // the model before it gets a mark.
        for dark in [true, false] {
            let sk = Skin::new(dark);
            for slot in 0..tok::ACCENT_NAMES.len() {
                let fill = tok::accent(slot, dark);
                let ratio = contrast(badge_ink(), fill);
                assert!(
                    ratio >= 4.5,
                    "badge ink on accent slot {slot} ({}) is {ratio:.2}:1, below 4.5:1",
                    if dark { "dark" } else { "light" }
                );
                for (surface, bg) in [("rail", sk.rail), ("sidebar", sk.sidebar)] {
                    let composited = fill.alpha(0.9).mix(bg, 0.1);
                    let ratio = contrast(badge_ink(), composited);
                    assert!(
                        ratio >= 4.5,
                        "badge ink on slot {slot} over {surface} ({}) is {ratio:.2}:1, below 4.5:1",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    #[test]
    fn every_text_tier_clears_wcag_aa_on_every_surface_it_is_drawn_on() {
        // QA round 1, P2-2: `faint` was a 0.62-alpha secondary and fell to
        // 2.5:1 on the light palette. Timestamps, day dividers, the chat
        // header's network line and the search placeholder all use this tier,
        // so it must clear AA on the shell's four fills, not just on the
        // background the probe happened to measure.
        for dark in [true, false] {
            let sk = Skin::new(dark);
            let surfaces = [
                ("bg", sk.bg),
                ("rail", sk.rail),
                ("sidebar", sk.sidebar),
                ("card", sk.card),
            ];
            let tiers = [
                ("primary", sk.text),
                ("secondary", sk.dim),
                ("faint", sk.faint),
            ];
            for (tier, fg) in tiers {
                for (surface, bg) in surfaces {
                    let ratio = contrast(fg, bg);
                    assert!(
                        ratio >= 4.5,
                        "{tier} text on {} {surface} is {ratio:.2}:1, below 4.5:1",
                        if dark { "dark" } else { "light" }
                    );
                }
            }
        }
    }

    /// Straight-alpha source-over of an opaque `bottom` under `top`, the same
    /// arithmetic the renderer does for a hover wash.
    fn tinted(top: Color, bottom: Color) -> Color {
        let a = top.a;
        Color {
            r: top.r * a + bottom.r * (1.0 - a),
            g: top.g * a + bottom.g * (1.0 - a),
            b: top.b * a + bottom.b * (1.0 - a),
            a: 1.0,
        }
    }

    #[test]
    fn the_reply_quote_hover_is_a_subtle_tint_in_both_palettes() {
        // booplet-63a: the quote used `sk.hover.alpha(0.7)`. Rune's
        // `Color::alpha` replaces the alpha, so that was a 70 % white wash on
        // the dark card and a 70 % black wash on the light one. The hover must
        // stay the app's normal veil, and the excerpt text must still read.
        for dark in [true, false] {
            let sk = Skin::new(dark);
            let incoming = quote_hover(false, &sk);
            let mine = quote_hover(true, &sk);
            for (label, wash) in [("incoming", incoming), ("mine", mine)] {
                assert!(
                    wash.a > 0.0 && wash.a <= 0.09,
                    "the {label} quote hover is a {:.0}% wash, not a tint ({} palette)",
                    wash.a * 100.0,
                    if dark { "dark" } else { "light" }
                );
            }
            let hovered_card = tinted(incoming, sk.card);
            let ratio = contrast(sk.dim, hovered_card);
            assert!(
                ratio >= 4.5,
                "the quote excerpt on its hovered card is {ratio:.2}:1 ({} palette)",
                if dark { "dark" } else { "light" }
            );
        }
    }

    #[test]
    fn no_surface_rescales_the_hover_veil_with_alpha() {
        // booplet-63a again on link cards and the info panel's rows:
        // `sk.hover.alpha(x)` sets the veil to x opacity instead of scaling
        // its 1.6 %/7 %, so every such hover becomes a harsh wash.
        //
        // The needle is assembled at runtime so that this test's own source
        // (which lives under `src/`) is not one of the hits it reports.
        let needle = concat!("hover", ".alpha(");
        fn scan(dir: &std::path::Path, needle: &str, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, needle, hits);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let src = std::fs::read_to_string(&path).unwrap();
                    for (n, line) in src.lines().enumerate() {
                        let code = line.split("//").next().unwrap_or("");
                        if code.contains(needle) {
                            hits.push(format!("{}:{}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        let mut hits = Vec::new();
        scan(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            needle,
            &mut hits,
        );
        assert!(
            hits.is_empty(),
            "hover veil rescaled with alpha at {hits:?}"
        );
    }
}
