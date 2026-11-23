//! Where a remembered window frame is allowed to land (booplet-4da).
//!
//! The settings store remembers the frame the app last closed at. Monitors
//! change (displays are unplugged, resolutions drop, a laptop leaves its dock),
//! so a frame is never applied blindly: [`clamp`] bounds it to the displays the
//! window may open on. The same function is the whole policy, so the tests
//! below are the contract.
//!
//! A position is only clamped when the platform reports one: Wayland hides
//! window positions from clients, so [`crate::settings::WindowFrame::position`]
//! is `None` there and the compositor places the window.

use crate::settings::{MAX_WINDOW, WindowFrame};

/// How much of the display edge a window leaves free, in points, so a maximised
/// frame does not look like a borderless window and a restored one has room.
pub const MARGIN: f32 = 16.0;

/// One display's place on the desktop, as Rune reports it: a physical
/// top-left and size, plus the scale that turns points into pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub position: (i32, i32),
    pub size: (u32, u32),
    pub scale: f64,
}

impl Display {
    /// `width × height` in points.
    fn logical(self) -> (f32, f32) {
        let scale = if self.scale.is_finite() && self.scale > 0.0 {
            self.scale as f32
        } else {
            1.0
        };
        (self.size.0 as f32 / scale, self.size.1 as f32 / scale)
    }

    fn contains(self, point: (i32, i32)) -> bool {
        let (x, y) = self.position;
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        point.0 >= x
            && point.0 < x.saturating_add(w)
            && point.1 >= y
            && point.1 < y.saturating_add(h)
    }
}

/// Keep `frame` inside the displays it may open on.
///
/// The saved position chooses the display: the one containing it, else the
/// largest (the closest thing to "the primary" without asking the platform).
/// The size shrinks to that display's logical size minus [`MARGIN`], never below
/// `min`, and a position is moved so the whole frame is on that display.
/// `maximized` is left alone: it says how to show the frame, not where.
pub fn clamp(frame: WindowFrame, displays: &[Display], min: (f32, f32)) -> WindowFrame {
    let min = (min.0.max(1.0), min.1.max(1.0));
    let mut out = WindowFrame {
        width: if frame.width.is_finite() {
            frame.width
        } else {
            WindowFrame::DEFAULT.width
        },
        height: if frame.height.is_finite() {
            frame.height
        } else {
            WindowFrame::DEFAULT.height
        },
        ..frame
    };

    let chosen = display_for(&out, displays);
    let Some(display) = chosen else {
        // No display to measure against: still bound a corrupt file.
        out.width = out.width.clamp(min.0, MAX_WINDOW);
        out.height = out.height.clamp(min.1, MAX_WINDOW);
        return out;
    };

    let (logical_w, logical_h) = display.logical();
    let max_w = (logical_w - MARGIN).max(min.0);
    let max_h = (logical_h - MARGIN).max(min.1);
    out.width = out.width.clamp(min.0, max_w.min(MAX_WINDOW));
    out.height = out.height.clamp(min.1, max_h.min(MAX_WINDOW));

    if let Some((x, y)) = out.position {
        let scale = if display.scale.is_finite() && display.scale > 0.0 {
            display.scale as f32
        } else {
            1.0
        };
        let w = (out.width * scale).round() as i32;
        let h = (out.height * scale).round() as i32;
        let (dx, dy) = display.position;
        let (dw, dh) = (display.size.0 as i32, display.size.1 as i32);
        let x = if w >= dw {
            dx
        } else {
            x.clamp(dx, dx + dw - w)
        };
        let y = if h >= dh {
            dy
        } else {
            y.clamp(dy, dy + dh - h)
        };
        out.position = Some((x, y));
    }
    out
}

