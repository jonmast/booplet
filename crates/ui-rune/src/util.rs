//! Clock, hashing and text formatting for the inbox and the timeline. Pure
//! functions of `(ts, now)` so they are testable at a fixed time.
//!
//! The clock and hash live here, not in `beeper_lite_ui_model::mock`: a live
//! build must not reference the mock module at all, and both are real UI needs
//! (timestamps and stable avatar/colour seeds), not fixtures.

pub const DAY: i64 = 86_400;

/// fxhash-style, the same function the fixtures use, so moving it here cannot
/// change a colour, an avatar or a test seed.
pub fn hash64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Wall-clock seconds, frozen at `BEEPER_NOW` when the tooling asks for a fixed
/// still. `OnceLock` matches the fixtures' behaviour: one process, one clock.
pub fn now_secs() -> i64 {
    use std::sync::OnceLock;
    static FROZEN: OnceLock<Option<i64>> = OnceLock::new();
    let frozen = FROZEN.get_or_init(|| {
        std::env::var("BEEPER_NOW")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
    });
    if let Some(t) = frozen {
        return *t;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn local_hm(ts: i64) -> (i64, i64) {
    use chrono::{Local, TimeZone, Timelike};
    match Local.timestamp_opt(ts, 0).single() {
        Some(t) => (t.hour() as i64, t.minute() as i64),
        None => (0, 0),
    }
}

pub fn clock(ts: i64) -> String {
    let (h, m) = local_hm(ts);
    format!("{h:02}:{m:02}")
}

fn weekday(day: i64) -> String {
    // 1970-01-01 was a Thursday.
    const NAMES: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    NAMES[(day.rem_euclid(7)) as usize].to_string()
}

/// "now", "3m", "14:22", "Yesterday", "Tue", "12d" — the inbox time column.
pub fn short_time(ts: i64, now: i64) -> String {
    let delta = (now - ts).max(0);
    if delta < 60 {
        "now".into()
    } else if delta < 3600 {
        format!("{}m", delta / 60)
    } else if delta < DAY {
        clock(ts)
    } else if delta < 2 * DAY {
        "Yesterday".into()
    } else if delta < 7 * DAY {
        weekday(ts.div_euclid(DAY))
    } else {
        let days = delta / DAY;
        if days < 364 {
            format!("{days}d")
        } else {
            format!("{}w", days / 7)
        }
    }
}

pub fn day_label(day: i64, now: i64) -> String {
    let today = now.div_euclid(DAY);
    if day == today {
        "Today".into()
    } else if day == today - 1 {
        "Yesterday".into()
    } else {
        weekday(day)
    }
}

/// One line of a message body for a preview or a reply quote, without newlines.
pub fn one_line(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.chars().count() <= max {
        return flat.to_string();
    }
    let mut out: String = flat.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_time_buckets() {
        let now = 1_700_000_000;
        assert_eq!(short_time(now - 5, now), "now");
        assert_eq!(short_time(now - 180, now), "3m");
        // Inside a week the inbox shows the weekday, not a day count.
        assert_eq!(short_time(now - 3 * DAY, now).len(), 3);
        assert_eq!(short_time(now - 9 * DAY, now), "9d");
        assert_eq!(day_label(now.div_euclid(DAY), now), "Today");
        assert_eq!(day_label(now.div_euclid(DAY) - 1, now), "Yesterday");
    }

    #[test]
    fn one_line_flattens_and_truncates() {
        assert_eq!(one_line("a\nb", 10), "a b");
        let long = one_line(&"x".repeat(200), 20);
        assert_eq!(long.chars().count(), 20);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn the_hash_is_stable() {
        // The fixture generator's own value for "example.com"; moving the
        // function here must not reseed a single avatar or colour.
        assert_eq!(hash64("example.com"), 0x5768_4663_4e27_14c6);
    }
}
