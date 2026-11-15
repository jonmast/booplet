//! Custom Cairo drawing: the icon set, avatars and network badges.
//!
//! Everything is drawn on a 24×24 design grid and scaled, so a `DrawingArea` is the
//! only per-row widget we allocate — no image files, no extra CSS providers per row.

use gtk::cairo::{Context, FontSlant, FontWeight, LineCap, LineJoin};
use gtk::prelude::*;

use crate::model::{Network, SendStatus};
use crate::util;

pub type Rgb = (f64, f64, f64);

// ---------------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------------

pub fn rgb(hex: &str) -> Rgb {
    util::parse_hex(hex)
}

pub fn hex(c: Rgb) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        (c.0 * 255.0) as u8,
        (c.1 * 255.0) as u8,
        (c.2 * 255.0) as u8
    )
}

pub fn network_color(n: Network) -> Rgb {
    match n {
        Network::IMessage => rgb("#3fb950"),
        Network::Sms => rgb("#4c8df6"),
        Network::WhatsApp => rgb("#22c05a"),
        Network::Signal => rgb("#3a76f0"),
        Network::Telegram => rgb("#38a9e8"),
        Network::Discord => rgb("#7a6cf5"),
        Network::Other => rgb("#7b7a86"),
    }
}

/// A neutral ink that reads on both light and dark surfaces.
/// Legacy neutral; prefer `ink()` which follows the active theme.
pub const INK: Rgb = (0.55, 0.54, 0.59);

