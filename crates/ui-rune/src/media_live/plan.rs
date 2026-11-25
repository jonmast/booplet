//! Visible-window media planning and request de-duplication (booplet-8zm).
//!
//! Given the rows the timeline reports visible, plan the pictures to ask for:
//! newest first, one viewport of look-ahead each side, seen rows before
//! prefetches, at most [`MAX_INFLIGHT`] at a time. A key that leaves the window
//! is cancelled.

use std::collections::HashSet;
use std::ops::Range;

use booplet_ui_model::backend::MediaRequest;
use booplet_ui_model::model::{Avatar, MediaSpec, Msg};

use super::*;

/// The keys this room has asked for (or given up on).
#[derive(Default)]
pub struct MediaRequests {
    inflight: HashSet<String>,
    failed: HashSet<String>,
}

impl MediaRequests {
    pub fn new() -> MediaRequests {
        MediaRequests::default()
    }

    /// Ask for `spec` at `px`. Returns `None` when the texture is already in
    /// flight, has failed (a failure would repeat on every frame), or the spec
    /// has no fetchable mxc.
    pub fn want(&mut self, spec: &MediaSpec, px: u32) -> Option<String> {
        if spec.mxc.is_empty() {
            return None;
        }
        let key = spec.cache_key(px);
        if self.failed.contains(&key) || !self.inflight.insert(key.clone()) {
            return None;
        }
        Some(key)
    }

    /// The request finished (successfully or not: a decode error still marks
    /// the key failed at the cache layer).
    pub fn done(&mut self, key: &str) {
        self.inflight.remove(key);
    }

    /// The request failed; do not retry it while this room is open.
    pub fn failed(&mut self, key: &str) {
        self.inflight.remove(key);
        self.failed.insert(key.to_owned());
    }

    pub fn is_failed(&self, key: &str) -> bool {
        self.failed.contains(key)
    }

    pub fn is_inflight(&self, key: &str) -> bool {
        self.inflight.contains(key)
    }

    pub fn inflight_len(&self) -> usize {
        self.inflight.len()
    }

    /// The keys currently in flight, for the planner's byte reservation.
    pub fn inflight_keys(&self) -> impl Iterator<Item = &String> {
        self.inflight.iter()
    }

    /// An in-flight key that is not in `protected`, in a deterministic order.
    /// The planner cancels one of these when a visible row needs its slot: a
    /// prefetch must never make the reader wait.
    pub fn pick_prefetch(&self, protected: &HashSet<String>) -> Option<String> {
        let mut candidates: Vec<&String> = self
            .inflight
            .iter()
            .filter(|key| !protected.contains(*key))
            .collect();
        candidates.sort();
        candidates.first().map(|key| (*key).clone())
    }

    /// A room switch starts fresh: a temporary network failure must not poison
    /// the key for the next open.
    pub fn clear(&mut self) {
        self.inflight.clear();
        self.failed.clear();
    }

    /// A room switch for the *timeline*: forget its requests and failures, but
    /// keep the ones the sidebar and the chat header still want. Those plan
    /// independently (and the header's texture is the selected room's own
    /// avatar), so dropping their ledger would ask the backend for a fetch that
    /// is already in flight.
    pub fn clear_except(&mut self, keep: &HashSet<String>) {
        self.inflight.retain(|key| keep.contains(key));
        self.failed.retain(|key| keep.contains(key));
    }
}

/// What a visible-window change asks the app to do: start these fetches, drop
/// these (a row scrolled out of view), and — after a chat switch — forget the
/// previous room's failures.
#[derive(Debug, Default)]
pub struct Plan {
    pub start: Vec<MediaRequest>,
    pub cancel: Vec<String>,
    /// The window belongs to a different chat than the last plan: the app
    /// cancels every outstanding fetch before starting these.
    pub left_chat: bool,
}

/// Which side of the visible window the reader is heading toward. Only the
/// look-ahead margin uses it: when both sides have rows, the side being
/// scrolled toward is planned first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Bias {
    /// Toward lower row indices (older messages / rows above).
    Older,
    /// Toward higher row indices (newer messages / rows below).
    Newer,
}

