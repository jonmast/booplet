//! Animation primitives: pure functions of time, testable without a window.
//!
//! Rune owns the *interpolation* of a transition (its motion store retargets
//! property tracks and never re-runs the view). This module owns the vocabulary
//! the app calls — springs, fades, slides, presence and `matched` geometry — and
//! the math those tokens stand for. Every function here takes an explicit time or
//! `dt`, so a unit test can assert the value at `t = 0.05` instead of sleeping.
//!
//! Call sites should need one or two lines: `motion::enter_pop()` as a
//! transition, `motion::presence_sidebar()` on the sidebar, or
//! `anim::spring_at(Spring::POP, t, 0.0, 1.0)` in a test.

use std::f32::consts::PI;

// ---------------------------------------------------------------------------
// Curves
// ---------------------------------------------------------------------------

pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

pub fn ease_out_cubic(t: f32) -> f32 {
    let t = clamp01(t);
    1.0 - (1.0 - t).powi(3)
}

pub fn ease_in_out(t: f32) -> f32 {
    let t = clamp01(t);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * clamp01(t)
}

// ---------------------------------------------------------------------------
// Spring
// ---------------------------------------------------------------------------

/// Damped harmonic spring: `x'' = -k(x - target) - c x'`.
///
/// `stiffness` is k (larger = faster), `damping` is c (larger = less overshoot).
/// A spring is underdamped (it overshoots and settles back) when
/// `c < 2 * sqrt(k)`, which is the whole point of `POP`: the overshoot is what
/// reads as "alive" without a curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    /// Snappy, with a small overshoot (menus, pills, a sent tick).
    pub const POP: Spring = Spring {
        stiffness: 420.0,
        damping: 30.0,
    };
    /// No overshoot (chat switches, panels).
    pub const SMOOTH: Spring = Spring {
        stiffness: 200.0,
        damping: 32.0,
    };
    /// Quick and firm (layout edges, sidebar collapse).
    pub const SETTLE: Spring = Spring {
        stiffness: 320.0,
        damping: 34.0,
    };

    /// One integration step. `dt` is the frame delta in seconds.
    pub fn step(self, dt: f32, value: f32, target: f32, velocity: f32) -> SpringState {
        let dt = dt.clamp(0.0, 1.0 / 15.0);
        let accel = -self.stiffness * (value - target) - self.damping * velocity;
        let velocity = velocity + accel * dt;
        SpringState {
            value: value + velocity * dt,
            velocity,
        }
    }

    /// Deterministic evaluation at `t` seconds from rest at `from`.
    ///
    /// Integrates at a fixed 240 Hz so the result does not depend on the
    /// caller's frame rate: two runs of the same spring agree to the bit, which
    /// is what the motion tests assert.
    pub fn at(self, t: f32, from: f32, to: f32) -> f32 {
        let steps = (t.max(0.0) * 240.0).round() as u32;
        let dt = 1.0 / 240.0;
        let mut state = SpringState {
            value: from,
            velocity: 0.0,
        };
        for _ in 0..steps {
            state = self.step(dt, state.value, to, state.velocity);
        }
        state.value
    }

    /// Time until the spring is within `tolerance` of the target and slow
    /// enough to stop asking for frames.
    pub fn settle_time(self, from: f32, to: f32) -> f32 {
        let mut state = SpringState {
            value: from,
            velocity: 0.0,
        };
        let dt = 1.0 / 240.0;
        for i in 0..(240 * 4) {
            state = self.step(dt, state.value, to, state.velocity);
            if (state.value - to).abs() < 0.002 && state.velocity.abs() < 0.02 {
                return i as f32 * dt;
            }
        }
        4.0
    }

    /// The largest overshoot past `to`, as a fraction of the distance. Used by
    /// the motion tests to prove `POP` actually pops and `SMOOTH` does not.
    pub fn overshoot(self, from: f32, to: f32) -> f32 {
        let distance = (to - from).abs().max(1e-6);
        let steps = 480;
        let dt = 1.0 / 240.0;
        let mut state = SpringState {
            value: from,
            velocity: 0.0,
        };
        // Only motion *past* the target counts: an overdamped spring
        // approaches from one side and must report zero.
        let direction = (to - from).signum();
        let mut peak = to;
        for _ in 0..steps {
            state = self.step(dt, state.value, to, state.velocity);
            if (state.value - to) * direction > (peak - to) * direction {
                peak = state.value;
            }
        }
        (((peak - to) * direction) / distance).max(0.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpringState {
    pub value: f32,
    pub velocity: f32,
}

// ---------------------------------------------------------------------------
// Fade and slide
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub duration: f32,
}

impl Fade {
    pub const FAST: Fade = Fade { duration: 0.12 };
    pub const NORMAL: Fade = Fade { duration: 0.20 };
    pub const SLOW: Fade = Fade { duration: 0.32 };

    /// 0 → 1 over `duration` seconds, eased out.
    pub fn value(self, t: f32) -> f32 {
        ease_out_cubic(t / self.duration.max(0.001))
    }

    pub fn is_animating(self, t: f32) -> bool {
        t < self.duration
    }
}

/// Vertical slide in points: `from_px` at t = 0, 0 at the end.
pub fn slide(t: f32, duration: f32, from_px: f32) -> f32 {
    let p = ease_out_cubic(t / duration.max(0.001));
    from_px * (1.0 - p)
}

// ---------------------------------------------------------------------------
// Presence (enter / exit)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Presence {
    /// Not mounted at all.
    #[default]
    Gone,
    Entering { elapsed: f32 },
    Visible,
    Exiting { elapsed: f32 },
}