/// Background of the inbox surface, tracked so badges can draw a matching ring.
static DARK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_dark(dark: bool) {
    DARK.store(dark, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_dark() -> bool {
    DARK.load(std::sync::atomic::Ordering::Relaxed)
}

/// Foreground for line icons: legible on both the light and dark surfaces.
pub fn ink() -> Rgb {
    if is_dark() {
        (0.70, 0.69, 0.76)
    } else {
        (0.35, 0.33, 0.41)
    }
}

pub fn accent() -> Rgb {
    if is_dark() {
        rgb("#7d7cf7")
    } else {
        rgb("#5a5bd6")
    }
}

pub fn surface() -> Rgb {
    if is_dark() {
        rgb("#17161c")
    } else {
        rgb("#ffffff")
    }
}

pub fn danger() -> Rgb {
    if is_dark() {
        rgb("#ff7a70")
    } else {
        rgb("#c62828")
    }
}

pub fn set_source(cr: &Context, c: Rgb, a: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, a);
}

// ---------------------------------------------------------------------------
// Glyphs
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Glyph {
    Inbox,
    Archive,
    Flag,
    Bookmark,
    BellOff,
    Search,
    Plus,
    Send,
    Attach,
    Smile,
    Mic,
    Check,
    ChevronDown,
    Close,
    ChevronLeft,
    ChevronRight,
    Sun,
    Moon,
    Info,
    Photo,
    Play,
    Pause,
    File,
    Reply,
    Sliders,
    Hash,
    Spark,
    ArrowDown,
    Menu,
    Minus,
    Square,
    Phone,
}

pub fn glyph(cr: &Context, kind: Glyph, size: f64, color: Rgb, alpha: f64) {
    if size <= 0.0 {
        return;
    }
    cr.save();
    cr.scale(size / 24.0, size / 24.0);
    set_source(cr, color, alpha);
    cr.set_line_width(1.9);
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);

    match kind {
        Glyph::Inbox => {
            // tray: bottom rounded box with a slot
            cr.new_path();
            cr.move_to(3.5, 13.0);
            cr.line_to(8.5, 13.0);
            cr.line_to(10.0, 15.8);
            cr.line_to(14.0, 15.8);
            cr.line_to(15.5, 13.0);
            cr.line_to(20.5, 13.0);
            stroke(cr);
            cr.new_path();
            cr.move_to(3.5, 13.0);
            cr.line_to(3.5, 15.0);
            cr.curve_to(3.5, 19.0, 5.0, 20.5, 8.5, 20.5);
            cr.line_to(15.5, 20.5);
            cr.curve_to(19.0, 20.5, 20.5, 19.0, 20.5, 15.0);
            cr.line_to(20.5, 13.0);
            stroke(cr);
        }
        Glyph::Archive => {
            round_rect(cr, 3.5, 4.0, 17.0, 4.6, 1.6);
            stroke(cr);
            cr.new_path();
            cr.move_to(5.2, 8.6);
            cr.line_to(5.2, 18.0);
            cr.curve_to(5.2, 20.0, 6.0, 20.6, 7.8, 20.6);
            cr.line_to(16.2, 20.6);
            cr.curve_to(18.0, 20.6, 18.8, 20.0, 18.8, 18.0);
            cr.line_to(18.8, 8.6);
            stroke(cr);
            cr.new_path();
            cr.move_to(10.0, 12.4);
            cr.line_to(14.0, 12.4);
            stroke(cr);
        }
        Glyph::Flag => {
            cr.new_path();
            cr.move_to(6.5, 3.5);
            cr.line_to(6.5, 20.5);
            stroke(cr);
            cr.new_path();
            cr.move_to(6.5, 4.8);
            cr.line_to(17.5, 4.8);
            cr.line_to(14.4, 8.8);
            cr.line_to(17.5, 12.8);
            cr.line_to(6.5, 12.8);
            cr.close_path();
            fill(cr);
        }
        Glyph::Bookmark => {
            cr.new_path();
            cr.move_to(7.0, 3.8);
            cr.line_to(17.0, 3.8);
            cr.line_to(17.0, 20.6);
            cr.line_to(12.0, 16.2);
            cr.line_to(7.0, 20.6);
            cr.close_path();
            stroke(cr);
        }
        Glyph::BellOff => {
            cr.new_path();
            cr.move_to(6.6, 16.4);
            cr.line_to(7.4, 10.2);
            cr.curve_to(7.8, 6.6, 9.4, 4.6, 12.0, 4.6);
            cr.curve_to(14.6, 4.6, 16.2, 6.6, 16.6, 10.2);
            cr.line_to(17.4, 16.4);
            cr.line_to(6.6, 16.4);
            stroke(cr);
            cr.new_path();
            cr.move_to(12.0, 16.6);
            cr.line_to(12.0, 19.6);
            stroke(cr);
            cr.new_path();
            cr.move_to(4.4, 4.2);
            cr.line_to(19.6, 19.8);
            stroke(cr);
        }
        Glyph::Search => {
            cr.arc(10.6, 10.6, 6.2, 0.0, std::f64::consts::TAU);
            stroke(cr);
            cr.new_path();
            cr.move_to(15.4, 15.4);
            cr.line_to(20.4, 20.4);
            stroke(cr);
        }
        Glyph::Plus => {
            cr.new_path();
            cr.move_to(12.0, 4.8);
            cr.line_to(12.0, 19.2);
            cr.move_to(4.8, 12.0);
            cr.line_to(19.2, 12.0);
            stroke(cr);
        }
        Glyph::Send => {
            cr.new_path();
            cr.move_to(12.0, 19.5);
            cr.line_to(12.0, 5.2);
            cr.move_to(5.8, 11.2);
            cr.line_to(12.0, 5.0);
            cr.line_to(18.2, 11.2);
            stroke(cr);
        }
        Glyph::Attach => {
            cr.new_path();
            cr.move_to(16.4, 7.6);
            cr.line_to(8.6, 15.2);
            cr.curve_to(7.2, 16.6, 7.2, 18.6, 8.7, 19.9);
            cr.curve_to(10.0, 21.2, 12.0, 21.1, 13.3, 19.7);
            cr.line_to(19.4, 13.4);
            cr.curve_to(21.0, 11.8, 21.0, 9.2, 19.4, 7.6);
            cr.curve_to(17.8, 6.0, 15.4, 6.0, 13.8, 7.6);
            cr.line_to(6.9, 14.6);
            stroke(cr);
        }
        Glyph::Smile => {
            cr.arc(12.0, 12.0, 8.4, 0.0, std::f64::consts::TAU);
            stroke(cr);
            set_source(cr, color, alpha);
            cr.arc(9.2, 10.2, 1.05, 0.0, std::f64::consts::TAU);
            cr.fill();
            cr.arc(14.8, 10.2, 1.05, 0.0, std::f64::consts::TAU);
            cr.fill();
            cr.new_path();
            cr.move_to(8.6, 14.4);
            cr.curve_to(9.8, 16.4, 14.2, 16.4, 15.4, 14.4);
            stroke(cr);
        }
        Glyph::Mic => {
            round_rect(cr, 9.2, 3.2, 5.6, 11.2, 2.8);
            stroke(cr);
            cr.new_path();
            cr.move_to(6.6, 11.4);
            cr.curve_to(6.6, 17.0, 9.4, 18.6, 12.0, 18.6);
            cr.curve_to(14.6, 18.6, 17.4, 17.0, 17.4, 11.4);
            stroke(cr);
            cr.new_path();
            cr.move_to(12.0, 18.8);
            cr.line_to(12.0, 21.4);
            cr.move_to(8.6, 21.4);
            cr.line_to(15.4, 21.4);
            stroke(cr);
        }
        Glyph::Check => {
            cr.new_path();
            cr.move_to(5.0, 12.8);
            cr.line_to(9.8, 17.8);
            cr.line_to(19.0, 6.6);
            stroke(cr);
        }
        Glyph::ChevronDown => {
            cr.new_path();
            cr.move_to(6.6, 9.4);
            cr.line_to(12.0, 14.8);
            cr.line_to(17.4, 9.4);
            stroke(cr);
        }
        Glyph::Close => {
            cr.new_path();
            cr.move_to(6.4, 6.4);
            cr.line_to(17.6, 17.6);
            cr.move_to(17.6, 6.4);
            cr.line_to(6.4, 17.6);
            stroke(cr);
        }
        Glyph::ChevronLeft => {
            cr.new_path();
            cr.move_to(14.6, 6.6);
            cr.line_to(9.2, 12.0);
            cr.line_to(14.6, 17.4);
            stroke(cr);
        }
        Glyph::ChevronRight => {
            cr.new_path();
            cr.move_to(9.4, 6.6);
            cr.line_to(14.8, 12.0);
            cr.line_to(9.4, 17.4);
            stroke(cr);
        }
        Glyph::Sun => {
            cr.arc(12.0, 12.0, 4.2, 0.0, std::f64::consts::TAU);
            stroke(cr);
            for i in 0..8 {
                let a = i as f64 * std::f64::consts::TAU / 8.0;
                cr.new_path();
                cr.move_to(12.0 + a.cos() * 7.2, 12.0 + a.sin() * 7.2);
                cr.line_to(12.0 + a.cos() * 9.6, 12.0 + a.sin() * 9.6);
                stroke(cr);
            }
        }
        Glyph::Moon => {
            cr.new_path();
            cr.move_to(20.0, 14.6);
            cr.curve_to(18.6, 18.8, 14.0, 21.2, 9.8, 19.8);
            cr.curve_to(5.4, 18.4, 3.0, 13.6, 4.4, 9.4);
            cr.curve_to(5.2, 6.9, 7.2, 4.9, 9.7, 4.1);
            cr.curve_to(7.8, 8.4, 9.4, 13.4, 13.6, 15.3);
            cr.curve_to(15.9, 16.3, 18.4, 16.1, 20.0, 14.6);
            cr.close_path();
            fill(cr);
        }
        Glyph::Info => {
            cr.arc(12.0, 12.0, 8.4, 0.0, std::f64::consts::TAU);
            stroke(cr);
            cr.new_path();
            cr.move_to(12.0, 10.8);
            cr.line_to(12.0, 16.6);
            stroke(cr);
            set_source(cr, color, alpha);
            cr.arc(12.0, 7.6, 1.1, 0.0, std::f64::consts::TAU);
            cr.fill();
        }
        Glyph::Photo => {
            round_rect(cr, 3.4, 5.0, 17.2, 14.0, 2.6);
            stroke(cr);
            cr.arc(8.8, 10.0, 1.6, 0.0, std::f64::consts::TAU);
            stroke(cr);
            cr.new_path();
            cr.move_to(4.4, 17.4);
            cr.line_to(9.8, 12.2);
            cr.line_to(13.6, 16.0);
            cr.line_to(16.4, 13.2);
            cr.line_to(19.8, 16.6);
            stroke(cr);
        }
        Glyph::Play => {
            cr.new_path();
            cr.move_to(8.0, 4.8);
            cr.line_to(19.4, 12.0);
            cr.line_to(8.0, 19.2);
            cr.close_path();
            fill(cr);
        }
        Glyph::Pause => {
            round_rect(cr, 7.6, 5.4, 3.2, 13.2, 0.9);
            fill(cr);
            round_rect(cr, 13.2, 5.4, 3.2, 13.2, 0.9);
            fill(cr);
        }
        Glyph::File => {
            cr.new_path();
            cr.move_to(6.2, 3.6);
            cr.line_to(13.6, 3.6);
            cr.line_to(18.0, 8.0);
            cr.line_to(18.0, 20.4);
            cr.line_to(6.2, 20.4);
            cr.close_path();
            stroke(cr);
            cr.new_path();
            cr.move_to(13.4, 3.8);
            cr.line_to(13.4, 8.2);
            cr.line_to(17.8, 8.2);
            stroke(cr);
        }
        Glyph::Reply => {
            cr.new_path();
            cr.move_to(9.4, 5.6);
            cr.line_to(4.2, 10.8);
            cr.line_to(9.4, 16.0);
            stroke(cr);
            cr.new_path();
            cr.move_to(4.4, 10.8);
            cr.line_to(12.6, 10.8);
            cr.curve_to(18.2, 10.8, 20.4, 13.6, 20.0, 19.4);
            stroke(cr);
        }
        Glyph::Sliders => {
            for (y, x) in [(7.0, 9.4), (12.0, 15.0), (17.0, 7.2)] {
                cr.new_path();
                cr.move_to(3.8, y);
                cr.line_to(20.2, y);
                stroke(cr);
                set_source(cr, color, alpha);
                cr.arc(x, y, 2.3, 0.0, std::f64::consts::TAU);
                cr.fill_preserve();
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
                cr.fill_preserve();
                set_source(cr, color, alpha);
                cr.set_line_width(1.9);
                cr.stroke();
            }
        }
        Glyph::Hash => {
            cr.new_path();
            cr.move_to(9.0, 3.6);
            cr.line_to(7.0, 20.4);
            cr.move_to(17.0, 3.6);
            cr.line_to(15.0, 20.4);
            stroke(cr);
            cr.new_path();
            cr.move_to(4.4, 9.2);
            cr.line_to(20.0, 9.2);
            cr.move_to(4.0, 15.2);
            cr.line_to(19.6, 15.2);
            stroke(cr);
        }
        Glyph::Spark => {
            cr.new_path();
            cr.move_to(12.0, 3.4);
            cr.line_to(13.9, 9.6);
            cr.line_to(20.4, 11.8);
            cr.line_to(13.9, 14.2);
            cr.line_to(12.0, 20.6);
            cr.line_to(10.1, 14.2);
            cr.line_to(3.6, 11.8);
            cr.line_to(10.1, 9.6);
            cr.close_path();
            fill(cr);
        }
        Glyph::Phone => {
            // simple handset silhouette
            cr.new_path();
            cr.move_to(7.0, 3.2);
            cr.curve_to(5.6, 3.2, 4.6, 4.2, 4.8, 5.8);
            cr.curve_to(5.6, 12.6, 10.4, 18.2, 17.2, 19.2);
            cr.curve_to(18.8, 19.4, 19.8, 18.4, 19.8, 17.0);
            cr.line_to(19.8, 14.6);
            cr.curve_to(19.8, 13.6, 19.2, 12.8, 18.2, 12.5);
            cr.line_to(15.2, 11.8);
            cr.curve_to(14.4, 11.6, 13.6, 11.9, 13.0, 12.5);
            cr.line_to(11.6, 13.9);
            cr.curve_to(9.4, 12.8, 7.6, 11.0, 6.5, 8.8);
            cr.line_to(7.9, 7.4);
            cr.curve_to(8.5, 6.8, 8.8, 6.0, 8.6, 5.2);
            cr.line_to(7.9, 4.2);
            cr.curve_to(7.6, 3.6, 7.4, 3.2, 7.0, 3.2);
            cr.close_path();
            fill(cr);
        }
        Glyph::Minus => {
            cr.new_path();
            cr.move_to(5.0, 12.0);
            cr.line_to(19.0, 12.0);
            stroke(cr);
        }
        Glyph::Square => {
            round_rect(cr, 5.6, 5.6, 12.8, 12.8, 2.4);
            stroke(cr);
        }
        Glyph::Menu => {
            cr.new_path();
            cr.move_to(3.8, 7.0);
            cr.line_to(20.2, 7.0);
            cr.move_to(3.8, 12.0);
            cr.line_to(20.2, 12.0);
            cr.move_to(3.8, 17.0);
            cr.line_to(20.2, 17.0);
            stroke(cr);
        }
        Glyph::ArrowDown => {
            cr.new_path();
            cr.move_to(12.0, 4.6);
            cr.line_to(12.0, 19.0);
            cr.move_to(5.8, 12.8);
            cr.line_to(12.0, 19.2);
            cr.line_to(18.2, 12.8);
            stroke(cr);
        }
    }
    cr.restore();
}

