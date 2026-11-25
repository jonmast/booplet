//! Diagnostics for the live adapter (booplet-wz9): the opt-in timeline trace
//! and the short room/clock labels a trace line uses.

use super::*;

/// `BOOPLET_TIMELINE_TRACE=1` prints per-room timeline diagnostics (counts,
/// timestamps, hashed room ids only — never bodies or names).
pub(crate) fn trace(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("BOOPLET_TIMELINE_TRACE").is_some() {
        eprintln!("[timeline] {args}");
    }
}

pub(crate) fn room_label(room_id: &str) -> String {
    format!("{:08x}", (crate::seed::hash64(room_id) >> 32) as u32)
}

pub(crate) fn clock(ms: i64) -> String {
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}
