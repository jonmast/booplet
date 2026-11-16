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

/// The fourteen avatar hues the GTK app uses (`crates/app/src/util.rs`), so a
/// sender keeps the same identity in both clients.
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