pub(super) fn bias_after(previous: Option<usize>, current_start: usize, bias: Bias) -> Bias {
    match previous {
        Some(previous) if current_start < previous => Bias::Older,
        Some(previous) if current_start > previous => Bias::Newer,
        _ => bias,
    }
}

/// Row indices in the look-ahead margin, nearest to the window first. The two
/// sides are interleaved by distance; `bias` breaks the tie on each ring.
pub(super) fn margin_order(visible: &Range<usize>, len: usize, bias: Bias) -> Vec<usize> {
    let step = visible.len().max(1);
    let mut out = Vec::with_capacity(step * 2);
    for d in 1..=step {
        let older = visible.start.checked_sub(d);
        let newer = visible.end.checked_add(d - 1).filter(|i| *i < len);
        let sides = match bias {
            Bias::Older => [older, newer],
            Bias::Newer => [newer, older],
        };
        out.extend(sides.into_iter().flatten());
    }
    out
}

/// A spec to fetch, with the size it will be painted at and the byte weight its
/// texture will cost.
pub(super) type Planned = (String, MediaSpec, u32);

/// Add one row's specs while the plan has room. `sizes` records the decoded-byte
/// estimate under the cache key so delivery can charge the byte budget.
pub(super) fn plan_row(
    rows: &[Msg],
    index: usize,
    max_w: f32,
    ordered: &mut Vec<Planned>,
    wanted: &mut HashSet<String>,
    sizes: &mut HashMap<String, usize>,
) {
    if ordered.len() >= MAX_WINDOW_SPECS {
        return;
    }
    let Some(msg) = rows.get(index) else { return };
    for (spec, px) in specs_of(msg, max_w) {
        if ordered.len() >= MAX_WINDOW_SPECS {
            break;
        }
        let key = spec.cache_key(px);
        if wanted.insert(key.clone()) {
            sizes.insert(key.clone(), texture_bytes(px, spec.aspect, spec.avatar));
            ordered.push((key, spec, px));
        }
    }
}

pub(super) fn plan_avatar_row(
    rows: &[(String, Avatar)],
    index: usize,
    px: u32,
    ordered: &mut Vec<Planned>,
    wanted: &mut HashSet<String>,
    sizes: &mut HashMap<String, usize>,
) {
    if ordered.len() >= MAX_WINDOW_SPECS {
        return;
    }
    let Some((_, avatar)) = rows.get(index) else {
        return;
    };
    if avatar.is_empty() {
        return;
    }
    let spec = avatar.spec();
    let key = spec.cache_key(px);
    if wanted.insert(key.clone()) {
        sizes.insert(key.clone(), texture_bytes(px, 1.0, true));
        ordered.push((key, spec, px));
    }
}

/// Whether a spec is a picture a bubble can paint. A voice note and a file card
/// have no image: fetching them on sight downloaded whole OGG/PDF blobs for rows
/// that draw no picture. Playback and save ask for their own bytes on demand.
pub(super) fn pictorial(spec: &MediaSpec) -> bool {
    !spec.mxc.is_empty()
        && (spec.avatar
            || matches!(
                spec.kind,
                booplet_ui_model::model::Media::Image
                    | booplet_ui_model::model::Media::Video
                    | booplet_ui_model::model::Media::Sticker
            ))
}

/// The keys one message wants, newest-first order preserved by the caller.
pub(super) fn specs_of(msg: &Msg, max_w: f32) -> Vec<(MediaSpec, u32)> {
    let mut out = Vec::new();
    if let Some(spec) = msg.media_spec.as_ref().filter(|spec| pictorial(spec)) {
        out.push((spec.clone(), bubble_px(max_w, REQUEST_SCALE)));
    }
    if let Some(image) = msg
        .link_preview
        .as_ref()
        .and_then(|p| p.image.as_ref())
        .filter(|spec| pictorial(spec))
    {
        // A link card draws its image much smaller than a bubble.
        out.push((image.clone(), link_px()));
    }
    if let Some(avatar) = msg.sender_avatar.as_ref().filter(|a| !a.is_empty()) {
        out.push((avatar.spec(), avatar_px(SENDER_AVATAR_PT, REQUEST_SCALE)));
    }
    out
}