fn path(cr: &Context, pts: &[(f64, f64)]) {
    if let Some((x, y)) = pts.first() {
        cr.move_to(*x, *y);
    }
    for (x, y) in &pts[1..] {
        cr.line_to(*x, *y);
    }
}

fn stroke(cr: &Context) {
    let _ = cr.stroke();
}

fn fill(cr: &Context) {
    let _ = cr.fill();
}

pub fn round_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        std::f64::consts::PI * 1.5,
    );
    cr.close_path();
}

// ---------------------------------------------------------------------------
// Widget helpers
// ---------------------------------------------------------------------------

/// A fixed-size icon drawn with Cairo. Cheap: no texture, no icon theme lookup.
pub fn icon(kind: Glyph, size: i32, color: Rgb, alpha: f64) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.add_css_class("bp-glyph");
    area.set_draw_func(move |_a, cr, w, h| {
        cr.save();
        cr.translate(
            (w as f64 - size as f64) / 2.0,
            (h as f64 - size as f64) / 2.0,
        );
        glyph(cr, kind, size as f64, color, alpha);
        cr.restore();
    });
    area
}

/// Delivery state for outgoing messages: drawn checks, not text glyphs.
///
/// * `Sent` — one check.
/// * `Delivered` — two checks, muted.
/// * `Read` — two checks, bright (blue on WhatsApp, pale blue elsewhere) so the
///   state is distinguishable from "delivered" on the purple bubble gradient.
/// * `Sending` — three dots.
///
/// `network` is a styling hook today (Discord/Other callers pass `None` status
/// and never draw); WhatsApp's blue read receipt is the one visual difference.
pub fn draw_delivery_ticks(
    cr: &Context,
    w: f64,
    h: f64,
    status: SendStatus,
    network: Network,
    own: bool,
    _dark: bool,
) {
    let check = |cr: &Context, dx: f64, color: Rgb, alpha: f64, width: f64| {
        cr.save();
        cr.translate(dx, 0.0);
        set_source(cr, color, alpha);
        cr.set_line_width(width);
        cr.set_line_cap(LineCap::Round);
        cr.set_line_join(LineJoin::Round);
        cr.new_path();
        cr.move_to(0.0, h * 0.52);
        cr.line_to(w * 0.16, h * 0.88);
        cr.line_to(w * 0.40, h * 0.18);
        stroke(cr);
        cr.restore();
    };
    let second = w * 0.20;
    let (base, alpha, width) = if own {
        ((1.0, 1.0, 1.0), 0.62, 1.5)
    } else {
        (ink(), 0.62, 1.5)
    };
    match status {
        SendStatus::Sending => {
            let c = if own { (1.0, 1.0, 1.0) } else { ink() };
            for i in 0..3 {
                let x = w * (0.16 + i as f64 * 0.28);
                set_source(cr, c, 0.75);
                cr.arc(x, h * 0.5, 1.15, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
        }
        SendStatus::Sent => check(cr, w * 0.30, base, alpha, width),
        SendStatus::Delivered => {
            check(cr, w * 0.26, base, alpha, width);
            check(cr, w * 0.26 + second, base, alpha, width);
        }
        SendStatus::Read => {
            let (color, a) = if network == Network::WhatsApp {
                (rgb("#8ad8f2"), 1.0)
            } else if own {
                (rgb("#cbe6ff"), 1.0)
            } else {
                (accent(), 1.0)
            };
            check(cr, w * 0.26, color, a, 1.7);
            check(cr, w * 0.26 + second, color, a, 1.7);
        }
        SendStatus::None | SendStatus::Failed => {}
    }
}

/// An icon whose colour is resolved at draw time (theme-aware).
pub fn icon_themed(kind: Glyph, size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.add_css_class("bp-glyph");
    area.set_draw_func(move |_a, cr, w, h| {
        cr.save();
        cr.translate(
            (w as f64 - size as f64) / 2.0,
            (h as f64 - size as f64) / 2.0,
        );
        glyph(cr, kind, size as f64, ink(), 1.0);
        cr.restore();
    });
    area
}

/// An icon whose colour is chosen dynamically (e.g. accent when a rail item is active).
pub fn icon_with(kind: Glyph, size: i32, color: impl Fn() -> Rgb + 'static) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.add_css_class("bp-glyph");
    area.set_draw_func(move |_a, cr, w, h| {
        cr.save();
        cr.translate(
            (w as f64 - size as f64) / 2.0,
            (h as f64 - size as f64) / 2.0,
        );
        glyph(cr, kind, size as f64, color(), 1.0);
        cr.restore();
    });
    area
}

pub fn icon_button(kind: Glyph, size: i32, tooltip: &str) -> gtk::Button {
    let btn = gtk::Button::new();
    btn.add_css_class("bp-iconbtn");
    btn.set_child(Some(&icon_themed(kind, size)));
    btn.set_tooltip_text(Some(tooltip));
    btn.set_valign(gtk::Align::Center);
    btn
}

// ---------------------------------------------------------------------------
// Avatars
// ---------------------------------------------------------------------------

pub fn avatar(label: String, seed: u64, is_dm: bool, size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.add_css_class("bp-avatar");
    area.set_draw_func(move |_a, cr, w, h| {
        let s = w.min(h) as f64;
        draw_avatar(cr, s, &label, seed, is_dm);
    });
    area
}

/// Avatar with the full payload: phone senders, group member composites, and a
/// reserved bottom-right corner for the network badge (so initials never clip).
pub fn chat_avatar(
    label: String,
    seed: u64,
    is_dm: bool,
    phone: bool,
    members: Vec<String>,
    size: i32,
    corner: bool,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.add_css_class("bp-avatar");
    area.set_draw_func(move |_a, cr, w, h| {
        let s = w.min(h) as f64;
        draw_chat_avatar(cr, s, &label, seed, is_dm, phone, &members, corner);
    });
    area
}

/// Draw a decoded texture into `w × h`, covering the box (centre-cropped) with
/// rounded corners. Used for avatars and image thumbnails.
pub fn draw_texture_cover(
    cr: &Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    texture: &gtk::cairo::ImageSurface,
    radius: f64,
) {
    let (tw, th) = (texture.width() as f64, texture.height() as f64);
    if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    cr.save();
    round_rect(cr, x, y, w, h, radius);
    cr.clip();
    let scale = (w / tw).max(h / th);
    cr.translate(x + w / 2.0, y + h / 2.0);
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(texture, -tw / 2.0, -th / 2.0);
    cr.rectangle(-tw / 2.0, -th / 2.0, tw, th);
    let _ = cr.fill();
    cr.restore();
}

pub fn draw_avatar(cr: &Context, size: f64, label: &str, seed: u64, is_dm: bool) {
    draw_chat_avatar(cr, size, label, seed, is_dm, false, &[], false);
}

/// - `corner`: leave the bottom-right corner free (a network badge sits there).
pub fn draw_chat_avatar(
    cr: &Context,
    box_size: f64,
    label: &str,
    seed: u64,
    is_dm: bool,
    phone: bool,
    members: &[String],
    corner: bool,
) {
    // The disc is 2 px smaller than its box when a badge is present, and initials
    // are nudged up-left so the badge never covers a glyph.
    let size = if corner { box_size - 2.0 } else { box_size };
    let idx = util::color_index(seed);
    let base = util::avatar_color(idx);

    if !is_dm {
        draw_group_avatar(cr, size, seed, members);
        return;
    }

    set_source(cr, base, 1.0);
    cr.arc(
        size / 2.0,
        size / 2.0,
        size / 2.0,
        0.0,
        std::f64::consts::TAU,
    );
    let _ = cr.fill();

    if phone {
        let g = size * 0.52;
        cr.save();
        cr.translate(
            size / 2.0 - g / 2.0 + if corner { -1.5 } else { 0.0 },
            size / 2.0 - g / 2.0 + if corner { -1.5 } else { 0.0 },
        );
        glyph(cr, Glyph::Phone, g, (1.0, 1.0, 1.0), 0.95);
        cr.restore();
        return;
    }

    cr.save();
    if corner {
        cr.translate(-1.5, -1.5);
    }
    draw_initials(cr, size, label, 1.0, if corner { 0.32 } else { 0.36 });
    cr.restore();
}

/// Deterministic 2×2 composite of member initials, each cell its own colour.
fn draw_group_avatar(cr: &Context, size: f64, seed: u64, members: &[String]) {
    let gap = (size * 0.06).max(1.5);
    let cell = (size - gap) / 2.0;
    let count = members.len().max(1);
    for cell_idx in 0..4 {
        let col = (cell_idx % 2) as f64;
        let row = (cell_idx / 2) as f64;
        let x = col * (cell + gap);
        let y = row * (cell + gap);
        // each person keeps the same colour they have as a DM avatar
        let member = members.get(cell_idx % count);
        let color = match member {
            Some(name) => util::avatar_color(util::color_index(util::hash64(name))),
            None => util::avatar_color(util::color_index(seed + cell_idx as u64 * 7)),
        };
        set_source(cr, color, 1.0);
        round_rect(cr, x, y, cell, cell, cell * 0.32);
        let _ = cr.fill();
        if let Some(name) = member {
            let letter = name
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            draw_centered(cr, x, y, cell, &letter, cell * 0.46);
        }
    }
}

fn draw_initials(cr: &Context, size: f64, label: &str, alpha: f64, scale: f64) {
    let fs = (size
        * if label.chars().count() > 1 {
            scale
        } else {
            scale + 0.06
        })
    .max(7.0);
    draw_centered(cr, 0.0, 0.0, size, label, fs);
    let _ = alpha;
}

fn draw_centered(cr: &Context, x: f64, y: f64, size: f64, text: &str, font_size: f64) {
    cr.select_font_face("DejaVu Sans", FontSlant::Normal, FontWeight::Bold);
    cr.set_font_size(font_size);
    if let Ok(ext) = cr.text_extents(text) {
        let tx = x + (size - ext.width()) / 2.0 - ext.x_bearing();
        let ty = y + (size - ext.height()) / 2.0 - ext.y_bearing();
        cr.move_to(tx, ty);
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        let _ = cr.show_text(text);
    }
}

// ---------------------------------------------------------------------------
// Network badge
// ---------------------------------------------------------------------------

pub fn network_badge(network: Network, size: i32, ring: Option<Rgb>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.add_css_class("bp-netbadge");
    area.set_draw_func(move |_a, cr, w, h| {
        draw_network_badge(cr, w.min(h) as f64, network, ring, false);
    });
    area
}

pub fn draw_network_badge(
    cr: &Context,
    size: f64,
    network: Network,
    ring: Option<Rgb>,
    disconnected: bool,
) {
    let c = network_color(network);
    let cx = size / 2.0;
    let cy = size / 2.0;
    if let Some(r) = ring {
        set_source(cr, r, 1.0);
        cr.arc(cx, cy, size / 2.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
    let radius = if ring.is_some() {
        size / 2.0 - 2.0
    } else {
        size / 2.0
    };
    set_source(cr, c, 1.0);
    cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
    let _ = cr.fill();

    // white glyph, 62% of the badge
    let gsize = radius * 1.25;
    cr.save();
    cr.translate(cx - gsize / 2.0, cy - gsize / 2.0);
    let ink = (1.0, 1.0, 1.0);
    match network {
        Network::IMessage => {
            // rounded speech bubble with a tail
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            round_rect(cr, -9.0, -8.6, 18.0, 14.0, 6.0);
            let _ = cr.fill();
            cr.new_path();
            cr.move_to(-3.4, 4.6);
            cr.line_to(-1.0, 9.2);
            cr.line_to(1.8, 4.8);
            cr.close_path();
            let _ = cr.fill();
            cr.restore();
        }
        Network::Sms => {
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            round_rect(cr, -9.0, -6.4, 18.0, 12.8, 3.4);
            let _ = cr.fill();
            cr.restore();
        }
        Network::WhatsApp => {
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            round_rect(cr, -9.0, -9.0, 18.0, 18.0, 9.0);
            let _ = cr.fill();
            // handset cut-out
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            cr.set_operator(gtk::cairo::Operator::Clear);
            cr.new_path();
            cr.move_to(-4.6, -4.0);
            cr.curve_to(-4.6, 2.0, -1.2, 6.2, 3.6, 6.2);
            cr.curve_to(0.4, 4.4, -2.2, 1.0, -4.6, -4.0);
            cr.close_path();
            let _ = cr.fill();
            cr.set_operator(gtk::cairo::Operator::Over);
            cr.restore();
        }
        Network::Signal => {
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            round_rect(cr, -9.0, -9.0, 18.0, 18.0, 5.0);
            let _ = cr.fill();
            cr.set_operator(gtk::cairo::Operator::Clear);
            cr.arc(0.0, 0.0, 4.2, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_operator(gtk::cairo::Operator::Over);
            cr.restore();
        }
        Network::Telegram => {
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            cr.new_path();
            cr.move_to(-9.4, -6.6);
            cr.line_to(9.8, -1.4);
            cr.line_to(1.0, 9.4);
            cr.line_to(-0.8, 3.2);
            cr.close_path();
            let _ = cr.fill();
            cr.restore();
        }
        Network::Discord => {
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            round_rect(cr, -9.6, -7.0, 19.2, 14.0, 6.4);
            let _ = cr.fill();
            cr.set_operator(gtk::cairo::Operator::Clear);
            cr.arc(-3.6, 0.0, 1.9, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.arc(3.6, 0.0, 1.9, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.set_operator(gtk::cairo::Operator::Over);
            cr.restore();
        }
        Network::Other => {
            cr.save();
            cr.translate(gsize / 2.0, gsize / 2.0);
            cr.scale(gsize / 24.0, gsize / 24.0);
            set_source(cr, ink, 1.0);
            cr.arc(0.0, 0.0, 5.2, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            cr.restore();
        }
    }
    cr.restore();

    if disconnected {
        set_source(cr, rgb("#e5484d"), 1.0);
        cr.arc(
            size * 0.78,
            size * 0.78,
            size * 0.26,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = cr.fill();
        cr.save();
        cr.translate(size * 0.78 - size * 0.17, size * 0.78 - size * 0.17);
        glyph(cr, Glyph::Close, size * 0.34, (1.0, 1.0, 1.0), 1.0);
        cr.restore();
    }
}

// ---------------------------------------------------------------------------
// Decorative extras
// ---------------------------------------------------------------------------

/// Small coloured presence dot (used by the account rail).
pub fn dot(color: Rgb, size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_can_target(false);
    area.set_draw_func(move |_a, cr, w, h| {
        set_source(cr, color, 1.0);
        cr.arc(
            w as f64 / 2.0,
            h as f64 / 2.0,
            w as f64 / 2.0,
            0.0,
            std::f64::consts::TAU,
        );
        let _ = cr.fill();
    });
    area
}
