//! Small helpers shared by the model and the UI: time formatting, stable hashing,
//! avatar palette generation.

use std::sync::OnceLock;
use std::time::Instant;

use gtk::glib;

static START: OnceLock<Instant> = OnceLock::new();

/// Start the startup trace clock (no-op unless `BOOPLET_STARTUP_TRACE` is set).
pub fn trace_start() {
    let _ = START.set(Instant::now());
}

pub fn trace(label: &str) {
    if std::env::var_os("BOOPLET_STARTUP_TRACE").is_none() {
        return;
    }
    if let Some(start) = START.get() {
        eprintln!("[startup] {label}: {} ms", start.elapsed().as_millis());
    }
}

/// Deterministic 64-bit hash (FNV-1a) used to seed all mock data.
pub fn hash64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == '-' || c == '&' || c == '/')
        .filter(|w| !w.is_empty())
        .collect();
    match words.len() {
        0 => "?".into(),
        1 => {
            let w = words[0];
            let mut chars = w.chars();
            match (chars.next(), chars.next()) {
                (Some(a), Some(b)) if a.is_ascii_digit() => format!("{a}{b}"),
                (Some(a), Some(b)) => format!("{}{}", a.to_uppercase(), b.to_uppercase()),
                (Some(a), None) => a.to_uppercase().to_string(),
                _ => "?".into(),
            }
        }
        _ => {
            let a = words[0].chars().next().unwrap_or('?');
            let b = words[1].chars().next().unwrap_or('?');
            format!("{}{}", a.to_uppercase(), b.to_uppercase())
        }
    }
}

/// Phone numbers, SMS shortcodes and other digit-only senders.
pub fn is_phone_like(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let digits = trimmed.chars().filter(|c| c.is_ascii_digit()).count();
    let others_ok = trimmed.chars().all(|c| {
        c.is_ascii_digit() || c.is_whitespace() || matches!(c, '(' | ')' | '+' | '-' | '.' | '#')
    });
    // "55501", "(555) 555-0142", "+1 415 555 0142"
    digits >= 3 && others_ok
}

/// "Wed 12 Nov · 21:37" — the tooltip form of a message timestamp.
pub fn full_time(ts: i64) -> String {
    let date = fmt(ts, "%a %e %b");
    format!("{} · {}", date.trim(), clock(ts))
}

const AVATAR_COLORS: [&str; 14] = [
    "#d9576b", "#cf7a2a", "#b8872b", "#3f9e63", "#2f8f86", "#3b82c4", "#5865d8", "#7a5bd0",
    "#a25bbd", "#c05a92", "#6b7f3c", "#4a7f9e", "#b25a4a", "#78624f",
];

/// Palette index for a name, stable across runs.
pub fn color_index(seed: u64) -> usize {
    (seed % AVATAR_COLORS.len() as u64) as usize
}

pub fn avatar_color(idx: usize) -> (f64, f64, f64) {
    parse_hex(AVATAR_COLORS[idx % AVATAR_COLORS.len()])
}

/// Sender-name colour for group timelines. The avatar palette is tuned for
/// filled discs; as text on a bubble it needs ~4.5:1 contrast (WCAG AA), so it
/// is darkened on light bubbles and lightened on dark ones.
pub fn sender_color(idx: usize) -> (f64, f64, f64) {
    let (r, g, b) = avatar_color(idx);
    let mix = |c: f64, target: f64, t: f64| c + (target - c) * t;
    if crate::paint::is_dark() {
        (mix(r, 1.0, 0.52), mix(g, 1.0, 0.52), mix(b, 1.0, 0.52))
    } else {
        (mix(r, 0.0, 0.46), mix(g, 0.0, 0.46), mix(b, 0.0, 0.46))
    }
}

#[cfg(test)]
mod contrast_tests {
    use super::*;

    fn luminance(c: (f64, f64, f64)) -> f64 {
        let f = |v: f64| {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.0) + 0.7152 * f(c.1) + 0.0722 * f(c.2)
    }

    fn contrast(a: (f64, f64, f64), b: (f64, f64, f64)) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn sender_names_meet_wcag_aa_on_bubble_backgrounds() {
        let light_bubble = parse_hex("#f1eff6");
        let dark_bubble = parse_hex("#26232f");
        crate::paint::set_dark(false);
        for i in 0..AVATAR_COLORS.len() {
            let c = sender_color(i);
            assert!(
                contrast(c, light_bubble) >= 4.5,
                "light {i} contrast {:.2}",
                contrast(c, light_bubble)
            );
        }
        crate::paint::set_dark(true);
        for i in 0..AVATAR_COLORS.len() {
            let c = sender_color(i);
            assert!(
                contrast(c, dark_bubble) >= 4.5,
                "dark {i} contrast {:.2}",
                contrast(c, dark_bubble)
            );
        }
        crate::paint::set_dark(false);
    }
}

pub fn parse_hex(hex: &str) -> (f64, f64, f64) {
    let h = hex.trim_start_matches('#');
    if h.len() < 6 {
        return (0.5, 0.5, 0.5);
    }
    let r = u8::from_str_radix(&h[0..2], 16).unwrap_or(128) as f64 / 255.0;
    let g = u8::from_str_radix(&h[2..4], 16).unwrap_or(128) as f64 / 255.0;
    let b = u8::from_str_radix(&h[4..6], 16).unwrap_or(128) as f64 / 255.0;
    (r, g, b)
}

pub fn now_secs() -> i64 {
    glib::DateTime::now_local()
        .map(|d| d.to_unix())
        .unwrap_or(0)
}

/// Days since the Unix epoch, in the local timezone.
pub fn day_key(ts: i64) -> i64 {
    match glib::DateTime::from_unix_local(ts) {
        Ok(d) => days_from_civil(d.year() as i64, d.month() as i64, d.day_of_month() as i64),
        Err(_) => ts.div_euclid(86_400),
    }
}

/// Howard Hinnant's days_from_civil.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "14:32" today, "Yesterday", weekday within a week, "Mar 3" otherwise.
pub fn relative_time(ts: i64, now: i64) -> String {
    let days = (day_key(now) - day_key(ts)).max(0);
    if days == 0 {
        return clock(ts);
    }
    if days == 1 {
        return "Yesterday".into();
    }
    if days < 7 {
        return weekday(ts);
    }
    if days < 360 {
        return month_day(ts);
    }
    return year_month_day(ts);
}

pub fn day_label(ts: i64, now: i64) -> String {
    let days = (day_key(now) - day_key(ts)).max(0);
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        d if d < 7 => weekday(ts),
        d if d < 360 => month_day(ts),
        _ => year_month_day(ts),
    }
}

fn fmt(ts: i64, f: &str) -> String {
    glib::DateTime::from_unix_local(ts)
        .and_then(|d| d.format(f))
        .map(|g| g.to_string())
        .unwrap_or_default()
}

pub fn clock(ts: i64) -> String {
    fmt(ts, "%H:%M")
}

fn weekday(ts: i64) -> String {
    fmt(ts, "%a")
}

fn month_day(ts: i64) -> String {
    fmt(ts, "%b %e").trim().to_string()
}

fn year_month_day(ts: i64) -> String {
    fmt(ts, "%b %e, %Y").trim().to_string()
}

pub fn bytes_mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}