fn display_for(frame: &WindowFrame, displays: &[Display]) -> Option<Display> {
    if let Some(position) = frame.position
        && let Some(display) = displays.iter().find(|display| display.contains(position))
    {
        return Some(*display);
    }
    displays
        .iter()
        .copied()
        .max_by_key(|display| u64::from(display.size.0).saturating_mul(u64::from(display.size.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: (f32, f32) = (360.0, 480.0);

    fn display(x: i32, y: i32, w: u32, h: u32, scale: f64) -> Display {
        Display {
            position: (x, y),
            size: (w, h),
            scale,
        }
    }

    fn frame(width: f32, height: f32, position: Option<(i32, i32)>) -> WindowFrame {
        WindowFrame {
            width,
            height,
            position,
            maximized: false,
        }
    }

    #[test]
    fn a_frame_that_fits_is_left_alone() {
        let displays = [display(0, 0, 1920, 1080, 1.0)];
        let saved = frame(1340.0, 900.0, Some((200, 120)));
        assert_eq!(clamp(saved, &displays, MIN), saved);
    }

    #[test]
    fn an_oversized_frame_is_bounded_to_the_display() {
        let displays = [display(0, 0, 1920, 1080, 1.0)];
        let clamped = clamp(frame(4000.0, 3000.0, None), &displays, MIN);
        assert_eq!(clamped.width, 1920.0 - MARGIN);
        assert_eq!(clamped.height, 1080.0 - MARGIN);
    }

    #[test]
    fn tiny_and_nonsense_frames_open_at_the_minimum() {
        let displays = [display(0, 0, 1920, 1080, 1.0)];
        assert_eq!(clamp(frame(20.0, 30.0, None), &displays, MIN).width, MIN.0);
        assert_eq!(clamp(frame(20.0, 30.0, None), &displays, MIN).height, MIN.1);
        let nonsense = clamp(frame(f32::NAN, f32::INFINITY, None), &displays, MIN);
        assert_eq!(
            nonsense.width,
            WindowFrame::DEFAULT.width.clamp(MIN.0, 1904.0)
        );
        assert!(nonsense.height.is_finite());
    }

    #[test]
    fn an_offscreen_position_is_moved_onto_a_display() {
        let displays = [display(0, 0, 1920, 1080, 1.0)];
        let clamped = clamp(frame(800.0, 600.0, Some((5000, -400))), &displays, MIN);
        assert_eq!(clamped.position, Some((1920 - 800, 0)));
    }

    #[test]
    fn the_saved_position_chooses_the_display() {
        let displays = [
            display(0, 0, 1920, 1080, 1.0),
            display(1920, 0, 2560, 1440, 2.0),
        ];
        // On the second, 2× display: points are half its pixels.
        let clamped = clamp(frame(4000.0, 3000.0, Some((2000, 100))), &displays, MIN);
        assert_eq!(clamped.width, 1280.0 - MARGIN);
        assert_eq!(clamped.height, 720.0 - MARGIN);
        // Shrinking the frame still leaves it fully on that display.
        assert_eq!(clamped.position, Some((1952, 32)));
    }

    #[test]
    fn a_vertical_second_display_keeps_its_own_origin() {
        let displays = [
            display(0, 0, 1920, 1080, 1.0),
            display(0, 1080, 1920, 1080, 1.0),
        ];
        let clamped = clamp(frame(800.0, 600.0, Some((900, 1200))), &displays, MIN);
        assert_eq!(clamped.position, Some((900, 1200)));
    }

    #[test]
    fn maximized_is_carried_through_untouched() {
        let displays = [display(0, 0, 1920, 1080, 1.0)];
        let mut saved = frame(4000.0, 3000.0, Some((-300, -300)));
        saved.maximized = true;
        let clamped = clamp(saved, &displays, MIN);
        assert!(clamped.maximized, "how it shows is not where it sits");
    }

    #[test]
    fn no_display_still_bounds_the_file() {
        let clamped = clamp(frame(1.0, 1.0, Some((10, 10))), &[], MIN);
        assert_eq!((clamped.width, clamped.height), MIN);
        assert_eq!(clamped.position, Some((10, 10)));
    }
}