impl Presence {
    pub fn for_target(visible: bool) -> Presence {
        if visible {
            Presence::Entering { elapsed: 0.0 }
        } else {
            Presence::Gone
        }
    }

    /// Advance with the frame delta and the state the view wants.
    pub fn update(&mut self, dt: f32, visible: bool, duration: f32) {
        let dt = dt.max(0.0);
        match self {
            Presence::Gone if visible => *self = Presence::Entering { elapsed: dt },
            Presence::Entering { elapsed } => {
                if visible {
                    let next = *elapsed + dt;
                    *self = if next >= duration {
                        Presence::Visible
                    } else {
                        Presence::Entering { elapsed: next }
                    };
                } else {
                    *self = Presence::Exiting {
                        elapsed: 0.0,
                    };
                }
            }
            Presence::Visible if !visible => {
                *self = Presence::Exiting { elapsed: dt };
            }
            Presence::Exiting { elapsed } => {
                if visible {
                    *self = Presence::Entering { elapsed: 0.0 };
                } else {
                    let next = *elapsed + dt;
                    *self = if next >= duration {
                        Presence::Gone
                    } else {
                        Presence::Exiting { elapsed: next }
                    };
                }
            }
            _ => {}
        }
    }

    /// 0 = fully out, 1 = fully in. Monotonic while entering or exiting.
    pub fn progress(&self, duration: f32) -> f32 {
        match self {
            Presence::Gone => 0.0,
            Presence::Visible => 1.0,
            Presence::Entering { elapsed } => ease_out_cubic(elapsed / duration.max(0.001)),
            Presence::Exiting { elapsed } => {
                1.0 - ease_out_cubic(elapsed / duration.max(0.001))
            }
        }
    }

    pub fn mounted(&self) -> bool {
        !matches!(self, Presence::Gone)
    }

    pub fn animating(&self) -> bool {
        matches!(self, Presence::Entering { .. } | Presence::Exiting { .. })
    }
}

// ---------------------------------------------------------------------------
// Matched geometry / origin scale
// ---------------------------------------------------------------------------

/// Linear interpolation between two `[x, y, w, h]` rects, for a `matched`
/// flight that is tested rather than screenshotted.
pub fn lerp_rect(from: [f32; 4], to: [f32; 4], t: f32) -> [f32; 4] {
    let t = clamp01(t);
    [
        lerp(from[0], to[0], t),
        lerp(from[1], to[1], t),
        lerp(from[2], to[2], t),
        lerp(from[3], to[3], t),
    ]
}

/// The scale of an element growing out of its own corner: `from` at t = 0,
/// `to` at the end. The emoji picker and the reaction pop both use this shape.
pub fn origin_scale(t: f32, duration: f32, from: f32, to: f32) -> f32 {
    let p = ease_out_cubic(t / duration.max(0.001));
    lerp(from, to, p)
}

/// The visual offset of a scale about an origin inside a rect. `origin` is in
/// 0..1 across the rect's width/height. Scaling about the centre keeps a card
/// still; scaling about the button's corner makes it grow *out of* the button.
pub fn scaled_offset(rect: [f32; 4], origin: (f32, f32), scale: f32) -> (f32, f32) {
    let px = rect[0] + rect[2] * origin.0;
    let py = rect[1] + rect[3] * origin.1;
    let dx = px - (rect[0] + rect[2] / 2.0);
    let dy = py - (rect[1] + rect[3] / 2.0);
    (dx * (1.0 - scale), dy * (1.0 - scale))
}

