#![recursion_limit = "512"]

//! Plain, UI-agnostic view models for the Rune UI.
//!
//! Nothing in this crate knows about a widget toolkit, a window or a GPU. A UI
//! owns its own state and reads these values; a backend produces them. The
//! shapes were carried over from the retired GTK app so the port could be
//! compared side by side; `crates/ui-rune` consumes them directly.

pub mod backend;
pub mod cache;
pub mod favourite_order;
pub mod forward;
pub mod fuzzy;
pub mod global_search;
pub mod live_diff;
pub mod live_map;
pub mod media_history;
pub mod mock;
pub mod mock_media;
pub mod model;
pub mod new_chat;
pub mod search_history;
pub mod search_hits;
pub mod seed;

#[cfg(feature = "live")]
pub mod live;
#[cfg(feature = "live")]
mod live_auth;
#[cfg(feature = "live")]
mod live_contacts;
#[cfg(feature = "live")]
pub mod live_media;
// The live global-search indexer (booplet-2th): incremental indexing from the
// event cache and the throttled, resumable `/messages` backfill.
#[cfg(feature = "live")]
pub mod live_index;
// The only account-write module in the port: every message, reaction, edit,
// redaction, receipt, typing notice and inbox write, compiled only with the
// off-by-default `live-write` feature.
#[cfg(feature = "live-write")]
pub mod live_write;

pub use backend::{
    AuthEvent, AuthRequest, Backend, BackendEvent, ChatDiff, MediaRequest, Outgoing,
    SaveMediaRequest, WakeFn,
};
pub use model::*;
