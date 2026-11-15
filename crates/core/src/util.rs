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

/// True for Beeper bridge ghost users such as `@signal_<uuid>:beeper.local`,
/// `@whatsapp_15551234567:beeper.com` or `@gmessages_<id>:beeper.local`.
///
/// A ghost's localpart is `<bridge>_<remote id>`; the remote id is almost never
/// a human-readable name, so it must never be prettified into a sender label.
pub fn looks_like_bridge_ghost(user_id: &str) -> bool {
    let lp = localpart(user_id).to_ascii_lowercase();
    let Some((prefix, rest)) = lp.split_once('_') else {
        return false;
    };
    if crate::bridges::KNOWN_BRIDGE_IDS
        .iter()
        .any(|id| prefix == *id)
    {
        return true;
    }
    // Unknown/new bridge ids still produce `<word>_<uuid>` ghosts. Treat a
    // UUID- or hex-shaped suffix as opaque even without a known prefix.
    !rest.is_empty()
        && rest.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        && rest.chars().filter(|c| c.is_ascii_hexdigit()).count() >= 16
}

/// True when a string is a raw identifier rather than a human display name.
///
/// Catches Matrix IDs (`@user:server`) and UUIDs in any common shape, including
/// the spaced, title-cased form old code produced (`C7975360 26a0 4f64 …`).
pub fn looks_like_opaque_id(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return false;
    }
    if (value.starts_with('@') || value.starts_with('#') || value.starts_with('!'))
        && value.contains(':')
    {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    let hex_and_separators = lower
        .chars()
        .all(|c| c.is_ascii_hexdigit() || c.is_whitespace() || c == '-' || c == '_');
    let hex_digits = lower.chars().filter(|c| c.is_ascii_hexdigit()).count();
    hex_and_separators && hex_digits >= 16
}

/// Is this a display name a person would recognise? Raw IDs, Matrix IDs and
/// ghost localparts are not (they are what caused UUID previews in the inbox).
pub fn is_displayable_name(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || looks_like_opaque_id(name) {
        return false;
    }
    // An unprefixed ghost localpart can leak through a bridge's member state.
    if !name.contains(char::is_whitespace) && looks_like_bridge_ghost(name) {
        return false;
    }
    true
}

/// Neutral sender label for when every name lookup failed.
///
/// For a normal Matrix user the localpart is a reasonable last resort; for a
/// bridge ghost, a UUID-shaped localpart or a service account it is `Someone`.
/// This function must never return a raw UUID or opaque remote id.
pub fn fallback_sender_name(user_id: &str) -> String {
    const SOMEONE: &str = "Someone";
    if user_id.trim().is_empty()
        || looks_like_bridge_ghost(user_id)
        || looks_like_service_user(user_id)
    {
        return SOMEONE.to_owned();
    }
    let lp = localpart(user_id);
    if lp.is_empty() || looks_like_opaque_id(lp) || !lp.chars().any(|c| c.is_ascii_alphabetic()) {
        return SOMEONE.to_owned();
    }
    let mut chars = lp.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => SOMEONE.to_owned(),
    }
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

    #[test]
    fn bridge_ghosts_are_recognised_and_never_pretty_printed() {
        let ghost = "@signal_c7975360-26a0-4f64-a51d-737534d3bb21:beeper.local";
        assert!(looks_like_bridge_ghost(ghost));
        assert_eq!(fallback_sender_name(ghost), "Someone");
        assert!(looks_like_bridge_ghost("@whatsapp_15551234567:beeper.com"));
        assert!(looks_like_bridge_ghost(
            "@gmessages_9f8e7d6c5b4a:beeper.local"
        ));
        // A normal Matrix user keeps a readable localpart.
        assert!(!looks_like_bridge_ghost("@alice:example.org"));
        assert_eq!(fallback_sender_name("@alice:example.org"), "Alice");
    }

    #[test]
    fn opaque_ids_are_detected_in_every_uuid_shape() {
        for value in [
            "c7975360-26a0-4f64-a51d-737534d3bb21",
            "C7975360 26a0 4f64 A51d 737534d3bb21",
            "C797536026a04f64a51d737534d3bb21",
            "@signal_c7975360:beeper.local",
            "1234567890123456",
        ] {
            assert!(looks_like_opaque_id(value), "{value} should be opaque");
            assert!(!is_displayable_name(value), "{value} is not a name");
        }
        assert!(!looks_like_opaque_id("Dinner at 7"));
        assert!(is_displayable_name("Deploy Bot"));
        assert!(is_displayable_name("15551234567"));
    }
}
