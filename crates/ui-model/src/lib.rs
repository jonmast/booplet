#![recursion_limit = "512"]

//! Plain, UI-agnostic view models shared by `ui-rune` (and, later, the GTK app).
//!
//! Nothing in this crate knows about a widget toolkit, a window or a GPU. A UI
//! owns its own state and reads these values; a backend produces them. That is
//! deliberate: the GTK app keeps its GObject wrapper (`crates/app/src/model.rs`)
//! for now, and the Rune port consumes the same shapes directly.

pub mod backend;
pub mod cache;
pub mod fuzzy;
pub mod live_diff;
pub mod live_map;
pub mod mock;
pub mod model;
pub mod seed;

#[cfg(feature = "live")]
pub mod live;
#[cfg(feature = "live")]
mod live_auth;
#[cfg(feature = "live")]
pub mod live_media;
// The only outgoing path in the port: text and replies, compiled only with the
// off-by-default `live-send` feature.
#[cfg(feature = "live-send")]
pub mod live_send;

pub use backend::{AuthEvent, AuthRequest, Backend, BackendEvent, ChatDiff, MediaRequest, WakeFn};
pub use model::*;
