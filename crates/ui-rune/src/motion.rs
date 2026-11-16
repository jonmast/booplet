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

/// The compact layout's chat page: slides a short way in from the trailing edge
/// while the inbox page leaves through the leading one, so opening a chat reads
/// as a push. The travel is 24 pt, not the pane's full width, for the same
/// reason [`info_panel`]'s is: a full-width entrance would start outside the
/// window and the trace lint (rightly) rejects that.
pub fn compact_page_forward() -> Transition {
    Transition::offset(24.0, 0.0)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::REFLOW)
}

/// The compact layout's inbox page: the mirror of [`compact_page_forward`], so
/// Back reads as undoing the push rather than as another page arriving.
pub fn compact_page_back() -> Transition {
    Transition::offset(-24.0, 0.0)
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
    // The pivot is the emoji button's corner (`El::origin` at the call site), so a small
    // scale is what reads as "this grew out of the button" rather than as a panel fading in.
    // 0.58 is the Kit's small-scale floor: never from a point.
    Transition::scale(0.58)
        .allow_small_scale()
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// The `matched` lightbox: the picture itself flies, so the overlay only fades.
pub fn overlay_fade() -> Transition {
    Transition::opacity().springs(tok::motion::pair::REFLOW)
}

/// A wizard step going forward: the new step enters from the trailing edge
/// while the old one leaves through the leading edge, so "next" has a
/// direction. Used by the accounts/login wizard only.
pub fn step_forward() -> Transition {
    Transition::push(Edge::Trailing).springs(tok::motion::pair::REFLOW)
}

/// A wizard step going back: the mirror of [`step_forward`], so Back reads as
/// undoing the step rather than as another forward slide.
pub fn step_back() -> Transition {
    Transition::push(Edge::Leading).springs(tok::motion::pair::REFLOW)
}

/// A nested layer (a sheet over the accounts surface): rises a little and
/// fades, without the switcher's drop.
pub fn sheet_rise() -> Transition {
    Transition::offset(0.0, 22.0)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// The keyboard shortcut sheet: rises from below the window's middle and fades,
/// with a small scale so it reads as a sheet placed in front of the app rather than
/// as another centred modal. The same transition runs backwards when the sheet is
/// dismissed (Escape, its close button, a click outside), so the exit is a settle,
/// not a cut.
pub fn help_sheet() -> Transition {
    Transition::offset(0.0, 26.0)
        .combined(Transition::scale(0.97))
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}

/// The QR/pairing wait dot: two slow breaths and then still. A finite
/// sequence, not an endless loop: once it has played, the window draws no frames
/// until something real changes (the 0 idle CPU rule). Total 1.15 s, inside the
/// motion lint's 1.2 s single-run budget, so the QR scene traces clean.
pub fn wait_pulse() -> rune::LoopSpec {
    use rune::{Beat, LoopSpec, Sequence};
    const FRAMES: [Beat; 5] = [
        Beat::new(0.0).opacity(0.32),
        Beat::new(0.30).opacity(1.0),
        Beat::new(0.575).opacity(0.32),
        Beat::new(0.875).opacity(1.0),
        Beat::new(1.15).opacity(0.68),
    ];
    LoopSpec::sequence(Sequence::new(&FRAMES))
}

/// One dot of the received typing indicator: a short, staggered shimmer that
/// plays once when the row mounts. Three dots with delays of 0 / 0.12 / 0.24 s
/// read as typing; the sequence holds its final pose, so the row rests instead
/// of animating forever (the idle-CPU rule). The longest run is 0.99 s.
pub fn typing_dot(delay: f64) -> rune::LoopSpec {
    use rune::{Beat, LoopSpec, Sequence};
    const FRAMES: [Beat; 4] = [
        Beat::new(0.0).opacity(0.35),
        Beat::new(0.22).opacity(1.0),
        Beat::new(0.44).opacity(0.35),
        Beat::new(0.72).opacity(0.85),
    ];
    LoopSpec::sequence(Sequence::new(&FRAMES).delay(delay))
}

/// History mounts without motion: scrolling up must not animate every row.
pub fn history() -> Transition {
    Transition::none()
}

/// The chat info surface: a short slide from its own edge plus a fade, so it
/// reads as a panel arriving rather than blinking on. Symmetric, so closing
/// withdraws it the same way instead of cutting. The docked panel and the narrow
/// sheet share this transition, and the dock↔sheet travel itself is the panel's
/// *layout* spring (`REFLOW`) in `view::info`: crossing the breakpoint keeps one
/// element mounted and springs its rect, rather than cross-fading two surfaces.
/// The travel is deliberately small (18 pt): the panel is anchored to the window's
/// trailing edge, and a full-width entrance would start outside the window, which
/// the motion lint (rightly) rejects.
pub fn info_panel() -> Transition {
    Transition::offset(-18.0, 0.0)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::REFLOW)
}

/// The find bar: it belongs under the chat header, so it drops from it rather
/// than appearing in the middle of the conversation.
pub fn find_bar() -> Transition {
    Transition::offset(0.0, -12.0)
        .combined(Transition::opacity())
        .springs(tok::motion::pair::POP)
}
