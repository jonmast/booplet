//! The app's motion call sites, in one place: every transition is one or two
//! lines and uses `tok::motion` springs, never an easing curve.
//!
//! The rule for the port (enforced socially and by the trace lint): a visible
//! change should enter with presence or a spring, and nothing should still be
//! animating at rest. `motion::*` names say what a motion *means*, so the view
//! code reads as choreography and a token change moves every site together.

use rune::{Edge, Transition, tok};

/// A new row or card: slides up, fades in, scales 0.98 → 1 with a small pop.
pub fn enter_pop() -> Transition {
    Transition::offset(0.0, 12.0)
        .combined(Transition::opacity())
        .combined(Transition::scale(0.98))
        .springs(tok::motion::pair::POP)
}

/// A panel or a chat switch: no overshoot, a small upward slide.
pub fn enter_smooth() -> Transition {
    Transition::offset(0.0, 10.0)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::REFLOW)
}

/// The sidebar: width leads, then it fades in from the leading edge.
pub fn presence_sidebar() -> Transition {
    Transition::move_edge(Edge::Leading)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::REFLOW)
}

/// A modal card (Ctrl+K): drops from above and grows out of its own centre.
pub fn switcher_card() -> Transition {
    Transition::offset(0.0, -16.0)
        .combined(Transition::scale(0.94))
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// A pill that appears while scrolled up.
pub fn latest_pill() -> Transition {
    Transition::offset(0.0, 8.0)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// A number or glyph that changes in place (unread count, delivery tick): a
/// scale pop with no travel.
pub fn pop_in(from: f32) -> Transition {
    Transition::scale(from)
        .allow_small_scale()
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// The emoji picker's growth: scale about the button's corner, fading in. The
/// caller supplies `El::origin(x, y)` so the scale happens about the right
/// corner; this is the transform half.
pub fn picker_growth() -> Transition {
    Transition::scale(0.86)
        .allow_small_scale()
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// The `matched` lightbox: the picture itself flies, so the overlay only fades.
pub fn overlay_fade() -> Transition {
    Transition::opacity().springs(tok::motion::pair::REFLOW)
}

/// History mounts without motion: scrolling up must not animate every row.
pub fn history() -> Transition {
    Transition::none()
}
