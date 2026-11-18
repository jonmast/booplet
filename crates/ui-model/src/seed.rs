//! Deterministic string hashing shared by the fixtures and the live adapter.
//!
//! Avatar colours are derived from these seeds, so the function must never
//! change: the mock's 1,000-chat account and a live room with the same name
//! paint the same avatar. It lives outside `mock` because the live binary links
//! it too.

/// FxHash-style 64-bit hash (identical to `crates/app/src/util.rs`).
pub fn hash64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
