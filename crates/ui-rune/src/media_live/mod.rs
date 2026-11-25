//! UI-side live-media bookkeeping: display sizes, texture-cache keys and
//! request de-duplication.
//!
//! Fetching belongs to the backend (`booplet_ui_model::live_media`); this
//! module decides *what* to ask for, at which pixel size, and remembers which
//! keys are already in flight or have failed so a virtualised row does not
//! issue the same request on every frame. The decoded texture cache is
//! `booplet_ui_model::cache::WeightedCache`, keyed by
//! [`MediaSpec::cache_key`], bounded by the *real decoded* bytes of the
//! look-ahead margin (the viewport's own pictures are pinned and exempt), and
//! re-weighed when Rune's worker reports a picture's actual pixel size.
//!
//! Only the rows the timeline viewport reports as visible are planned, newest
//! first, plus a look-ahead margin of about one viewport on each side, at most
//! [`MAX_INFLIGHT`] fetches at a time. Visible rows are always planned (and
//! started) first: a prefetch that is in the way is cancelled to make room for
//! a row the reader can see. A key that leaves the extended window is
//! cancelled, and leaving the chat cancels everything. That keeps a long chat's
//! images from being fetched for rows nobody has scrolled to while making a
//! scroll into the next screenful paint from a resident texture.
//!
//! Mock rows carry a [`MediaSpec`] too, so the view can follow one code path;
//! only live rows need the backend round-trip.
//!
//! The planning half lives in `plan.rs` (request de-duplication and the visible
//! window) and the texture/cache half in `state.rs` (booplet-8zm); `tests.rs`
//! holds the fixtures.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// Bubbles never ask for more than this many layout points wide.
pub const BUBBLE_MAX_PX: f32 = 360.0;
/// The pixel size every bubble picture is fetched at: the widest bubble
/// ([`BUBBLE_MAX_PX`]) at [`REQUEST_SCALE`], 360 pt × 2 = 720 px.
///
/// One size for every bubble is deliberate. The planner sees the timeline
/// column's width, while the painters see their own box: a sticker asks for
/// 148 pt, a gallery cell for half a screen, the info panel for its own grid.
/// Keying the texture on each caller's `max_w` meant a sticker's request and its
/// paint looked up different keys, so the bytes arrived and nothing ever drew
/// them (the live sticker bug). The largest bubble needs 720 px; everything
/// smaller uses a mip of the same texture.
pub const BUBBLE_PX: u32 = 720;
/// A default avatar edge in layout points.
pub const AVATAR_PT: f32 = 36.0;
/// The timeline draws a sender's avatar at this size.
pub const SENDER_AVATAR_PT: f32 = 26.0;
/// How many fetches may be in flight at once. The visible window usually holds
/// one to three images; a screenful plus the look-ahead margin needs a little
/// more headroom than the old six so the margin can actually arrive before the
/// reader scrolls into it. Visible rows are planned before prefetches, and a
/// prefetch is cancelled when a visible row needs its slot.
pub const MAX_INFLIGHT: usize = 10;
/// Decoded bytes the timeline and inbox textures may keep **for prefetched
/// (off-screen) pictures** (8 MiB).
///
/// This replaces the old twelve-entry LRU. A 720 px bubble is ~2–7 MB decoded
/// with its mip chain; a 40 pt room avatar is ~35 kB. Counting entries let a
/// screenful of avatars evict every bubble one-for-one, so scrolling back
/// refetched pictures the reader had just seen.
///
/// The budget is deliberately measured against the *decoded* bytes and applies
/// to the look-ahead margin only: pictures the viewport reports as visible are
/// pinned and exempt (a screen of large pictures must not evict one of its
/// own). The old 32 MiB estimate was charged from the requested 720 px size,
/// but a bridge/homeserver can answer a thumbnail request with a much larger
/// original; such a picture decodes to tens of megabytes, so the "32 MiB"
/// cache could hold 150 MB. `MediaState` re-weighs every entry once Rune's
/// worker reports its real pixel size, and the budget then evicts what cannot
/// fit.
pub const MEDIA_BYTES: usize = 8 * 1024 * 1024;
/// A safety cap on the number of entries. The byte budget is the binding limit;
/// this only keeps a pathological flood of one-pixel textures from growing the
/// map unboundedly.
pub const MAX_TEXTURE_ENTRIES: usize = 512;
/// Media blobs planned per visible-window change (visible rows first, then the
/// margin). A viewport of a dozen rows can carry an image, a link card and a
/// sender avatar each, and the margin doubles that.
pub const MAX_WINDOW_SPECS: usize = 64;
/// Device pixels per layout point to request.
///
/// A virtual row's builder only sees `&AppState` (Rune hands `scale` to the
/// root view, not to `virtual_rows`), so the planner cannot read the window's
/// scale per frame. Requesting at 2× covers a retina display and downsamples
/// cleanly at 1× with Rune's mip chain; the cap in [`bubble_px`] keeps the
/// cost bounded.
pub const REQUEST_SCALE: f32 = 2.0;

/// Decoded bytes a texture of `px × (px · aspect)` costs, mip chain included.
///
/// Rune keeps the full mip pyramid: every level after the first is a quarter of
/// the previous, so the chain adds about a third to the top level. The estimate
/// is deliberately from the *requested* size: at delivery the worker may not
/// have decoded yet, and the request size is what the budget has to cover.
pub fn texture_bytes(px: u32, aspect: f32, avatar: bool) -> usize {
    let width = px.max(1) as f64;
    let height = if avatar {
        width
    } else {
        width * f64::from(aspect.clamp(0.2, 2.5))
    };
    let top = (width * height).round() as usize * 4;
    top + top / 3
}

/// Decoded bytes a `width × height` RGBA8 texture costs, mip chain included.
fn rgba_bytes(width: u32, height: u32) -> usize {
    let top = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    top + top / 3
}

/// The byte weight of a cache key with no planned size (a delivery from a plan
/// that has since been replaced): the key ends in `:<px>`.
fn key_bytes(key: &str) -> usize {
    let px = key
        .rsplit(':')
        .next()
        .and_then(|px| px.parse::<u32>().ok())
        .unwrap_or(256);
    texture_bytes(px, 0.75, key.starts_with("avatar:"))
}

/// A room id in `BOOPLET_MEDIA_TRACE`, hashed: ids are account data and never
/// printed.
fn id_label(id: &str) -> String {
    format!("{:08x}", (crate::util::hash64(id) >> 32) as u32)
}

/// Pixels to request for a bubble picture. The arguments are kept because
/// call sites already have them, but the answer is one shared size: see
/// [`BUBBLE_PX`] for why every painter and the planner must agree.
pub fn bubble_px(_max_w: f32, _scale: f32) -> u32 {
    BUBBLE_PX
}

/// Pixels to request for an avatar at `pt` layout points.
pub fn avatar_px(pt: f32, scale: f32) -> u32 {
    ((pt.max(16.0) * scale.max(1.0)).round() as u32).clamp(16, 512)
}

/// The link card draws its `og:image` at roughly this many points.
pub const LINK_IMAGE_PT: f32 = 112.0;

/// Pixels to request for a link card's image.
pub fn link_px() -> u32 {
    avatar_px(LINK_IMAGE_PT, REQUEST_SCALE)
}

mod plan;
mod state;

#[cfg(test)]
mod tests;

pub use plan::{MediaRequests, Plan};
pub use state::MediaState;
