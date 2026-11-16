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
//! Only the rows the timeline viewport reports as visible are planned, newest
//! first, at most [`MAX_INFLIGHT`] fetches at a time; a key that leaves the
//! window is cancelled, and leaving the chat cancels everything. That keeps a
//! long chat's images from being fetched for rows nobody has scrolled to.
//!
//! Mock rows carry a [`MediaSpec`] too, so the view can follow one code path;
//! only live rows need the backend round-trip.

use std::collections::HashSet;
use std::ops::Range;

use beeper_lite_ui_model::backend::MediaRequest;
use beeper_lite_ui_model::cache::BoundedCache;
use beeper_lite_ui_model::model::{MediaSpec, Msg};
use rune::{Image, ImageCache};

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
/// one to three images; the cap is what bounds a fast scroll through a media
/// chat.
pub const MAX_INFLIGHT: usize = 6;
/// Decoded textures kept (LRU). A 720 px bubble is ~2 MB decoded plus its mip
/// chain, so this bounds the media memory at roughly 35 MB: a screenful of
/// pictures and its neighbours stay resident, and a fast scroll through a media
/// chat evicts the ones it left. (24 used to hold ~70 MB.) A release run after
/// ten media-heavy chats peaked at 249 MB; the peak is dominated by the live
/// session and the opened rooms' timeline data, not by this bound (8 measured
/// the same within noise), so 12 keeps the warmer cache.
pub const MAX_TEXTURES: usize = 12;
/// Media blobs planned per visible-window change (a gallery also counts).
pub const MAX_WINDOW_SPECS: usize = 16;
/// Device pixels per layout point to request.
///
/// A virtual row's builder only sees `&AppState` (Rune hands `scale` to the
/// root view, not to `virtual_rows`), so the planner cannot read the window's
/// scale per frame. Requesting at 2× covers a retina display and downsamples
/// cleanly at 1× with Rune's mip chain; the cap in [`bubble_px`] keeps the
/// cost bounded.
pub const REQUEST_SCALE: f32 = 2.0;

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

    /// A room switch starts fresh: a temporary network failure must not poison
    /// the key for the next open.
    pub fn clear(&mut self) {
        self.inflight.clear();
        self.failed.clear();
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

/// Whether a spec is a picture a bubble can paint. A voice note and a file card
/// have no image: fetching them on sight downloaded whole OGG/PDF blobs for rows
/// that draw no picture. Playback and save ask for their own bytes on demand.
fn pictorial(spec: &MediaSpec) -> bool {
    !spec.mxc.is_empty()
        && (spec.avatar
            || matches!(
                spec.kind,
                beeper_lite_ui_model::model::Media::Image
                    | beeper_lite_ui_model::model::Media::Video
                    | beeper_lite_ui_model::model::Media::Sticker
            ))
}

/// The keys one message wants, newest-first order preserved by the caller.
fn specs_of(msg: &Msg, max_w: f32) -> Vec<(MediaSpec, u32)> {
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
    if let Some(mxc) = msg.sender_avatar.as_deref().filter(|m| !m.is_empty()) {
        out.push((
            MediaSpec::avatar(mxc),
            avatar_px(SENDER_AVATAR_PT, REQUEST_SCALE),
        ));
    }
    out
}

/// The loaded textures and the requests behind them. One per app.
pub struct MediaState {
    requests: MediaRequests,
    textures: BoundedCache<Image>,
    /// Rune's content-addressed decoder. `None` until `AppSpec::setup` hands it
    /// the app's waker (a test can attach one with a no-op waker).
    decoder: Option<ImageCache>,
    /// The keys the current window wants, so a plan can cancel what left it.
    wanted: HashSet<String>,
    /// The inbox's visible-avatar keys. Separate from `wanted`: the sidebar and
    /// the timeline plan independently and must not cancel each other.
    inbox_wanted: HashSet<String>,
    chat: String,
    window: Option<Range<usize>>,
    /// The bubble width budget of the last plan, so a delivery can re-plan the
    /// same window (the in-flight cap means a full screen's requests finish in
    /// batches; without a re-plan the second batch was never asked for).
    max_w: f32,
}

impl Default for MediaState {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaState {
    pub fn new() -> MediaState {
        MediaState {
            requests: MediaRequests::new(),
            textures: BoundedCache::new(MAX_TEXTURES),
            decoder: None,
            wanted: HashSet::new(),
            inbox_wanted: HashSet::new(),
            chat: String::new(),
            window: None,
            max_w: 0.0,
        }
    }

    /// Attach Rune's image cache (built in `AppSpec::setup`, where the app's
    /// waker exists).
    pub fn attach_decoder(&mut self, cache: ImageCache) {
        self.decoder = Some(cache);
    }

    pub fn has_decoder(&self) -> bool {
        self.decoder.is_some()
    }

    pub fn textures_len(&self) -> usize {
        self.textures.len()
    }

    pub fn inflight_len(&self) -> usize {
        self.requests.inflight_len()
    }

    pub fn window(&self) -> Option<Range<usize>> {
        self.window.clone()
    }

    /// The width budget the current window was planned with, for re-planning
    /// after a delivery (see [`MediaState::loaded`]).
    pub fn max_w(&self) -> Option<f32> {
        self.window.as_ref().map(|_| self.max_w)
    }

    /// The decoded handle for `key`, without touching the LRU order (the view
    /// asks on every frame the row draws).
    pub fn image(&self, key: &str) -> Option<&Image> {
        self.textures.peek(key)
    }

    /// Plan fetches for the visible rows `visible` of `chat_id`.
    pub fn plan(&mut self, chat_id: &str, rows: &[Msg], visible: Range<usize>, max_w: f32) -> Plan {
        let left_chat = chat_id != self.chat;
        // Keys the previous window still wanted: on a chat switch every one of
        // them is dropped, not just the ones outside the new range.
        let mut cancel: Vec<String> = Vec::new();
        if left_chat {
            cancel.extend(self.wanted.iter().cloned());
            self.chat = chat_id.to_string();
            self.requests.clear();
            self.wanted.clear();
        }
        let visible = visible.start.min(rows.len())..visible.end.min(rows.len());
        // Bottom-up: the newest rows are what the reader is looking at, so their
        // images land first when the window holds more than the in-flight cap.
        let mut wanted_order: Vec<(String, MediaSpec, u32)> = Vec::new();
        let mut wanted: HashSet<String> = HashSet::new();
        for index in visible.clone().rev() {
            let Some(msg) = rows.get(index) else { continue };
            for (spec, px) in specs_of(msg, max_w) {
                if wanted.len() >= MAX_WINDOW_SPECS {
                    break;
                }
                let key = spec.cache_key(px);
                if wanted.insert(key.clone()) {
                    wanted_order.push((key, spec, px));
                }
            }
            if wanted.len() >= MAX_WINDOW_SPECS {
                break;
            }
        }

        // Keys that left the window while still in flight are cancelled; the
        // backend drops the request and the key can be asked for again when the
        // row scrolls back. (A chat switch already cancelled every old key.)
        if !left_chat {
            for key in self.wanted.difference(&wanted) {
                if self.requests.is_inflight(key) {
                    cancel.push(key.clone());
                }
            }
        }
        for key in &cancel {
            self.requests.done(key);
        }

        let mut start = Vec::new();
        for (key, spec, px) in wanted_order {
            if self.requests.inflight_len() >= MAX_INFLIGHT {
                break;
            }
            if self.textures.contains(&key) || self.requests.is_failed(&key) {
                continue;
            }
            if self.requests.want(&spec, px).is_some() {
                start.push(MediaRequest { key, spec, px });
            }
        }
        self.wanted = wanted;
        self.window = Some(visible);
        self.max_w = max_w;
        Plan {
            start,
            cancel,
            left_chat,
        }
    }

    /// Plan the inbox's visible room avatars at `px`.
    ///
    /// `rows` is `(chat id, mxc)` for the rows the sidebar reports visible, in
    /// display order. It shares the request ledger and the texture LRU with the
    /// timeline (so one in-flight cap and one byte bound cover both), but keeps
    /// its own wanted set: scrolling the chat must not cancel the sidebar's
    /// fetches and vice versa. The avatar key comes from the URI the backend
    /// reports (`Backend::avatar_mxc`), which is the same key the fetch answers
    /// with, so the row can paint it the moment it lands.
    pub fn plan_inbox_avatars(&mut self, rows: &[(String, String)], px: u32) -> Plan {
        let wanted: HashSet<String> = rows
            .iter()
            .map(|(_, mxc)| MediaSpec::avatar(mxc.clone()).cache_key(px))
            .collect();
        let mut cancel: Vec<String> = self
            .inbox_wanted
            .difference(&wanted)
            .filter(|key| self.requests.is_inflight(key))
            .cloned()
            .collect();
        // A set difference has no order; sort so cancels, traces and tests are
        // deterministic run to run.
        cancel.sort();
        for key in &cancel {
            self.requests.done(key);
        }

        let mut start = Vec::new();
        for (_, mxc) in rows {
            if self.requests.inflight_len() >= MAX_INFLIGHT {
                break;
            }
            let spec = MediaSpec::avatar(mxc.clone());
            let key = spec.cache_key(px);
            if self.textures.contains(&key) || self.requests.is_failed(&key) {
                continue;
            }
            if self.requests.want(&spec, px).is_some() {
                start.push(MediaRequest { key, spec, px });
            }
        }
        self.inbox_wanted = wanted;
        Plan {
            start,
            cancel,
            left_chat: false,
        }
    }

    /// A blob arrived. Returns true when it produced (or replaced) a texture.
    /// Decoding happens on Rune's image worker; the handle paints the rest of
    /// the mip chain once it is ready.
    ///
    /// A HEIF still is decoded by [`crate::media_heic`] first: Rune's decoder has
    /// no HEVC path, so a HEIC handed to it directly is a corrupt picture. With
    /// the `heic` feature the RGBA reaches the same worker; without it the key is
    /// failed (the reserved box keeps its `HEIC` chip and the row stops asking).
    pub fn loaded(&mut self, key: &str, bytes: &[u8]) -> bool {
        self.requests.done(key);
        let still = crate::media_heic::still(bytes);
        if matches!(
            still,
            Some(crate::media_heic::Still::Unsupported | crate::media_heic::Still::Failed(_))
        ) {
            // The bytes are here but this build cannot draw them. Failing the
            // key keeps the placeholder (with its HEIC label) instead of an
            // empty texture, and stops the retry loop.
            self.requests.failed(key);
            self.textures.mark_failed(key.to_owned());
            return false;
        }
        let Some(decoder) = self.decoder.as_ref() else {
            // No decoder (a fixture or a headless test without setup): the
            // bookkeeping still resolves, so the next frame does not ask again.
            return false;
        };
        let image = match still {
            Some(crate::media_heic::Still::Pixels {
                width,
                height,
                rgba,
            }) => decoder.rgba(width, height, rgba),
            _ => decoder.load(bytes),
        };
        self.textures.insert(key.to_owned(), image);
        true
    }

    /// A fetch failed: remember it so the row does not re-request every frame.
    pub fn failed(&mut self, key: &str) {
        self.requests.failed(key);
        self.textures.mark_failed(key.to_owned());
    }

    /// Leaving the chat: cancel the bookkeeping (the app aborts the backend
    /// tasks). Textures stay in the LRU: going back to a chat must not refetch
    /// an image that is still resident.
    pub fn leave(&mut self) -> Vec<String> {
        let keys: Vec<String> = self.wanted.iter().cloned().collect();
        self.requests.clear();
        self.wanted.clear();
        self.window = None;
        self.chat.clear();
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beeper_lite_ui_model::model::Media;

    fn spec() -> MediaSpec {
        let mut spec = MediaSpec::avatar("mxc://beeper.com/a");
        spec.avatar = false;
        spec
    }

    fn image_msg(id: &str, mxc: &str) -> Msg {
        let mut msg = Msg::new(id, "Ada", "", false, 1_700_000_000);
        let mut spec = MediaSpec::avatar(mxc);
        spec.avatar = false;
        spec.kind = Media::Image;
        msg.media_spec = Some(spec);
        msg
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
        // Every bubble picture shares one request size, whatever box asks for
        // it: this is what makes a sticker's 148 pt paint and the planner's
        // 420 pt request the same texture.
        assert_eq!(bubble_px(148.0, 2.0), BUBBLE_PX);
        assert_eq!(bubble_px(320.0, 1.0), BUBBLE_PX);
        assert_eq!(bubble_px(4000.0, 1.0), BUBBLE_PX);
        assert_eq!(BUBBLE_PX, 720, "360 pt at 2x, the widest bubble");
        assert_eq!(avatar_px(32.0, 1.0), 32);
        assert_eq!(avatar_px(32.0, 2.0), 64);
        assert_eq!(avatar_px(0.0, 1.0), 16);
    }

    #[test]
    fn only_pictures_are_planned() {
        let mut rows = vec![image_msg("m0", "mxc://beeper.com/0")];
        let mut voice = Msg::new("v", "Ada", "", false, 1_700_000_000);
        voice.media = Media::Voice;
        let mut voice_spec = MediaSpec::avatar("mxc://beeper.com/voice");
        voice_spec.avatar = false;
        voice_spec.kind = Media::Voice;
        voice.media_spec = Some(voice_spec);
        rows.push(voice);
        let mut file = Msg::new("f", "Ada", "", false, 1_700_000_000);
        file.media = Media::File;
        let mut file_spec = MediaSpec::avatar("mxc://beeper.com/file");
        file_spec.avatar = false;
        file_spec.kind = Media::File;
        file.media_spec = Some(file_spec);
        rows.push(file);
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 0..3, 420.0);
        assert_eq!(plan.start.len(), 1, "one picture, not the voice or file");
        assert!(plan.start[0].key.contains("beeper.com/0"));
        // The voice note's row still exists; its bytes arrive on play, not now.
        assert!(rows[1].media_spec.is_some());
    }

    #[test]
    fn only_visible_rows_are_planned_and_the_cap_bounds_them() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 8..20, 420.0);
        // The first plan for a chat enters it: nothing is cancelled, everything
        // in the window is new.
        assert!(plan.left_chat);
        assert!(plan.cancel.is_empty());
        assert_eq!(plan.start.len() as u32, MAX_INFLIGHT as u32);
        assert!(
            plan.start
                .iter()
                .all(|r| r.key.contains("mxc://beeper.com/")),
            "requests carry the spec they belong to"
        );
        // Bottom-up: the first request is the last visible row.
        assert!(plan.start[0].key.contains("beeper.com/19"));
        assert!(plan.start.iter().all(|r| !r.key.contains("/0:")));
        assert_eq!(media.inflight_len(), MAX_INFLIGHT);
    }

    #[test]
    fn a_row_leaving_the_window_cancels_its_fetch() {
        let rows: Vec<Msg> = (0..10)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        let first = media.plan("room", &rows, 0..4, 420.0);
        let first_keys: HashSet<String> = first.start.iter().map(|r| r.key.clone()).collect();
        assert_eq!(first_keys.len(), 4);
        let second = media.plan("room", &rows, 6..9, 420.0);
        assert!(!second.left_chat);
        assert_eq!(
            second.cancel.len(),
            4,
            "every key of the old window is dropped"
        );
        assert!(second.cancel.iter().all(|k| first_keys.contains(k)));
        assert_eq!(media.inflight_len(), 3, "only the new window is in flight");
    }

    #[test]
    fn leaving_the_chat_cancels_everything_and_keeps_textures() {
        let rows = vec![image_msg("m0", "mxc://beeper.com/0")];
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let first = media.plan("room-a", &rows, 0..1, 420.0);
        assert_eq!(media.inflight_len(), 1);
        let key = first.start[0].key.clone();
        // A loaded blob stays resident across the switch (the LRU owns it).
        assert!(media.loaded(&key, b"not-an-image-until-decoded"));
        assert_eq!(media.textures_len(), 1);

        let plan = media.plan(
            "room-b",
            &[image_msg("n0", "mxc://beeper.com/1")],
            0..1,
            420.0,
        );
        assert!(plan.left_chat);
        assert_eq!(
            plan.cancel,
            vec![key.clone()],
            "the old chat's fetch is dropped"
        );
        assert_eq!(media.inflight_len(), 1, "room-b's own request");
        assert_eq!(media.textures_len(), 1, "the texture survives the switch");
    }

    #[test]
    fn a_failed_key_is_not_asked_for_again() {
        let rows = vec![image_msg("m0", "mxc://beeper.com/bad")];
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 0..1, 420.0);
        let key = plan.start[0].key.clone();
        media.failed(&key);
        let again = media.plan("room", &rows, 0..1, 420.0);
        assert!(again.start.is_empty());
    }
}
