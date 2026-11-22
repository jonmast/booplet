//! The search matcher lives in `booplet_ui_model` now.
//!
//! History search is a backend job as much as a UI one: the live adapter pages a
//! decrypted room on its own task and has to decide what matches, and the mock's
//! history walk is pumped through the same code. Keeping the matcher in the UI
//! crate would have meant a second implementation (or sending every body to the
//! UI only to throw most away), so [`booplet_ui_model::search_hits`] owns it and
//! this module re-exports it for the views, the state machine and the tests.
//! Global search (booplet-2th) indexes with the same rules.

pub use booplet_ui_model::search_hits::*;
