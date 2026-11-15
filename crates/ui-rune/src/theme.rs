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
            faint: t.text_secondary.alpha(0.62),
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