/// A small wave used for the reaction pop: a single underdamped bounce whose
/// peak is `1 + peak` at `t ≈ 0.12 s` and `1.0` by `settle`.
pub fn bounce(t: f32, peak: f32, settle: f32) -> f32 {
    if t >= settle {
        return 1.0;
    }
    let w = 2.0 * PI / settle;
    1.0 + peak * (-4.0 * t / settle).exp() * (w * t).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_overshoots_and_smooth_does_not() {
        let pop = Spring::POP.overshoot(0.0, 1.0);
        let smooth = Spring::SMOOTH.overshoot(0.0, 1.0);
        assert!(pop > 0.01, "POP should overshoot, got {pop}");
        assert!(smooth < 0.01, "SMOOTH should not overshoot, got {smooth}");
    }

    #[test]
    fn springs_are_deterministic_and_settle() {
        let a = Spring::POP.at(0.35, 0.0, 1.0);
        let b = Spring::POP.at(0.35, 0.0, 1.0);
        assert_eq!(a, b);
        assert!((a - 1.0).abs() < 0.02, "POP at 0.35 s is {a}");
        assert!(Spring::SETTLE.settle_time(0.0, 1.0) < 1.0);
    }

    #[test]
    fn fades_are_monotonic_and_bounded() {
        let fade = Fade::NORMAL;
        let mut last = 0.0;
        for i in 0..=20 {
            let v = fade.value(i as f32 * 0.01);
            assert!((0.0..=1.0).contains(&v));
            assert!(v >= last);
            last = v;
        }
        assert_eq!(fade.value(0.0), 0.0);
        assert_eq!(fade.value(0.2), 1.0);
        assert!(!fade.is_animating(0.25));
    }

    #[test]
    fn slides_start_at_the_offset_and_end_at_zero() {
        assert_eq!(slide(0.0, 0.2, 12.0), 12.0);
        assert_eq!(slide(0.2, 0.2, 12.0), 0.0);
        assert!(slide(0.05, 0.2, 12.0) < 12.0);
    }

    #[test]
    fn presence_enter_exit_reaches_both_ends_and_stops() {
        let mut p = Presence::for_target(true);
        assert!(p.animating());
        for _ in 0..30 {
            p.update(1.0 / 60.0, true, 0.2);
        }
        assert_eq!(p, Presence::Visible);
        assert_eq!(p.progress(0.2), 1.0);
        p.update(1.0 / 60.0, false, 0.2);
        for _ in 0..30 {
            p.update(1.0 / 60.0, false, 0.2);
        }
        assert_eq!(p, Presence::Gone);
        assert!(!p.mounted());
        assert_eq!(p.progress(0.2), 0.0);
    }

    #[test]
    fn presence_reverses_mid_exit() {
        let mut p = Presence::Exiting { elapsed: 0.05 };
        p.update(1.0 / 60.0, true, 0.2);
        assert!(matches!(p, Presence::Entering { .. }));
        // The reverse starts from the beginning of the enter curve.
        assert_eq!(p.progress(0.2), 0.0);
        p.update(1.0 / 60.0, true, 0.2);
        assert!(p.progress(0.2) > 0.0);
    }

    #[test]
    fn matched_rect_interpolates_both_ends() {
        let a = [0.0, 0.0, 100.0, 50.0];
        let b = [10.0, 20.0, 300.0, 150.0];
        assert_eq!(lerp_rect(a, b, 0.0), a);
        assert_eq!(lerp_rect(a, b, 1.0), b);
        let mid = lerp_rect(a, b, 0.5);
        assert!((mid[2] - 200.0).abs() < 0.01);
    }

    #[test]
    fn origin_scale_grows_from_the_corner() {
        let rect = [100.0, 100.0, 200.0, 100.0];
        // Scaling *down* about the bottom-left keeps that corner fixed and pulls
        // the centre toward it: left and down.
        let (dx, dy) = scaled_offset(rect, (0.0, 1.0), 0.9);
        assert!(dx < 0.0, "shrinks toward the left edge: {dx}");
        assert!(dy > 0.0, "shrinks toward the bottom edge: {dy}");
        // A picker growing *out of* that corner moves right and up.
        let (dx, dy) = scaled_offset(rect, (0.0, 1.0), 1.1);
        assert!(dx > 0.0 && dy < 0.0, "grows out of the corner: {dx}, {dy}");
        assert_eq!(origin_scale(0.0, 0.2, 0.9, 1.0), 0.9);
        assert_eq!(origin_scale(0.2, 0.2, 0.9, 1.0), 1.0);
    }

    #[test]
    fn bounce_peaks_then_settles() {
        let peak = (0..40)
            .map(|i| bounce(i as f32 * 0.01, 0.09, 0.3))
            .fold(0.0_f32, f32::max);
        assert!(peak > 1.0, "bounce should overshoot, got {peak}");
        assert_eq!(bounce(0.35, 0.09, 0.3), 1.0);
    }
}
