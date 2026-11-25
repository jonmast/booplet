//! Booplet core: Beeper login, Matrix session, sync, classification, inbox.
//!
//! The crate is UI-agnostic and STRICTLY READ-ONLY against the live account:
//! no message sends, reactions, typing, receipts/read markers, redactions,
//! edits or account-data writes exist in this codebase. The only writes are
//! user-initiated login/logout and the crypto writes that verifying a device
//! inherently performs (verification to-device events, own-device signature
//! upload, secret-gossip requests) — see [`verify`].

pub mod api;
pub mod bridges;
pub mod classify;
pub mod config;
pub mod contacts;
pub mod diagnose;
pub mod emoji;
pub mod eventcache;
pub mod features;
pub mod inbox;
pub mod matrix;
pub mod mentions;
pub mod migrate;
pub mod provision;
pub mod report;
pub mod roomlist;
pub mod search_index;
pub mod search_text;
pub mod secrets;
pub mod session;
pub mod store_migration;
pub mod util;
pub mod verify;

pub use config::Config;
pub use matrix::{OpenedSession, RecoveryStatus, open_session, recovery_status};
pub use session::SessionRecord;

use api::MatrixLoginResponse;

/// Build the persisted record after a successful JWT -> Matrix login.
pub fn record_from_login(config: &Config, login: MatrixLoginResponse) -> SessionRecord {
    SessionRecord::new(
        config,
        login.user_id,
        login.device_id,
        login.access_token,
        util::random_hex(32),
    )
}
