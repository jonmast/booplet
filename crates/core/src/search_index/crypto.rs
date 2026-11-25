//! Row encryption for the search index (booplet-8zm).
//!
//! The row key is HKDF-SHA256 over the session's store secret, and each row is
//! ChaCha20-Poly1305 with `room_id \0 event_id` as associated data.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use super::*;

pub(super) fn row_key(secret: &[u8]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(SALT), secret);
    let mut key = [0u8; 32];
    // 32 bytes is far below HKDF's output limit, so this cannot fail.
    let _ = hkdf.expand(ROW_INFO, &mut key);
    key
}

pub(super) fn key_fingerprint(key: &[u8; 32]) -> String {
    let digest = Sha256::digest(key);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn row_aad(room_id: &str, event_id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(room_id.len() + event_id.len() + 1);
    aad.extend_from_slice(room_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(event_id.as_bytes());
    aad
}

pub(super) fn truncate_body(body: &str) -> &str {
    if body.len() <= MAX_BODY_BYTES {
        return body;
    }
    let mut end = MAX_BODY_BYTES;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    body.get(..end).unwrap_or("")
}
