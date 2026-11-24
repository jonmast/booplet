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

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use booplet_ui_model::backend::MediaRequest;
use booplet_ui_model::cache::WeightedCache;
use booplet_ui_model::model::{Avatar, MediaSpec, Msg};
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
enum Bias {
    /// Toward lower row indices (older messages / rows above).
    Older,
    /// Toward higher row indices (newer messages / rows below).
    Newer,
}

fn bias_after(previous: Option<usize>, current_start: usize, bias: Bias) -> Bias {
    match previous {
        Some(previous) if current_start < previous => Bias::Older,
        Some(previous) if current_start > previous => Bias::Newer,
        _ => bias,
    }
}

/// Row indices in the look-ahead margin, nearest to the window first. The two
/// sides are interleaved by distance; `bias` breaks the tie on each ring.
fn margin_order(visible: &Range<usize>, len: usize, bias: Bias) -> Vec<usize> {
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
type Planned = (String, MediaSpec, u32);

/// Add one row's specs while the plan has room. `sizes` records the decoded-byte
/// estimate under the cache key so delivery can charge the byte budget.
fn plan_row(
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

fn plan_avatar_row(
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
fn pictorial(spec: &MediaSpec) -> bool {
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
    if let Some(avatar) = msg.sender_avatar.as_ref().filter(|a| !a.is_empty()) {
        out.push((avatar.spec(), avatar_px(SENDER_AVATAR_PT, REQUEST_SCALE)));
    }
    out
}

/// The loaded textures and the requests behind them. One per app.
pub struct MediaState {
    requests: MediaRequests,
    textures: WeightedCache<Image>,
    /// Rune's content-addressed decoder. `None` until `AppSpec::setup` hands it
    /// the app's waker (a test can attach one with a no-op waker).
    decoder: Option<ImageCache>,
    /// The keys the current extended window wants, so a plan can cancel what
    /// left it. The extended window is the visible rows plus the look-ahead
    /// margin; a key inside it is never cancelled.
    wanted: HashSet<String>,
    /// The keys the viewport reported as visible at the last plan. They are
    /// pinned in the texture cache: the byte budget bounds the prefetch
    /// backlog, never the screen.
    visible: HashSet<String>,
    /// Keys that were in the cache and were evicted (or refused) while the
    /// extended window still wanted them. Re-asking on the next plan would
    /// fetch → evict → fetch forever; the key is asked for again once it
    /// leaves the window, or the moment it becomes visible.
    deferred: HashSet<String>,
    /// Some cached entry's real decoded size is not known yet: Rune's worker
    /// finished the bytes but may still be decoding. The frame poll re-weighs
    /// until every entry is settled.
    weight_dirty: bool,
    /// The inbox's extended avatar keys. Separate from `wanted`: the sidebar and
    /// the timeline plan independently and must not cancel each other.
    inbox_wanted: HashSet<String>,
    /// The open chat's header avatar key. One key, planned with the chat
    /// switch and kept alive while that chat is open: in the compact layout
    /// there is no sidebar to ask for it, and a header that never fetches is
    /// why the top of the chat showed gradient initials while the inbox row
    /// showed the room photo.
    header_wanted: HashSet<String>,
    /// The header key has produced a texture (or failed). The timeline plan
    /// clears the shared request ledger on a chat switch, so without this the
    /// header would ask again for a fetch that is still physically in flight.
    header_settled: bool,
    /// Decoded-byte weights for keys a plan has asked for, so delivery can
    /// charge the byte budget (Rune's worker may not have decoded yet). Pruned
    /// to the current wanted sets on every plan.
    sizes: HashMap<String, usize>,
    chat: String,
    window: Option<Range<usize>>,
    /// The timeline length at the previous plan. A change means rows were
    /// prepended/appended (opening a room, paginating): that is a layout
    /// change, not the reader scrolling, so look-ahead waits.
    last_len: usize,
    /// The previous visible window (timeline), for the scroll-direction bias.
    last_visible: Option<Range<usize>>,
    /// The last plan's extended window in eviction order: farthest margin
    /// first, visible rows last. A delivery re-applies it so the pictures
    /// nearest the viewport are the last evicted, whatever order the network
    /// happened to deliver them in.
    lru_order: Vec<String>,
    prefer: Bias,
    /// The inbox's previous window start and bias (it scrolls independently).
    inbox_last: Option<usize>,
    inbox_prefer: Bias,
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
            textures: WeightedCache::new(MAX_TEXTURE_ENTRIES, MEDIA_BYTES),
            decoder: None,
            wanted: HashSet::new(),
            visible: HashSet::new(),
            deferred: HashSet::new(),
            weight_dirty: false,
            inbox_wanted: HashSet::new(),
            header_wanted: HashSet::new(),
            header_settled: false,
            sizes: HashMap::new(),
            chat: String::new(),
            window: None,
            last_len: 0,
            last_visible: None,
            lru_order: Vec::new(),
            prefer: Bias::Older,
            inbox_last: None,
            inbox_prefer: Bias::Older,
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

    /// Decoded bytes the shared texture cache holds (the pinned viewport can
    /// exceed [`MEDIA_BYTES`]; the budget bounds the off-screen backlog).
    pub fn textures_bytes(&self) -> usize {
        self.textures.bytes()
    }

    pub fn inflight_len(&self) -> usize {
        self.requests.inflight_len()
    }

    /// Plan one Chat Info grid tile's thumbnail (booplet-rb8).
    ///
    /// The grid's rows can be older than any loaded timeline row, so the
    /// timeline's viewport plan never sees them. This asks at the same bubble
    /// size every painter uses ([`BUBBLE_PX`]) through the same request ledger,
    /// so a tile already resident, in flight or failed is not asked again. A
    /// tile paints its gradient until the texture lands: nothing waits on the
    /// fetch.
    pub fn plan_info_row(&mut self, msg: &Msg) -> Option<MediaRequest> {
        let spec = msg.media_spec.as_ref().filter(|spec| pictorial(spec))?;
        let px = bubble_px(0.0, REQUEST_SCALE);
        if self.textures.contains(&spec.cache_key(px)) {
            return None;
        }
        let key = self.requests.want(spec, px)?;
        self.sizes
            .insert(key.clone(), texture_bytes(px, spec.aspect, spec.avatar));
        Some(MediaRequest {
            key,
            spec: spec.clone(),
            px,
        })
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
    /// asks on every frame the row draws). The plan touches the visible keys
    /// in one batch instead, so a prefetch burst cannot evict them.
    pub fn image(&self, key: &str) -> Option<&Image> {
        self.textures.peek(key)
    }

    /// Plan fetches for the visible rows `visible` of `chat_id`.
    ///
    /// Order is what guarantees the reader never waits: every visible row is
    /// planned first (bottom-up, newest first). Look-ahead starts on the first
    /// scroll (not when a room opens or pages in), then covers about one
    /// viewport each way, nearest-first and biased toward the direction of
    /// travel, and only as far as the decoded-byte budget can hold. If the
    /// in-flight cap is full of prefetches when a visible row needs a slot, a
    /// prefetch is cancelled to make room.
    pub fn plan(&mut self, chat_id: &str, rows: &[Msg], visible: Range<usize>, max_w: f32) -> Plan {
        let left_chat = chat_id != self.chat;
        // Keys the previous window still wanted: on a chat switch every one of
        // them is dropped, not just the ones outside the new range.
        let mut cancel: Vec<String> = Vec::new();
        if left_chat {
            cancel.extend(self.wanted.iter().cloned());
            self.chat = chat_id.to_string();
            let keep: HashSet<String> = self
                .inbox_wanted
                .union(&self.header_wanted)
                .cloned()
                .collect();
            self.requests.clear_except(&keep);
            self.wanted.clear();
            self.last_visible = None;
            self.last_len = 0;
            self.prefer = Bias::Older;
        }
        let visible = visible.start.min(rows.len())..visible.end.min(rows.len());
        // The first plan of a chat has no direction of travel yet: the reader
        // has just opened it and is looking at the newest rows. Fetching the
        // previous screenful eagerly here doubled the live RSS at rest: a
        // bridge can answer a 720 px thumbnail request with a full-size
        // original, so each unlooked-at picture costs 5–12 MB of decoded
        // pixels. Look-ahead starts on the first scroll, when it can be biased
        // toward where the reader is actually going.
        let first_plan = self
            .last_visible
            .as_ref()
            .is_none_or(|previous| previous.is_empty());
        // Rows being prepended (pagination, an open) move the window indices
        // without the reader scrolling. That is not a direction of travel.
        let layout_changed = rows.len() != self.last_len;
        let prefer = bias_after(
            self.last_visible.as_ref().map(|r| r.start),
            visible.start,
            self.prefer,
        );

        let mut ordered: Vec<Planned> = Vec::new();
        let mut wanted: HashSet<String> = HashSet::new();
        let mut sizes: HashMap<String, usize> = HashMap::new();
        // 1. Visible rows, bottom-up: the newest rows are what the reader is
        // looking at, so their images land first when the window holds more
        // than the in-flight cap.
        for index in visible.clone().rev() {
            plan_row(rows, index, max_w, &mut ordered, &mut wanted, &mut sizes);
        }
        let visible_keys: HashSet<String> = ordered.iter().map(|(key, ..)| key.clone()).collect();
        // 2. Look-ahead: about one viewport each way, nearest-first. Never on
        // the first plan (see above): opening a room must not download its
        // previous screenful.
        if !first_plan && !layout_changed {
            for index in margin_order(&visible, rows.len(), prefer) {
                plan_row(rows, index, max_w, &mut ordered, &mut wanted, &mut sizes);
            }
        }

        // Record the weights before any delivery can land, then keep only the
        // keys still in this plan or the inbox's (a delivery may arrive after
        // the next plan; `key_bytes` is the fallback there).
        self.sizes.extend(sizes);
        self.sizes.retain(|key, _| {
            wanted.contains(key)
                || self.inbox_wanted.contains(key)
                || self.header_wanted.contains(key)
        });

        // Keys that left the extended window while still in flight are
        // cancelled; the backend drops the request and the key can be asked for
        // again when the row scrolls back. (A chat switch already cancelled
        // every old key.)
        let mut cancelled: HashSet<String> = HashSet::new();
        if !left_chat {
            for key in self.wanted.difference(&wanted) {
                if self.header_wanted.contains(key) {
                    continue;
                }
                if self.requests.is_inflight(key) && cancelled.insert(key.clone()) {
                    cancel.push(key.clone());
                }
            }
        }
        for key in &cancelled {
            self.requests.done(key);
        }

        // Keep the extended window warm in the LRU in order of distance:
        // farthest margin first, then the nearest rows, then the visible rows
        // last. A delivery burst cannot push out what the reader is about to
        // see, and when the byte budget is tight the far edge of the margin is
        // what goes first.
        self.lru_order = ordered
            .iter()
            .rev()
            .map(|(key, _, _)| key.clone())
            .collect();
        for key in &self.lru_order {
            self.textures.touch(key);
        }
        self.settle_budget(&visible_keys, &wanted);
        let start = self.start_planned(ordered, &visible_keys, &mut cancel, &mut cancelled);
        if std::env::var_os("BOOPLET_MEDIA_TRACE").is_some() {
            eprintln!(
                "media plan: room {} visible {}..{} wanted {} cache {} unpinned {}KiB visible {}KiB deferred {} start {} cancel {}",
                id_label(chat_id),
                visible.start,
                visible.end,
                wanted.len(),
                self.textures.len(),
                self.textures.unpinned_bytes() / 1024,
                self.visible_bytes() / 1024,
                self.deferred.len(),
                start.len(),
                cancel.len(),
            );
        }

        self.wanted = wanted;
        self.window = Some(visible.clone());
        self.last_len = rows.len();
        self.last_visible = Some(visible);
        self.prefer = prefer;
        self.max_w = max_w;
        cancel.sort();
        cancel.dedup();
        Plan {
            start,
            cancel,
            left_chat,
        }
    }

    /// Start the planned specs in order, keeping a slot for every visible row.
    /// A prefetch occupying the last slot is cancelled when a visible row needs
    /// it, so visibility always wins.
    fn start_planned(
        &mut self,
        ordered: Vec<Planned>,
        visible_keys: &HashSet<String>,
        cancel: &mut Vec<String>,
        cancelled: &mut HashSet<String>,
    ) -> Vec<MediaRequest> {
        let mut start = Vec::new();
        // Bytes already committed to off-screen decodes: the cache's margin plus
        // prefetches still in flight. The budget must cover both, or a burst of
        // prefetches decodes pictures it will immediately evict.
        let mut reserved = self.textures.unpinned_bytes();
        {
            let estimates: Vec<usize> = self
                .requests
                .inflight_keys()
                .filter(|key| !visible_keys.contains(*key))
                .map(|key| {
                    self.sizes
                        .get(key)
                        .copied()
                        .unwrap_or_else(|| key_bytes(key))
                })
                .collect();
            reserved = reserved.saturating_add(estimates.into_iter().sum());
        }
        for (key, spec, px) in ordered {
            if self.textures.contains(&key) || self.requests.is_failed(&key) {
                continue;
            }
            // The budget could not keep this prefetch: do not fetch it again on
            // every plan (the window still wants it) until it becomes visible or
            // leaves the extended window.
            if self.deferred.contains(&key) && !visible_keys.contains(&key) {
                continue;
            }
            // Do not decode an off-screen picture the budget cannot hold: it
            // would be dropped on arrival. Visible rows always proceed.
            let estimate = self
                .sizes
                .get(&key)
                .copied()
                .unwrap_or_else(|| key_bytes(&key));
            if !visible_keys.contains(&key) && reserved.saturating_add(estimate) > MEDIA_BYTES {
                self.deferred.insert(key.clone());
                continue;
            }
            // Already in flight (a visible row that was in the old margin, or a
            // prefetch that is still wanted): it needs no slot and must not make
            // the planner cancel anything.
            if self.requests.is_inflight(&key) {
                continue;
            }
            if self.requests.inflight_len() >= MAX_INFLIGHT {
                if !visible_keys.contains(&key) {
                    break;
                }
                let Some(victim) = self.requests.pick_prefetch(visible_keys) else {
                    break;
                };
                self.requests.done(&victim);
                if cancelled.insert(victim.clone()) {
                    cancel.push(victim);
                }
            }
            if self.requests.want(&spec, px).is_some() {
                if !visible_keys.contains(&key) {
                    reserved = reserved.saturating_add(estimate);
                }
                start.push(MediaRequest { key, spec, px });
            }
        }
        start
    }

    /// Plan the inbox's room avatars at `px`.
    ///
    /// `rows` is `(chat id, mxc)` in display order for the whole sidebar (an
    /// empty mxc is a chat with no photo). `visible` is the rows the sidebar
    /// reports; the planner adds about one viewport of margin on each side,
    /// visible rows first. It shares the request ledger and the texture cache
    /// with the timeline (so one in-flight cap and one byte budget cover both),
    /// but keeps its own wanted set: scrolling the chat must not cancel the
    /// sidebar's fetches and vice versa. The avatar key comes from the URI the
    /// backend reports (`Backend::avatar`), which is the same key the fetch
    /// answers with, so the row can paint it the moment it lands.
    pub fn plan_inbox_avatars(
        &mut self,
        rows: &[(String, Avatar)],
        visible: Range<usize>,
        px: u32,
    ) -> Plan {
        let len = rows.len();
        let visible = visible.start.min(len)..visible.end.min(len);
        let prefer = bias_after(self.inbox_last, visible.start, self.inbox_prefer);

        let mut ordered: Vec<Planned> = Vec::new();
        let mut wanted: HashSet<String> = HashSet::new();
        let mut sizes: HashMap<String, usize> = HashMap::new();
        // The sidebar is top-down: the first visible row is the top one.
        for index in visible.clone() {
            plan_avatar_row(rows, index, px, &mut ordered, &mut wanted, &mut sizes);
        }
        let visible_keys: HashSet<String> = ordered.iter().map(|(key, ..)| key.clone()).collect();
        for index in margin_order(&visible, len, prefer) {
            plan_avatar_row(rows, index, px, &mut ordered, &mut wanted, &mut sizes);
        }

        self.sizes.extend(sizes);
        self.sizes.retain(|key, _| {
            wanted.contains(key) || self.wanted.contains(key) || self.header_wanted.contains(key)
        });

        // Same rule as the timeline: a dropped avatar that the sidebar still
        // wants is not asked for again until it scrolls out (or back in).
        self.deferred.retain(|key| {
            wanted.contains(key) || self.wanted.contains(key) || self.header_wanted.contains(key)
        });

        let mut cancel: Vec<String> = Vec::new();
        let mut cancelled: HashSet<String> = HashSet::new();
        for key in self.inbox_wanted.difference(&wanted) {
            // The open chat's header uses the same room texture as its inbox
            // row; scrolling that row away must not blank the header.
            if self.header_wanted.contains(key) {
                continue;
            }
            if self.requests.is_inflight(key) && cancelled.insert(key.clone()) {
                cancel.push(key.clone());
            }
        }
        for key in &cancelled {
            self.requests.done(key);
        }

        self.lru_order = ordered
            .iter()
            .rev()
            .map(|(key, _, _)| key.clone())
            .collect();
        for key in &self.lru_order {
            self.textures.touch(key);
        }
        let start = self.start_planned(ordered, &visible_keys, &mut cancel, &mut cancelled);
        self.absorb_dropped(&wanted);

        self.inbox_wanted = wanted;
        self.inbox_last = Some(visible.start);
        self.inbox_prefer = prefer;
        cancel.sort();
        cancel.dedup();
        Plan {
            start,
            cancel,
            left_chat: false,
        }
    }

    /// Plan the open chat's header photo, at the same texture key the inbox row
    /// uses (`px`). The header is one visible element, not a scrolling window:
    /// it is always fetched, pinned, and never deferred. Keeping its key in
    /// [`MediaState::header_wanted`] means neither the timeline plan nor the
    /// sidebar plan can cancel it, and the header keeps drawing the room photo
    /// even when the inbox row that shares the texture scrolls away.
    pub fn plan_header_avatar(&mut self, avatar: Option<&Avatar>, px: u32) -> Plan {
        let mut ordered: Vec<Planned> = Vec::new();
        let mut wanted: HashSet<String> = HashSet::new();
        let mut sizes: HashMap<String, usize> = HashMap::new();
        if let Some(avatar) = avatar.filter(|a| !a.is_empty()) {
            let spec = avatar.spec();
            let key = spec.cache_key(px);
            if wanted.insert(key.clone()) {
                sizes.insert(key.clone(), texture_bytes(px, 1.0, true));
                ordered.push((key, spec, px));
            }
        }

        let same_key = wanted == self.header_wanted;
        if !same_key {
            self.header_settled = false;
        } else if !self.header_settled {
            // This key was already asked for on an earlier plan. The timeline
            // plan drops the shared ledger on a chat switch while the backend
            // fetch keeps running, so asking again would duplicate a fetch the
            // header is still waiting for.
            ordered.clear();
        }

        self.sizes.extend(sizes);
        self.sizes.retain(|key, _| {
            wanted.contains(key)
                || self.wanted.contains(key)
                || self.inbox_wanted.contains(key)
                || self.header_wanted.contains(key)
        });

        // The old chat's header photo is no longer on screen. Leave it to the
        // timeline/sidebar if either still wants the same room texture, else
        // cancel an in-flight fetch.
        let mut cancel: Vec<String> = Vec::new();
        let mut cancelled: HashSet<String> = HashSet::new();
        for key in self.header_wanted.difference(&wanted) {
            if self.wanted.contains(key) || self.inbox_wanted.contains(key) {
                continue;
            }
            if self.requests.is_inflight(key) && cancelled.insert(key.clone()) {
                cancel.push(key.clone());
            }
        }
        for key in &cancelled {
            self.requests.done(key);
        }

        for key in &wanted {
            self.textures.touch(key);
            self.textures.pin(key);
        }
        let start = self.start_planned(ordered, &wanted, &mut cancel, &mut cancelled);

        self.header_wanted = wanted;
        cancel.sort();
        cancel.dedup();
        Plan {
            start,
            cancel,
            left_chat: false,
        }
    }

    /// Plan the new-chat dialog's contact avatars (booplet-ta9).
    ///
    /// The dialog draws a short list (`new_chat::MAX_ROWS`) and every row is on
    /// screen at once, so each avatar is treated as visible: no margin, no
    /// byte-budget deferral, and the shared request ledger plus the texture
    /// cache make a filter change or a reopen ask only for the pictures that are
    /// not already resident. Rows without an avatar (or with an empty URI) are
    /// skipped, which is the initials fallback.
    pub fn plan_contact_avatars(&mut self, rows: &[(String, Avatar)], px: u32) -> Plan {
        let mut ordered: Vec<Planned> = Vec::new();
        let mut wanted: HashSet<String> = HashSet::new();
        let mut sizes: HashMap<String, usize> = HashMap::new();
        for index in 0..rows.len() {
            plan_avatar_row(rows, index, px, &mut ordered, &mut wanted, &mut sizes);
        }
        self.sizes.extend(sizes);
        let mut cancel = Vec::new();
        let mut cancelled = HashSet::new();
        let start = self.start_planned(ordered, &wanted, &mut cancel, &mut cancelled);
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
        if self.header_wanted.contains(key) {
            self.header_settled = true;
        }
        // A `view:` key belongs to the lightbox's full-size cache
        // (`media_cache::TextureCache`, bounded separately). Putting a 12 MP
        // still in the bubble cache as well spent the timeline's whole byte
        // budget on a picture the bubbles cannot draw.
        if key.starts_with("view:") {
            return false;
        }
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
        let planned = self.sizes.remove(key);
        let (image, estimate) = match still {
            Some(crate::media_heic::Still::Pixels {
                width,
                height,
                rgba,
            }) => {
                // A HEIC is decoded at its container size: libheif has no
                // scale-to-fit, so the real dimensions are the only honest
                // weight.
                let weight = rgba_bytes(width, height).min(MEDIA_BYTES);
                (decoder.rgba(width, height, rgba), weight)
            }
            _ => (
                decoder.load(bytes),
                planned.unwrap_or_else(|| key_bytes(key)),
            ),
        };
        // The server may answer a thumbnail request with the original file, so
        // the planned size is only an estimate. An inline RGBA (a tiny tile) is
        // ready at once; an encoded picture reports its size when Rune's worker
        // finishes, and `settle_weights` re-weighs it then.
        let weight = image
            .size()
            .map(|[w, h]| rgba_bytes(w, h))
            .unwrap_or(estimate);
        let inserted = self.textures.insert(key.to_owned(), image, weight);
        self.refresh_lru();
        if std::env::var_os("BOOPLET_MEDIA_TRACE").is_some() {
            eprintln!(
                "media load: {} weight {}KiB estimate {}KiB inserted {}",
                id_label(key),
                weight / 1024,
                estimate / 1024,
                inserted
            );
        }
        self.weight_dirty = true;
        let wanted = self.wanted.clone();
        self.absorb_dropped(&wanted);
        inserted
    }

    /// A fetch failed: remember it so the row does not re-request every frame.
    pub fn failed(&mut self, key: &str) {
        self.sizes.remove(key);
        self.requests.failed(key);
        if self.header_wanted.contains(key) {
            self.header_settled = true;
        }
        self.textures.mark_failed(key.to_owned());
    }

    /// Re-weigh every cached picture whose decode has finished, and evict what
    /// the budget cannot hold. Runs from the frame poll while any entry is
    /// still decoding; returns true when an entry left the cache (the row may
    /// need a repaint).
    pub fn settle_weights(&mut self) -> bool {
        if !self.weight_dirty {
            return false;
        }
        let before = self.textures.len();
        self.reweigh_ready();
        let wanted = self.wanted.clone();
        self.absorb_dropped(&wanted);
        self.textures.len() != before
    }

    /// The keys the viewport currently reports as visible (pinned in the cache).
    pub fn visible_bytes(&self) -> usize {
        self.textures
            .keys()
            .filter(|key| self.visible.contains(*key))
            .filter_map(|key| self.textures.weight(key))
            .sum()
    }

    /// Leaving the chat: cancel the bookkeeping (the app aborts the backend
    /// tasks). Textures stay in the cache: going back to a chat must not refetch
    /// an image that is still resident.
    pub fn leave(&mut self) -> Vec<String> {
        let keys: Vec<String> = self.wanted.iter().cloned().collect();
        self.requests.clear();
        self.wanted.clear();
        self.visible.clear();
        self.deferred.clear();
        self.lru_order.clear();
        self.textures.unpin_all();
        self.textures.rebalance();
        self.window = None;
        self.last_len = 0;
        self.last_visible = None;
        self.prefer = Bias::Older;
        self.chat.clear();
        self.sizes.retain(|key, _| self.inbox_wanted.contains(key));
        keys
    }

    /// Pin the current viewport, re-weigh settled decodes, and remember what the
    /// budget had to drop so the next plan does not fetch it again.
    fn settle_budget(&mut self, visible: &HashSet<String>, wanted: &HashSet<String>) {
        self.textures.unpin_all();
        for key in visible {
            self.textures.pin(key);
        }
        self.visible = visible.clone();
        self.reweigh_ready();
        // Entries that were pinned on the previous screen and are now margin
        // become evictable; the budget must apply to them immediately.
        self.textures.rebalance();
        // A deferred key that the reader has now scrolled to must be fetched,
        // not skipped: visibility always wins. Leaving the extended window (or
        // the sidebar's) also makes it eligible again.
        self.deferred.retain(|key| {
            (wanted.contains(key) || self.inbox_wanted.contains(key)) && !visible.contains(key)
        });
        self.absorb_dropped(wanted);
    }

    /// Turn the cache's drops into `deferred`, but only for keys a window still
    /// wants and the reader cannot see.
    fn absorb_dropped(&mut self, wanted: &HashSet<String>) {
        for key in self.textures.take_dropped() {
            let still_wanted = wanted.contains(&key)
                || self.wanted.contains(&key)
                || self.inbox_wanted.contains(&key);
            if still_wanted && !self.visible.contains(&key) {
                self.deferred.insert(key);
            }
        }
    }

    /// Re-apply the last plan's distance order after a delivery, so a burst
    /// cannot make the nearest margin look older than the far edge.
    fn refresh_lru(&mut self) {
        for key in &self.lru_order {
            self.textures.touch(key);
        }
    }

    /// Re-weigh cached pictures whose real pixel size is known now. `weight_dirty`
    /// stays set while any picture is still decoding on Rune's worker.
    fn reweigh_ready(&mut self) {
        let keys: Vec<String> = self.textures.keys().map(str::to_owned).collect();
        let mut pending = false;
        for key in keys {
            let Some(image) = self.textures.peek(&key) else {
                continue;
            };
            if image.error().is_some() {
                continue;
            }
            match image.size() {
                Some([w, h]) => {
                    let real = rgba_bytes(w, h);
                    if self.textures.weight(&key) != Some(real) {
                        if std::env::var_os("BOOPLET_MEDIA_TRACE").is_some() {
                            eprintln!(
                                "media decoded: {} {}x{} = {}KiB",
                                id_label(&key),
                                w,
                                h,
                                real / 1024
                            );
                        }
                        self.textures.reweigh(&key, real);
                    }
                }
                None => pending = true,
            }
        }
        self.weight_dirty = pending;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use booplet_ui_model::model::Media;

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
        spec.aspect = 0.75;
        msg.media_spec = Some(spec);
        msg
    }

    fn text_msg(id: &str) -> Msg {
        Msg::new(id, "Ada", "hello", false, 1_700_000_000)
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
    fn visible_rows_fill_the_cap_before_the_margin() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 8..20, 420.0);
        // The first plan for a chat enters it: nothing is cancelled, everything
        // in the window is new.
        assert!(plan.left_chat);
        assert!(plan.cancel.is_empty());
        assert_eq!(plan.start.len(), MAX_INFLIGHT);
        assert!(
            plan.start
                .iter()
                .all(|r| r.key.contains("mxc://beeper.com/")),
            "requests carry the spec they belong to"
        );
        // Bottom-up: the first request is the last visible row. All ten slots
        // belong to visible rows; the margin is planned but waits for a slot.
        let visible: Vec<String> = (8..20)
            .map(|i| format!("media:mxc://beeper.com/{i}:{BUBBLE_PX}"))
            .collect();
        assert!(
            plan.start.iter().all(|r| visible.contains(&r.key)),
            "a prefetch displaced a visible row: {:?}",
            plan.start.iter().map(|r| &r.key).collect::<Vec<_>>()
        );
        assert!(plan.start[0].key.contains("beeper.com/19"));
        assert_eq!(media.inflight_len(), MAX_INFLIGHT);
    }

    #[test]
    fn a_prefetch_margin_is_planned_after_the_visible_rows() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        // Opening a chat plans only what is on screen: no eager download of the
        // previous screenful (see `MediaState::plan`).
        let opening = media.plan("room", &rows, 10..12, 420.0);
        assert_eq!(opening.start.len(), 2, "no look-ahead on the first plan");
        // A scroll establishes the direction of travel and the margin.
        let plan = media.plan("room", &rows, 9..12, 420.0);
        let keys: Vec<&str> = plan.start.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                // the row that scrolled into view
                "media:mxc://beeper.com/9:720",
                // nearest-first look-ahead, biased toward older (the direction
                // of the scroll), then the newer side, up to the in-flight cap
                "media:mxc://beeper.com/8:720",
                "media:mxc://beeper.com/12:720",
                "media:mxc://beeper.com/7:720",
                "media:mxc://beeper.com/13:720",
            ],
            "visible rows first, then the nearest margin the byte budget can hold"
        );
    }

    #[test]
    fn visible_requests_displace_prefetches_when_the_cap_is_full() {
        // The visible screen is text; the whole in-flight cap is prefetch images
        // for the next screen. A jump puts images on screen: their requests must
        // cancel prefetches rather than queue behind them.
        let mut rows: Vec<Msg> = (0..10).map(|i| text_msg(&format!("t{i}"))).collect();
        rows.extend(
            (10..40).map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}"))),
        );
        let mut media = MediaState::new();
        // The first plan arms the window; the second scrolls into the images
        // and fills the cap with prefetches.
        media.plan("room", &rows, 0..10, 420.0);
        let first = media.plan("room", &rows, 0..10, 420.0);
        assert_eq!(first.start.len(), 4, "the byte budget fills with prefetch");
        assert!(first.start.iter().all(|r| {
            let row: usize = r
                .key
                .rsplit(':')
                .nth(1)
                .and_then(|s| s.rsplit('/').next())
                .and_then(|s| s.parse().ok())
                .unwrap_or(usize::MAX);
            (10..14).contains(&row)
        }));

        let plan = media.plan("room", &rows, 14..24, 420.0);
        let started: Vec<&str> = plan.start.iter().map(|r| r.key.as_str()).collect();
        for i in 20..24 {
            let key = format!("media:mxc://beeper.com/{i}:720");
            assert!(
                started.contains(&key.as_str()),
                "visible row {i} did not start: {started:?}"
            );
        }
        assert!(
            plan.cancel.len() >= 4,
            "prefetches were cancelled to make room: {:?}",
            plan.cancel
        );
        assert!(
            plan.cancel.iter().all(|k| {
                let row: usize = k
                    .rsplit(':')
                    .nth(1)
                    .and_then(|s| s.rsplit('/').next())
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(usize::MAX);
                !(14..24).contains(&row)
            }),
            "no visible row's fetch was cancelled: {:?}",
            plan.cancel
        );
    }

    #[test]
    fn only_keys_outside_the_extended_window_are_cancelled() {
        let rows: Vec<Msg> = (0..20)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        // The opening plan has no margin; the second one arms it.
        media.plan("room", &rows, 6..10, 420.0);
        let armed = media.plan("room", &rows, 6..10, 420.0);
        let in_flight: HashSet<String> = armed.start.iter().map(|r| r.key.clone()).collect();
        // A one-row scroll: the extended windows overlap almost completely, so
        // nothing that is still near the viewport may be cancelled.
        let second = media.plan("room", &rows, 7..11, 420.0);
        assert!(
            second.cancel.is_empty(),
            "a neighbouring prefetch was cancelled: {:?}",
            second.cancel
        );
        for key in &in_flight {
            assert!(
                media.requests.is_inflight(key) || media.textures.contains(key),
                "an in-window prefetch was dropped: {key}"
            );
        }
    }

    #[test]
    fn a_row_leaving_the_extended_window_cancels_its_fetch() {
        let rows: Vec<Msg> = (0..10)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        // Arm the window, then plan visible 0..4 with a 4-row margin below.
        media.plan("room", &rows, 0..1, 420.0);
        let first = media.plan("room", &rows, 0..4, 420.0);
        // Visible 0..4 plus a 4-row margin below: rows 0..8 are in flight.
        assert_eq!(first.start.len(), 7, "row 0 was already in flight");
        assert_eq!(media.inflight_len(), 8);
        let second = media.plan("room", &rows, 6..9, 420.0);
        assert!(!second.left_chat);
        // The new extended window is 3..12: rows 0,1,2 left it, rows 3..8 stay.
        assert_eq!(
            second.cancel,
            vec![
                "media:mxc://beeper.com/0:720".to_string(),
                "media:mxc://beeper.com/1:720".to_string(),
                "media:mxc://beeper.com/2:720".to_string(),
            ],
            "only the rows outside the extended window are dropped"
        );
        assert_eq!(media.inflight_len(), 7, "rows 3..9 are still in flight");
    }

    #[test]
    fn leaving_a_chat_releases_the_textures_it_pinned() {
        let rows: Vec<Msg> = (0..20)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        // Eight on-screen pictures are pinned, so they total more than the
        // off-screen budget (8 × the 2 MB estimate).
        for request in media.plan("room", &rows, 0..8, 420.0).start {
            media.loaded(&request.key, b"not-an-image-until-decoded");
        }
        assert!(media.textures_len() >= 8);
        assert!(media.textures.bytes() > MEDIA_BYTES);
        media.leave();
        assert!(
            media.visible_bytes() == 0,
            "no picture is on screen after leaving"
        );
        assert!(
            media.textures.unpinned_bytes() <= MEDIA_BYTES,
            "the old room's pictures are evicted to the budget: {} > {}",
            media.textures.unpinned_bytes(),
            MEDIA_BYTES
        );
        assert!(
            media.textures_len() < 8,
            "the pinned viewport was released: {} resident",
            media.textures_len()
        );
    }

    #[test]
    fn the_byte_budget_bounds_a_media_chat() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let mut keys = Vec::new();
        // Pump the plan the way `AppState::MediaLoaded` does: a delivery frees a
        // slot for the next picture. The eight-row viewport is pinned; the
        // margin is what the byte budget bounds.
        for _ in 0..6 {
            let plan = media.plan("room", &rows, 16..24, 420.0);
            if plan.start.is_empty() {
                break;
            }
            for request in plan.start {
                keys.push(request.key.clone());
                assert!(media.loaded(&request.key, b"not-an-image-until-decoded"));
            }
        }
        assert!(keys.len() >= 12, "delivered {} pictures", keys.len());
        assert!(
            media.textures.unpinned_bytes() <= MEDIA_BYTES,
            "prefetch kept {} bytes over a {} byte budget",
            media.textures.unpinned_bytes(),
            MEDIA_BYTES
        );
        assert!(
            media.textures.bytes() >= media.visible_bytes(),
            "the pinned viewport is counted in the resident bytes"
        );
        // The planner never starts more prefetch than the budget can hold, so
        // nothing it delivered had to be evicted on arrival.
        assert_eq!(
            media.textures_len(),
            keys.len(),
            "a delivered picture was evicted: the plan overspent the budget"
        );
    }

    #[test]
    fn a_prefetch_the_budget_dropped_is_not_fetched_again_until_visible() {
        let rows: Vec<Msg> = (0..60)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let mut delivered = Vec::new();
        for _ in 0..8 {
            let plan = media.plan("room", &rows, 0..9, 420.0);
            if plan.start.is_empty() {
                break;
            }
            for request in plan.start {
                delivered.push(request.key.clone());
                media.loaded(&request.key, b"not-an-image-until-decoded");
            }
        }
        assert!(
            !media.deferred.is_empty(),
            "the budget deferred a prefetch the window still wants ({} delivered)",
            delivered.len()
        );
        let dropped = media
            .deferred
            .iter()
            .find(|key| !media.textures.contains(key))
            .cloned()
            .expect("a deferred prefetch is not resident");
        // The same window must not fetch it again: that would be an endless
        // fetch → evict → fetch loop.
        let again = media.plan("room", &rows, 0..9, 420.0);
        assert!(
            again.start.iter().all(|r| r.key != dropped),
            "the dropped prefetch was requested again: {:?}",
            again.start
        );
        // Scrolling it on screen makes it visible: visibility always wins.
        let row: usize = dropped
            .rsplit(':')
            .nth(1)
            .and_then(|s| s.rsplit('/').next())
            .and_then(|s| s.parse().ok())
            .expect("row index in the key");
        let visible = media.plan("room", &rows, row..row + 1, 420.0);
        assert!(
            visible.start.iter().any(|r| r.key == dropped),
            "a deferred key that became visible was not fetched: {:?}",
            visible.start
        );
    }

    #[test]
    fn small_avatars_do_not_evict_bubbles_one_for_one() {
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let rows: Vec<Msg> = (0..12)
            .map(|i| image_msg(&format!("b{i}"), &format!("mxc://beeper.com/b{i}")))
            .collect();
        let mut bubbles = Vec::new();
        for _ in 0..2 {
            for request in media.plan("room", &rows, 0..12, 420.0).start {
                bubbles.push(request.key.clone());
                assert!(media.loaded(&request.key, b"bubble"));
            }
        }
        assert_eq!(bubbles.len(), 12, "all twelve bubbles resident");

        // A screenful of room avatars arrives. The old count LRU (12) evicted
        // one bubble per avatar; the byte budget has room for all of them.
        let avatars: Vec<(String, Avatar)> = (0..10)
            .map(|i| {
                (
                    format!("room-{i}"),
                    Avatar::plain(format!("mxc://beeper.com/a{i}")),
                )
            })
            .collect();
        let plan = media.plan_inbox_avatars(&avatars, 0..10, 80);
        assert_eq!(plan.start.len(), 10);
        for request in plan.start {
            assert!(media.loaded(&request.key, b"avatar"));
        }
        for key in &bubbles {
            assert!(
                media.image(key).is_some(),
                "a 35 kB avatar evicted a 2 MB bubble: {key}"
            );
        }
        assert!(media.textures.unpinned_bytes() <= MEDIA_BYTES);
        assert_eq!(media.textures_len(), 22, "12 bubbles + 10 avatars");
    }

    #[test]
    fn the_lightbox_full_size_texture_stays_out_of_the_bubble_cache() {
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        // The viewer insert also reaches this hook; its key is the viewer's and
        // its texture is already in the viewer's own byte-bounded cache.
        assert!(!media.loaded("view:media:mxc://beeper.com/a:1280", b"still"));
        assert_eq!(media.textures_len(), 0);
        assert_eq!(media.textures_bytes(), 0);
    }

    #[test]
    fn a_texture_weight_includes_the_mip_chain() {
        // 720 × 540 RGBA is 1.49 MB; the mip pyramid adds about a third.
        let top = 720 * 540 * 4;
        assert_eq!(texture_bytes(720, 0.75, false), top + top / 3);
        assert_eq!(texture_bytes(80, 1.0, true), 80 * 80 * 4 + 80 * 80 * 4 / 3);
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
