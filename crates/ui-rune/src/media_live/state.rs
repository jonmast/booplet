//! The decoded texture cache and the requests behind it (booplet-8zm).
//!
//! One [`MediaState`] per app: in-flight bookkeeping, the byte-weighted
//! off-screen cache, the pinned visible set and the re-weigh when Rune reports
//! a picture's real decoded size.

use std::collections::HashMap;

use booplet_ui_model::backend::MediaRequest;
use booplet_ui_model::cache::WeightedCache;
use booplet_ui_model::model::{Avatar, Msg};
use rune::{Image, ImageCache};

use super::plan::{
    Bias, MediaRequests, Plan, Planned, bias_after, margin_order, pictorial, plan_avatar_row,
    plan_row,
};
use super::*;

/// The loaded textures and the requests behind them. One per app.
pub struct MediaState {
    pub(super) requests: MediaRequests,
    pub(super) textures: WeightedCache<Image>,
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
    pub(super) deferred: HashSet<String>,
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
