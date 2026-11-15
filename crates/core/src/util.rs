//! Small shared helpers (no Matrix types).

use std::time::{SystemTime, UNIX_EPOCH};

/// Current unix time in milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Lowercase hex encoding (used for device IDs; passphrases are hex too).
pub fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Cryptographically random bytes, hex encoded.
pub fn random_hex(len: usize) -> String {
    let mut buf = vec![0u8; len];
    if getrandom::fill(&mut buf).is_err() {
        // Extremely unlikely; fall back to a time-derived value so the CLI still works.
        let t = now_ms().to_le_bytes();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = t[i % t.len()].wrapping_add(i as u8);
        }
    }
    hex(&buf)
}

/// A new stable-ish device ID for this client.
pub fn new_device_id() -> String {
    format!("beeperlite_{}", random_hex(4))
}

/// Truncate to `max` characters (not bytes), marking truncation with an ellipsis.
pub fn truncate_chars(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(max + 1);
    for (i, c) in s.chars().enumerate() {
        if i >= max {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

/// Collapse whitespace and truncate, for one-line message previews.
pub fn preview_body(s: &str, max: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, max)
}

/// The localpart of a Matrix user ID (`@telegram_1:beeper.com` -> `telegram_1`).
pub fn localpart(user_id: &str) -> &str {
    let s = user_id.strip_prefix('@').unwrap_or(user_id);
    s.split(':').next().unwrap_or(s)
}

/// The server name of a Matrix ID (`@a:beeper.com` -> `beeper.com`).
pub fn server_name(id: &str) -> &str {
    id.split_once(':').map(|(_, s)| s).unwrap_or("")
}

/// True for bridge bot user IDs such as `@telegrambot:beeper.com`.
pub fn looks_like_bridge_bot(user_id: &str) -> bool {
    let lp = localpart(user_id).to_ascii_lowercase();
    lp.ends_with("bot")
}

/// Service accounts used by Beeper itself (`@:beeper.local`, `@...bot`, ...).
/// The empty localpart is a real user ID emitted by hungryserv for its bot.
pub fn looks_like_service_user(user_id: &str) -> bool {
    let lp = localpart(user_id).to_ascii_lowercase();
    lp.is_empty() || lp.ends_with("bot") || lp.ends_with("service")
}

/// Accept a Beeper recovery code in its display form (12 groups of 4) or raw
/// base58 form. A real Matrix recovery key is 48 base58 characters; anything
/// else is treated as a passphrase and passed through unchanged.
pub fn normalize_recovery_code(input: &str) -> String {
    let trimmed = input.trim();
    let compact: String = trimmed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if compact.len() == 48 && compact.chars().all(|c| c.is_ascii_alphanumeric()) {
        compact
    } else {
        trimmed.to_string()
    }
}

/// `(VmRSS, VmHWM)` in kilobytes, from `/proc/self/status`.
///
/// `None` off Linux: diagnostics simply omit RSS there instead of guessing.
#[cfg(target_os = "linux")]
pub fn proc_rss_kb() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let mut rss = None;
    let mut peak = None;
    for line in status.lines() {
        if let Some(v) = line.strip_prefix("VmRSS:") {
            rss = v.split_whitespace().next().and_then(|n| n.parse().ok());
        } else if let Some(v) = line.strip_prefix("VmHWM:") {
            peak = v.split_whitespace().next().and_then(|n| n.parse().ok());
        }
    }
    match (rss, peak) {
        (Some(r), Some(p)) => Some((r, p)),
        _ => None,
    }
}

/// `None` off Linux (macOS has no `/proc`; use `footprint`/Instruments).
#[cfg(not(target_os = "linux"))]
pub fn proc_rss_kb() -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_recovery_code_is_compacted() {
        let raw = "EsTc 9vJq 3xWm 7bKp 2nRd 5hFs 8lGa 4yUz 6iCo 1tVe 0pXq 3kMw";
        let out = normalize_recovery_code(raw);
        assert_eq!(out.len(), 48);
        assert!(!out.contains(' '));
    }

    #[test]
    fn passphrase_is_left_alone() {
        assert_eq!(
            normalize_recovery_code("correct horse battery"),
            "correct horse battery"
        );
    }

    #[test]
    fn preview_is_truncated_by_chars() {
        assert_eq!(
            preview_body("hello   world\nagain", 40),
            "hello world again"
        );
        assert_eq!(truncate_chars("abcdef", 3), "abc…");
    }

    #[test]
    fn bot_detection() {
        assert!(looks_like_bridge_bot("@telegrambot:beeper.com"));
        assert!(looks_like_bridge_bot("@signalbot:beeper.com"));
        assert!(!looks_like_bridge_bot("@telegram_12345:beeper.com"));
    }
}
