//! UI-side live-media bookkeeping: display sizes, texture-cache keys and
//! request de-duplication.
//!
//! Fetching belongs to the backend (`beeper_lite_ui_model::live_media`); this
//! module decides *what* to ask for, at which pixel size, and remembers which
//! keys are already in flight or have failed so a virtualised row does not
//! issue the same request on every frame. The decoded texture cache is
//! `beeper_lite_ui_model::cache::BoundedCache`, keyed by
//! [`MediaSpec::cache_key`].
//!
//! Mock rows carry a [`MediaSpec`] too, so the view can follow one code path;
//! only live rows need the backend round-trip.

use std::collections::HashSet;

use beeper_lite_ui_model::model::MediaSpec;

/// Bubbles never ask for more than this many layout points wide.
pub const BUBBLE_MAX_PX: f32 = 360.0;
/// A default avatar edge in layout points.
pub const AVATAR_PT: f32 = 36.0;

/// Pixels to request for a bubble whose row is `max_w` layout points wide.
pub fn bubble_px(max_w: f32, scale: f32) -> u32 {
    let points = (max_w * 0.92).min(BUBBLE_MAX_PX).max(64.0);
    ((points * scale.max(1.0)).round() as u32).clamp(64, 1600)
}

/// Pixels to request for an avatar at `pt` layout points.
pub fn avatar_px(pt: f32, scale: f32) -> u32 {
    ((pt.max(16.0) * scale.max(1.0)).round() as u32).clamp(16, 512)
}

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

    pub fn inflight_len(&self) -> usize {
        self.inflight.len()
    }

    /// A room switch starts fresh: a temporary network failure must not poison
    /// the key for the next open.
    pub fn clear(&mut self) {
        self.inflight.clear();
        self.failed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> MediaSpec {
        let mut spec = MediaSpec::avatar("mxc://beeper.com/a");
        spec.avatar = false;
        spec
    }

    #[test]
    fn the_same_request_is_issued_once() {
        let mut requests = MediaRequests::new();
        let spec = spec();
        let key = requests.want(&spec, 360).expect("first request");
        assert_eq!(key, "media:mxc://beeper.com/a:360");
        assert_eq!(requests.want(&spec, 360), None, "still in flight");
        // A different display size is a different texture.
        assert_eq!(
            requests.want(&spec, 1280).as_deref(),
            Some("media:mxc://beeper.com/a:1280")
        );
        requests.done(&key);
        assert!(requests.want(&spec, 360).is_some(), "retried after done");
    }

    #[test]
    fn failures_are_not_retried_in_a_loop() {
        let mut requests = MediaRequests::new();
        let spec = spec();
        let key = requests.want(&spec, 360).expect("request");
        requests.failed(&key);
        assert!(requests.is_failed(&key));
        assert_eq!(requests.want(&spec, 360), None);
        requests.clear();
        assert!(requests.want(&spec, 360).is_some());
    }

    #[test]
    fn display_sizes_are_bounded_and_scale_aware() {
        assert_eq!(bubble_px(320.0, 1.0), 294);
        assert_eq!(bubble_px(320.0, 2.0), 588);
        assert_eq!(bubble_px(4000.0, 1.0), 360);
        assert_eq!(avatar_px(32.0, 1.0), 32);
        assert_eq!(avatar_px(32.0, 2.0), 64);
        assert_eq!(avatar_px(0.0, 1.0), 16);
    }
}
