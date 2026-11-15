//! The open room's matrix-sdk-ui `Timeline`, mapped to plain UI rows.
//!
//! Read-only by construction: receipt tracking is explicitly disabled and this
//! module never calls any outgoing message, receipt-marker or typing API.
//!
//! Only one room is open at a time. Dropping `LiveTimeline` cancels the
//! subscription and releases the matrix-sdk-ui timeline (including its event
//! cache handles).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use anyhow::{Context, Result, anyhow};
use matrix_sdk::Client;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::api::Direction;
use matrix_sdk::ruma::events::room::message::MessageType;
use matrix_sdk::ruma::events::room::{EncryptedFile, MediaSource};
use matrix_sdk::ruma::{OwnedMxcUri, UInt};
use matrix_sdk_base::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
use matrix_sdk_ui::eyeball_im::VectorDiff;
use matrix_sdk_ui::timeline::{
    DateDividerMode, EventSendState, MembershipChange, MsgLikeKind, RoomMembershipChange, Timeline,
    TimelineBuilder, TimelineDetails, TimelineItemContent, TimelineReadReceiptTracking,
    VirtualTimelineItem, default_event_filter,
};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::Shared;
use super::proto::{RowData, RowKind, TimelineDiff};
use crate::model::{LinkPreview, MediaKind, MsgData, Network, Reaction, ReplyRef, SendStatus};
use crate::util;

/// How a media blob should be requested from matrix-sdk's media cache.
#[derive(Clone, Debug)]
pub struct MediaSpec {
    pub mxc: String,
    pub encrypted: Option<Value>,
    /// `true` for avatars (square crop); images use `aspect = height / width`.
    pub avatar: bool,
    pub aspect: f32,
    /// What the media is for: thumbnail vs full-file staging.
    pub kind: MediaKind,
}

impl MediaSpec {
    pub fn avatar(mxc: &str) -> Self {
        Self {
            mxc: mxc.to_owned(),
            encrypted: None,
            avatar: true,
            aspect: 1.0,
            kind: MediaKind::Image,
        }
    }

    pub async fn fetch(&self, shared: Arc<Shared>, px: u32) -> Result<Vec<u8>> {
        let client = {
            let st = shared.state.lock().unwrap();
            st.client.clone()
        }
        .ok_or_else(|| anyhow!("not connected"))?;
        let source = match &self.encrypted {
            Some(file) => MediaSource::Encrypted(Box::new(
                serde_json::from_value::<EncryptedFile>(file.clone())
                    .context("parsing encrypted media")?,
            )),
            None => MediaSource::Plain(OwnedMxcUri::from(self.mxc.clone())),
        };
        let width = px.max(16);
        let height = if self.avatar {
            width
        } else {
            ((width as f32 * self.aspect).clamp(48.0, 4096.0)) as u32
        };
        let method = if self.avatar {
            Method::Crop
        } else {
            Method::Scale
        };
        let settings =
            MediaThumbnailSettings::with_method(method, UInt::from(width), UInt::from(height));
        let params = MediaRequestParameters {
            source,
            format: MediaFormat::Thumbnail(settings),
        };
        super::media_trace(format_args!(
            "fetch start mxc={} encrypted={} avatar={} {}x{}",
            self.mxc,
            self.encrypted.is_some(),
            self.avatar,
            width,
            height
        ));
        let bytes = match client.media().get_media_content(&params, true).await {
            Ok(bytes) => bytes,
            Err(first_error) => {
                // Some Beeper/hungryserv media endpoints refuse thumbnail
                // requests (or return an error for images without a stored
                // thumbnail). Fall back to the original file: matrix-sdk
                // decrypts it if necessary and we downscale locally.
                if self.avatar || matches!(params.format, MediaFormat::File) {
                    return Err(first_error).context("fetching media");
                }
                tracing::debug!(%first_error, "media thumbnail failed; fetching the original");
                let full = MediaRequestParameters {
                    source: params.source.clone(),
                    format: MediaFormat::File,
                };
                client
                    .media()
                    .get_media_content(&full, true)
                    .await
                    .context("fetching media (full file after thumbnail failure)")?
            }
        };
        // hungryserv often returns the original image even for a thumbnail
        // request. Decode + downscale here (off the GTK thread) so the texture
        // cache holds display-sized images rather than multi-megapixel ones.
        super::media_trace(format_args!(
            "fetch ok mxc={} {} bytes, sniffed {}",
            self.mxc,
            bytes.len(),
            super::sniff_image(&bytes)
        ));
        Ok(downscale_image(bytes, width, height))
    }

    /// Fetch the original file (matrix-sdk decrypts encrypted media) for
    /// voice/video playback.
    pub async fn fetch_full(&self, shared: Arc<Shared>) -> Result<Vec<u8>> {
        let client = {
            let st = shared.state.lock().unwrap();
            st.client.clone()
        }
        .ok_or_else(|| anyhow!("not connected"))?;
        let source = match &self.encrypted {
            Some(file) => MediaSource::Encrypted(Box::new(
                serde_json::from_value::<EncryptedFile>(file.clone())
                    .context("parsing encrypted media")?,
            )),
            None => MediaSource::Plain(OwnedMxcUri::from(self.mxc.clone())),
        };
        let params = MediaRequestParameters {
            source,
            format: MediaFormat::File,
        };
        client
            .media()
            .get_media_content(&params, true)
            .await
            .context("fetching media file")
    }
}

use matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method;

/// Downscale image bytes to fit `width`×`height` and always re-encode as PNG.
///
/// Re-encoding is not only about size: the app binary is not wrapped by GTK, so
/// the GDK pixbuf loader path has no JPEG module on this host. Bridged photos
/// arrive as JPEG, and handing raw JPEG bytes to `gdk::Texture::from_bytes`
/// yields a failed texture (a broken-image placeholder). PNG is built into GTK.
/// Undecodable bytes are returned unchanged so the UI can still show a failure.
fn downscale_image(bytes: Vec<u8>, width: u32, height: u32) -> Vec<u8> {
    use image::imageops::FilterType;
    let image = match image::load_from_memory(&bytes) {
        Ok(image) => image,
        Err(e) => {
            tracing::debug!(%e, "could not decode media for downscale");
            super::media_trace(format_args!("decode failed: {e}"));
            return bytes;
        }
    };
    super::media_trace(format_args!(
        "decoded {:?} {}x{} -> fit {width}x{height}",
        image.color(),
        image.width(),
        image.height()
    ));
    let (w, h) = (width.max(1), height.max(1));
    let resized = if image.width() <= w && image.height() <= h {
        image
    } else {
        image.resize(w, h, FilterType::Triangle)
    };
    let mut out = std::io::Cursor::new(Vec::new());
    match resized.write_to(&mut out, image::ImageFormat::Png) {
        Ok(()) => {
            let out = out.into_inner();
            super::media_trace(format_args!("re-encoded png {} bytes", out.len()));
            out
        }
        Err(e) => {
            tracing::debug!(%e, "could not re-encode media as PNG");
            super::media_trace(format_args!("png encode failed: {e}"));
            bytes
        }
    }
}

/// A live timeline feed for the chat pane. Dropping it cancels the task.
pub struct LiveTimeline {
    pub rx: Receiver<TimelineDiff>,
    rt: Handle,
    room_id: String,
    shared: Arc<Shared>,
    timeline: Arc<Mutex<Option<Arc<Timeline>>>>,
    cancel: Option<oneshot::Sender<()>>,
    paginating: Arc<AtomicBool>,
    at_start: Arc<AtomicBool>,
}

impl LiveTimeline {
    pub fn open(
        shared: Arc<Shared>,
        client: Client,
        room_id: String,
        network: Network,
    ) -> Option<Self> {
        let parsed = matrix_sdk::ruma::RoomId::parse(&room_id).ok()?;
        let room = client.get_room(&parsed)?;
        let (tx, rx) = channel();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let rt = shared.rt.handle().clone();
        let paginating = Arc::new(AtomicBool::new(false));
        let at_start = Arc::new(AtomicBool::new(false));
        let timeline_slot: Arc<Mutex<Option<Arc<Timeline>>>> = Arc::new(Mutex::new(None));
        let me = shared
            .state
            .lock()
            .unwrap()
            .record
            .as_ref()
            .map(|r| r.user_id.clone())
            .unwrap_or_default();

        let task_shared = shared.clone();
        let task_at_start = at_start.clone();
        let task_slot = timeline_slot.clone();
        rt.spawn(async move {
            if let Err(e) = run_timeline(
                task_shared,
                room,
                me,
                network,
                tx,
                cancel_rx,
                task_at_start,
                task_slot,
            )
            .await
            {
                tracing::warn!(%e, "timeline task ended with an error");
            }
        });

        Some(LiveTimeline {
            rx,
            rt,
            room_id,
            shared,
            timeline: timeline_slot,
            cancel: Some(cancel_tx),
            paginating,
            at_start,
        })
    }

    /// Ask matrix-sdk-ui for another page. Safe to call from a scroll handler.
    pub fn paginate(&self, n: u16) {
        let Some(timeline) = self.timeline.lock().ok().and_then(|t| t.clone()) else {
            return;
        };
        if self.at_start.load(Ordering::Relaxed) || self.paginating.swap(true, Ordering::SeqCst) {
            return;
        }
        let label = room_label(&self.room_id);
        let paginating = self.paginating.clone();
        let at_start = self.at_start.clone();
        self.rt.spawn(async move {
            let started = std::time::Instant::now();
            match timeline.paginate_backwards(n).await {
                Ok(hit_start) => {
                    paginating.store(false, Ordering::SeqCst);
                    timeline_trace(format_args!(
                        "{label}: scroll paginate back({n}): hit_start={hit_start}, {:?}",
                        started.elapsed()
                    ));
                    if hit_start {
                        at_start.store(true, Ordering::SeqCst);
                    }
                }
                Err(e) => {
                    paginating.store(false, Ordering::SeqCst);
                    tracing::warn!(%e, "back-pagination failed");
                }
            }
        });
    }

    pub fn at_start(&self) -> bool {
        self.at_start.load(Ordering::Relaxed)
    }
}

impl Drop for LiveTimeline {
    fn drop(&mut self) {
        // Closing the oneshot makes the select! in run_timeline complete.
        self.cancel.take();
        if let Ok(mut slot) = self.timeline.lock() {
            slot.take();
        }
        // Sending targets only the open room; a room switch invalidates both
        // the timeline handle and every pending local-echo association.
        #[cfg(feature = "live-send")]
        {
            if let Ok(mut active) = self.shared.active.lock()
                && active.as_ref().is_some_and(|a| a.room_id == self.room_id)
            {
                *active = None;
            }
            self.shared.outgoing.lock().unwrap().clear();
        }
    }
}

async fn run_timeline(
    shared: Arc<Shared>,
    room: matrix_sdk::Room,
    me: String,
    network: Network,
    tx: std::sync::mpsc::Sender<TimelineDiff>,
    mut cancel: oneshot::Receiver<()>,
    at_start: Arc<AtomicBool>,
    timeline_slot: Arc<Mutex<Option<Arc<Timeline>>>>,
) -> Result<()> {
    let opened_at = std::time::Instant::now();
    let client = room.client();
    let room_id = room.room_id().to_owned();
    let label = room_label(room_id.as_str());
    // What the event cache can hand a live timeline *before* this open. An empty
    // cache always paginates from the end of the room, so only a non-empty one
    // can have a stale tail.
    let cached_tail = cache_tail(&client, &room_id).await;
    trace_chunks(&client, &room_id, &label).await;
    if cached_tail.is_none() {
        // No cached timeline and therefore no pagination token: matrix-sdk would
        // wait 3 s for a `prev_batch` from sync before fetching the room's
        // newest page. Seed the newest page from history instead (one request).
        seed_history(&client, &room, &label).await;
    }

    let timeline = open_timeline(&room, &shared, &timeline_slot).await?;
    let (mut items, mut stream) = timeline.subscribe().await;
    let mut mapper = Mapper::new(shared.clone(), me, network);
    // Paint as soon as there is anything to show: a seeded room already has its
    // newest page, so no pagination runs before the first paint. The 400 ms fill
    // tick below keeps paginating while the pane is short of a viewport; those
    // diffs prepend older rows and the chat pane preserves its scroll position
    // for them. Waiting for the full viewport here delayed the first paint by
    // seconds.
    let mut pages = 0usize;
    if visible_rows(&items) == 0 {
        pages = fill_initial(&timeline, &mut stream, &mut items, &at_start, 1).await;
    }
    timeline_trace(format_args!(
        "{label}: opened with {pages} history pages, {} items, {} visible, newest {} in {:?}",
        items.len(),
        visible_rows(&items),
        items
            .iter()
            .rev()
            .find_map(item_newest_ts)
            .map_or_else(|| "-".to_owned(), clock),
        opened_at.elapsed()
    ));

    let rows = mapper.map_initial(&items);
    if tx.send(TimelineDiff::Reset(rows)).is_err() {
        return Ok(());
    }

    // A live matrix-sdk-ui timeline is fed by the event cache and can only
    // paginate *backwards*. Anything the cache missed at the tail is therefore
    // invisible forever: the initial fill above asks for older pages, so the
    // pane shows old history up to the stale cache tail and never the newest
    // messages. That happens when a `/sync` batch was consumed without reaching
    // this store (every `bl` command shares the session and its sync token, and
    // a CLI that exits right after `sync_once` can lose the event-cache write
    // race) or when a sync dropped this room's events.
    //
    // Compare the cache tail with the server (one read-only `/messages` page)
    // and, when the server is ahead, clear the stale caches and let the now
    // empty timeline paginate from the server's newest page. The old rows stay
    // on screen until the repaired snapshot arrives, so the chat does not blank
    // out.
    if let Some((cached_newest, cached_len)) = cached_tail {
        let server_newest = remote_tail(&room).await;
        timeline_trace(format_args!(
            "{label}: tail check: cache {cached_len} events, newest {}; server newest {}",
            clock(cached_newest),
            server_newest.map_or_else(|| "-".to_owned(), clock)
        ));
        if let Some(server_newest) = server_newest
            && server_newest > cached_newest
        {
            timeline_trace(format_args!(
                "{label}: STALE TAIL: server is {} s ahead of the event cache; clearing the event cache and re-paginating from the newest page",
                (server_newest - cached_newest) / 1000
            ));
            // `forget_room` leaves the room's state entry behind in matrix-sdk
            // 0.19 and every later `event_cache().room()` fails with
            // `CacheStateAlreadyExists`, so use the documented "clear everything,
            // keep the cache handles alive" path instead. It is heavier than this
            // one room needs, but it only runs when the store is genuinely
            // behind the server.
            match client.event_cache().clear_all_rooms().await {
                Ok(()) => {
                    // The wipe reaches this timeline as a `Clear` diff.
                    drain_until_cleared(&mut stream, &mut items).await;
                    // The repair emptied this room's cache too: seed it again so
                    // the rebuild is one round-trip instead of the 3 s
                    // empty-cache wait plus a pagination request.
                    seed_history(&client, &room, &label).await;
                    at_start.store(false, Ordering::SeqCst);
                    pages = fill_initial(&timeline, &mut stream, &mut items, &at_start, 1).await;
                    // One pagination produces several diff batches (each event is
                    // inserted, then re-indexed by the date-divider adjuster).
                    // Collect the tail of them so the `Reset` below is a complete
                    // snapshot instead of a partial one.
                    let extra = drain_quiet(&mut stream, &mut items).await;
                    timeline_trace(format_args!(
                        "{label}: re-paginated after the cache repair: {pages} pages, {extra} late diff batches, {} items, newest {}",
                        items.len(),
                        items
                            .iter()
                            .rev()
                            .find_map(item_newest_ts)
                            .map_or_else(|| "-".to_owned(), clock)
                    ));
                    let rows = mapper.map_initial(&items);
                    if tx.send(TimelineDiff::Reset(rows)).is_err() {
                        return Ok(());
                    }
                }
                Err(e) => tracing::warn!(%e, "could not clear the stale event cache"),
            }
        }
    }

    let mut fill_tick = tokio::time::interval(std::time::Duration::from_millis(400));
    fill_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut cancel => break,
            _ = fill_tick.tick() => {
                // Safety net for a timeline that was still empty when it was
                // built (event cache warming up, slow history fetch): keep
                // requesting history until the pane can fill a viewport.
                if !at_start.load(Ordering::SeqCst)
                    && visible_rows(&items) < INITIAL_VISIBLE_TARGET
                {
                    match timeline.paginate_backwards(30).await {
                        Ok(hit_start) => {
                            timeline_trace(format_args!(
                                "{label}: fill tick paginated: hit_start={hit_start}, {} items",
                                items.len()
                            ));
                            if hit_start {
                                at_start.store(true, Ordering::SeqCst);
                            }
                        }
                        Err(e) => tracing::warn!(%e, "back-pagination failed"),
                    }
                }
            }
            batch = futures_util::StreamExt::next(&mut stream) => {
                match batch {
                    Some(diffs) => {
                        for diff in diffs {
                            if timeline_trace_on() {
                                timeline_trace(format_args!(
                                    "{label}: diff {} -> {} items, newest {}",
                                    diff_label(&diff),
                                    items.len(),
                                    items
                                        .iter()
                                        .rev()
                                        .find_map(item_newest_ts)
                                        .map_or_else(|| "-".to_owned(), clock)
                                ));
                            }
                            let (mapped, statuses) = mapper.map_diff(&diff);
                            apply_diff(&mut items, diff);
                            if tx.send(mapped).is_err() {
                                return Ok(());
                            }
                            for (event_id, status) in statuses {
                                if tx.send(TimelineDiff::Status { event_id, status }).is_err() {
                                    return Ok(());
                                }
                            }
                        }
                    }
                    None => break,
                }
            }
        }
    }
    Ok(())
}

/// How many visible rows an opened chat should have before the initial
/// pagination loop stops. A tall window shows roughly 20–30 bubbles.
const INITIAL_VISIBLE_TARGET: usize = 40;
/// Events requested from `/messages` for the read-only tail check.
const TAIL_PROBE_EVENTS: u32 = 20;

/// `BEEPER_TIMELINE_TRACE=1` prints per-room timeline diagnostics: the event
/// cache's chunk/gap structure, the newest cached event against the newest
/// event on the server, every pagination call and every diff batch.
///
/// Read-only and privacy-preserving: timestamps, counts and hashed room ids
/// only — never message bodies, room names or user ids.
pub fn timeline_trace_on() -> bool {
    std::env::var_os("BEEPER_TIMELINE_TRACE").is_some()
}

pub fn timeline_trace(args: std::fmt::Arguments<'_>) {
    if timeline_trace_on() {
        eprintln!("[timeline] {args}");
    }
}

/// Short stable label for a room. Room ids of bridged DMs contain the remote
/// user id, so traces (and everything they are pasted into) use a hash.
fn room_label(room_id: &str) -> String {
    format!("{:08x}", (util::hash64(room_id) >> 32) as u32)
}

/// `HH:MM:SS` (UTC) for trace lines.
fn clock(ms: i64) -> String {
    let secs = ms.div_euclid(1000).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn item_newest_ts(item: &Arc<matrix_sdk_ui::timeline::TimelineItem>) -> Option<i64> {
    item.as_event()
        .map(|event| u64::from(event.timestamp().0) as i64)
}

fn diff_label(diff: &VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>) -> String {
    match diff {
        VectorDiff::Append { values } => format!("Append({})", values.len()),
        VectorDiff::PushFront { .. } => "PushFront".to_owned(),
        VectorDiff::PushBack { .. } => "PushBack".to_owned(),
        VectorDiff::Insert { index, .. } => format!("Insert({index})"),
        VectorDiff::Set { index, .. } => format!("Set({index})"),
        VectorDiff::Remove { index } => format!("Remove({index})"),
        VectorDiff::Truncate { length } => format!("Truncate({length})"),
        VectorDiff::Clear => {
            // What a limited `/sync` (new chunk + gap) looks like once it
            // reaches a live timeline: the cache drops everything older than the
            // new chunk, so the pane restarts from the cache's newest events.
            "Clear (event cache reset: limited sync / gap)".to_owned()
        }
        VectorDiff::PopFront => "PopFront".to_owned(),
        VectorDiff::PopBack => "PopBack".to_owned(),
        VectorDiff::Reset { values } => format!("Reset({})", values.len()),
    }
}

/// Build the room's live timeline and publish it for the scroll handler (and,
/// with `live-send`, for the outgoing-message path).
async fn open_timeline(
    room: &matrix_sdk::Room,
    shared: &Arc<Shared>,
    timeline_slot: &Arc<Mutex<Option<Arc<Timeline>>>>,
) -> Result<Arc<Timeline>> {
    // Classic `/sync` feeds every joined room, and the event cache is
    // subscribed by the inbox driver, so the live timeline receives updates
    // without a sliding-sync room subscription.
    timeline_trace(format_args!(
        "{}: building the timeline",
        room_label(room.room_id().as_str())
    ));
    let timeline = TimelineBuilder::new(room)
        .with_focus(matrix_sdk_ui::timeline::TimelineFocus::Live {
            hide_threaded_events: false,
        })
        // Track receipts/markers so delivery ticks and the "New messages"
        // divider can be rendered. Tracking is observation-only: this module
        // never calls the receipt-sending methods (see the read-only guard).
        .track_read_marker_and_receipts(TimelineReadReceiptTracking::AllEvents)
        .with_date_divider_mode(DateDividerMode::Daily)
        .event_filter(|event, rules| {
            if let matrix_sdk::ruma::events::AnySyncTimelineEvent::MessageLike(msg) = event
                && msg.event_type().to_string() == "com.beeper.message_send_status"
            {
                return true;
            }
            default_event_filter(event, rules)
        })
        .build()
        .await
        .context("building the room timeline")?;
    timeline_trace(format_args!(
        "{}: timeline built",
        room_label(room.room_id().as_str())
    ));
    let timeline = Arc::new(timeline);
    if let Ok(mut slot) = timeline_slot.lock() {
        *slot = Some(timeline.clone());
    }
    // The live-send path targets only the open room's timeline.
    #[cfg(not(feature = "live-send"))]
    let _ = shared;
    #[cfg(feature = "live-send")]
    {
        *shared.active.lock().unwrap() = Some(super::send::ActiveTimeline {
            room_id: room.room_id().to_string(),
            timeline: timeline.clone(),
        });
    }
    Ok(timeline)
}

/// matrix-sdk-ui starts a live timeline with only the events it can read from
/// the event cache. On a first open (classic sync, no sliding-sync room) that is
/// often empty, and a chat that is shorter than the viewport never fires a
/// scroll-to-top event, so nothing would ever request history and the pane stays
/// blank. Page backwards until roughly a screenful of *visible* rows exists
/// (state events, dividers and hidden content do not count) or the start of the
/// room is reached.
async fn fill_initial<S>(
    timeline: &Timeline,
    stream: &mut S,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    at_start: &AtomicBool,
    max_pages: usize,
) -> usize
where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>>>
        + Unpin,
{
    let mut pages = 0usize;
    while visible_rows(items) < INITIAL_VISIBLE_TARGET && pages < max_pages {
        let started = std::time::Instant::now();
        match timeline.paginate_backwards(30).await {
            Ok(hit_start) => {
                pages += 1;
                drain_one_batch(stream, items).await;
                timeline_trace(format_args!(
                    "paginate back #{pages}: hit_start={hit_start}, {:?}, {} items ({} visible)",
                    started.elapsed(),
                    items.len(),
                    visible_rows(items)
                ));
                if hit_start {
                    at_start.store(true, Ordering::SeqCst);
                    break;
                }
            }
            Err(e) => {
                tracing::warn!(%e, "initial back-pagination failed");
                break;
            }
        }
    }
    pages
}

/// Fill an empty room cache from the end of its history in one read-only
/// `/messages` round-trip, so the pane has its newest messages as soon as the
/// timeline is built instead of after matrix-sdk's 3 s "wait for a `prev_batch`"
/// timeout plus a pagination request.
async fn seed_history(client: &Client, room: &matrix_sdk::Room, label: &str) {
    let started = std::time::Instant::now();
    match beeper_lite_core::eventcache::seed_from_history(client, room).await {
        Ok(true) => timeline_trace(format_args!(
            "{label}: seeded the room's newest history in {:?}",
            started.elapsed()
        )),
        Ok(false) => {}
        Err(e) => timeline_trace(format_args!("{label}: could not seed history: {e}")),
    }
}

/// `(newest event timestamp in ms, event count)` the room's event cache holds in
/// memory, or `None` when the cache is empty.
async fn cache_tail(client: &Client, room_id: &matrix_sdk::ruma::RoomId) -> Option<(i64, usize)> {
    let (cache, _handle) = client.event_cache().room(room_id).await.ok()?;
    let events = cache.events().await.ok()?;
    let newest = events
        .iter()
        .filter_map(|event| event.timestamp_raw())
        .map(|ts| u64::from(ts.0) as i64)
        .max()?;
    Some((newest, events.len()))
}

/// Newest event timestamp in the room according to the server. One read-only
/// `/messages` page; no token is consumed and nothing is written.
async fn remote_tail(room: &matrix_sdk::Room) -> Option<i64> {
    let mut options = MessagesOptions::new(Direction::Backward);
    options.limit = UInt::from(TAIL_PROBE_EVENTS);
    let messages = match room.messages(options).await {
        Ok(messages) => messages,
        Err(e) => {
            // Offline or a server that refuses history: keep the cached tail.
            timeline_trace(format_args!("tail probe failed: {e}"));
            return None;
        }
    };
    messages
        .chunk
        .iter()
        .filter_map(|event| event.timestamp_raw())
        .map(|ts| u64::from(ts.0) as i64)
        .max()
}

/// Log the event cache's loaded chunks, including any gap the last sync left.
async fn trace_chunks(client: &Client, room_id: &matrix_sdk::ruma::RoomId, label: &str) {
    if !timeline_trace_on() {
        return;
    }
    let Ok((cache, _handle)) = client.event_cache().room(room_id).await else {
        return;
    };
    if let Ok(events) = cache.events().await {
        let (oldest, newest) = events
            .iter()
            .filter_map(|event| event.timestamp_raw())
            .map(|ts| u64::from(ts.0) as i64)
            .fold(
                (None, None),
                |(old, new): (Option<i64>, Option<i64>), ts| {
                    (
                        Some(old.map_or(ts, |o| o.min(ts))),
                        Some(new.map_or(ts, |n| n.max(ts))),
                    )
                },
            );
        timeline_trace(format_args!(
            "{label}: event cache {} events, {}..{}",
            events.len(),
            oldest.map_or_else(|| "-".to_owned(), clock),
            newest.map_or_else(|| "-".to_owned(), clock)
        ));
    }
    for line in cache.debug_string().await {
        timeline_trace(format_args!("{label}:   {}", chunk_summary(&line)));
    }
}

/// `chunk #0 (lazy previous = 2): events[$a, $b, …]` becomes
/// `chunk #0 (lazy previous = 2): events[2]`; gaps keep their (opaque) token.
fn chunk_summary(line: &str) -> String {
    let Some(start) = line.find("events[") else {
        return line.to_owned();
    };
    let rest = &line[start + "events[".len()..];
    let count = if rest.trim_end_matches(']').is_empty() {
        0
    } else {
        rest.matches(", ").count() + 1
    };
    format!("{}events[{count}]", &line[..start])
}

/// Wait for one batch of timeline diffs and apply it to the local mirror, so the
/// initial `Reset` contains the newly paginated events.
async fn drain_one_batch<S>(
    stream: &mut S,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
) where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>>>
        + Unpin,
{
    use futures_util::StreamExt;
    if let Ok(Some(diffs)) =
        tokio::time::timeout(std::time::Duration::from_secs(5), stream.next()).await
    {
        for diff in diffs {
            apply_diff(items, diff);
        }
    }
}

/// Wait (briefly) for the `Clear` that follows an event-cache wipe, so the
/// local mirror is empty before the repair re-paginates.
async fn drain_until_cleared<S>(
    stream: &mut S,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
) where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>>>
        + Unpin,
{
    use futures_util::StreamExt;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(750);
    while !items.is_empty() {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Ok(Some(diffs)) => {
                for diff in diffs {
                    apply_diff(items, diff);
                }
            }
            _ => break,
        }
    }
}

/// Keep applying batches until the stream has been quiet for 300 ms (or 3 s
/// have passed), so a snapshot taken afterwards includes everything the last
/// pagination produced.
async fn drain_quiet<S>(
    stream: &mut S,
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
) -> usize
where
    S: futures_util::Stream<Item = Vec<VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>>>
        + Unpin,
{
    use futures_util::StreamExt;
    let started = tokio::time::Instant::now();
    let mut batches = 0usize;
    while started.elapsed() < std::time::Duration::from_secs(3) {
        match tokio::time::timeout(std::time::Duration::from_millis(300), stream.next()).await {
            Ok(Some(diffs)) => {
                batches += 1;
                for diff in diffs {
                    apply_diff(items, diff);
                }
            }
            _ => break,
        }
    }
    batches
}

/// Apply one `VectorDiff` to the local mirror used for visibility counting.
fn apply_diff(
    items: &mut matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    diff: VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
) {
    match diff {
        VectorDiff::Append { values } => items.extend(values),
        VectorDiff::Clear => items.clear(),
        VectorDiff::PushFront { value } => items.insert(0, value),
        VectorDiff::PushBack { value } => items.push_back(value),
        VectorDiff::PopFront => {
            items.pop_front();
        }
        VectorDiff::PopBack => {
            items.pop_back();
        }
        VectorDiff::Insert { index, value } => items.insert(index, value),
        VectorDiff::Set { index, value } => {
            if index < items.len() {
                items.set(index, value);
            }
        }
        VectorDiff::Remove { index } => {
            if index < items.len() {
                items.remove(index);
            }
        }
        VectorDiff::Truncate { length } => items.truncate(length),
        VectorDiff::Reset { values } => *items = values,
    }
}

/// Does the mapper turn this item into visible content? Mirrors `Mapper::map_item`
/// (messages, stickers, redactions, UTDs, membership notices, dividers).
fn visible_item(item: &matrix_sdk_ui::timeline::TimelineItem) -> bool {
    use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineItemContent, VirtualTimelineItem};
    if item.as_virtual().is_some() {
        return matches!(
            item.as_virtual(),
            Some(
                VirtualTimelineItem::DateDivider(_)
                    | VirtualTimelineItem::ReadMarker
                    | VirtualTimelineItem::TimelineStart
            )
        );
    }
    let Some(event) = item.as_event() else {
        return false;
    };
    match event.content() {
        TimelineItemContent::MsgLike(msglike) => matches!(
            msglike.kind,
            MsgLikeKind::Message(_)
                | MsgLikeKind::Sticker(_)
                | MsgLikeKind::Redacted
                | MsgLikeKind::UnableToDecrypt(_)
        ),
        TimelineItemContent::MembershipChange(_) => true,
        _ => false,
    }
}

fn visible_rows(
    items: &matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
) -> usize {
    items.iter().filter(|item| visible_item(item)).count()
}

// ---------------------------------------------------------------------------
// Mapping
// ---------------------------------------------------------------------------

struct Mapped {
    row: RowData,
    status: Option<(String, SendStatus)>,
}

struct Mapper {
    shared: Arc<Shared>,
    me: String,
    network: Network,
    statuses: std::collections::HashMap<String, SendStatus>,
}

impl Mapper {
    fn new(shared: Arc<Shared>, me: String, network: Network) -> Self {
        Self {
            shared,
            me,
            network,
            statuses: std::collections::HashMap::new(),
        }
    }

    fn map_initial(
        &mut self,
        items: &matrix_sdk_ui::eyeball_im::Vector<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    ) -> Vec<RowData> {
        let mut rows: Vec<RowData> = Vec::with_capacity(items.len());
        for item in items {
            let mapped = self.map_item(item);
            if let Some((target, status)) = mapped.status.clone() {
                if let Some(row) = rows
                    .iter_mut()
                    .rev()
                    .find(|r| r.event_id.as_deref() == Some(target.as_str()))
                {
                    if let Some(msg) = &mut row.message {
                        msg.status = status;
                    }
                }
            }
            rows.push(mapped.row);
        }
        rows
    }

    fn map_diff(
        &mut self,
        diff: &VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
    ) -> (TimelineDiff, Vec<(String, SendStatus)>) {
        let mut statuses = Vec::new();
        let mut one = |item: &Arc<matrix_sdk_ui::timeline::TimelineItem>| {
            let mapped = self.map_item(item);
            if let Some(status) = mapped.status {
                // The hidden status row occupies a vector slot, and the status
                // update is forwarded separately so the visible row can change.
                statuses.push(status);
            }
            mapped.row
        };
        let out = match diff {
            VectorDiff::Append { values } => {
                TimelineDiff::Append(values.iter().map(&mut one).collect())
            }
            VectorDiff::Clear => TimelineDiff::Clear,
            VectorDiff::PushFront { value } => TimelineDiff::PushFront(one(value)),
            VectorDiff::PushBack { value } => TimelineDiff::PushBack(one(value)),
            VectorDiff::PopFront => TimelineDiff::PopFront,
            VectorDiff::PopBack => TimelineDiff::PopBack,
            VectorDiff::Insert { index, value } => TimelineDiff::Insert {
                index: *index,
                value: one(value),
            },
            VectorDiff::Set { index, value } => TimelineDiff::Set {
                index: *index,
                value: one(value),
            },
            VectorDiff::Remove { index } => TimelineDiff::Remove { index: *index },
            VectorDiff::Truncate { length } => TimelineDiff::Truncate { length: *length },
            VectorDiff::Reset { values } => {
                TimelineDiff::Reset(values.iter().map(&mut one).collect())
            }
        };
        (out, statuses)
    }

    fn map_item(&mut self, item: &matrix_sdk_ui::timeline::TimelineItem) -> Mapped {
        if let Some(virtual_item) = item.as_virtual() {
            return match virtual_item {
                VirtualTimelineItem::DateDivider(ts) => Mapped {
                    row: RowData {
                        kind: RowKind::Divider,
                        label: util::day_label(u64::from(ts.0) as i64 / 1000, util::now_secs()),
                        message: None,
                        event_id: None,
                        accent: false,
                    },
                    status: None,
                },
                VirtualTimelineItem::ReadMarker => Mapped {
                    row: RowData {
                        kind: RowKind::Divider,
                        label: "New messages".to_owned(),
                        message: None,
                        event_id: None,
                        accent: true,
                    },
                    status: None,
                },
                VirtualTimelineItem::TimelineStart => Mapped {
                    row: RowData {
                        kind: RowKind::Notice,
                        label: "Beginning of conversation".to_owned(),
                        message: None,
                        event_id: None,
                        accent: false,
                    },
                    status: None,
                },
            };
        }

        let Some(event) = item.as_event() else {
            return Mapped {
                row: RowData::hidden(),
                status: None,
            };
        };
        let event_id = event
            .event_id()
            .map(ToString::to_string)
            .or_else(|| event.transaction_id().map(ToString::to_string))
            .unwrap_or_else(|| item.unique_id().0.clone());
        let ts = u64::from(event.timestamp().0) as i64 / 1000;
        // `latest_json()` is the latest edit when the item has one, otherwise
        // the original event. Beeper bridges rely on this: a media attachment
        // that has not been fetched yet arrives as an `m.notice` placeholder
        // ("Waiting for attachment …") and is later **edited** into the real
        // `m.image`. Reading `original_json()` first therefore loses the media
        // URL entirely and the bubble can never load its image.
        let raw = event
            .latest_json()
            .or_else(|| event.original_json())
            .and_then(|raw| serde_json::to_value(raw).ok())
            .unwrap_or(Value::Null);
        let content_json = effective_content(&raw);

        // Beeper delivery reports are not chat items.
        if let Some((target, status)) = parse_send_status(&content_json) {
            self.statuses.insert(target.clone(), status);
            return Mapped {
                row: RowData::hidden(),
                status: Some((target, status)),
            };
        }

        let content = event.content();
        let is_me = event.is_own();
        let (profile_name, profile_avatar, has_fallback) = per_message_profile(&content_json);
        let sender = profile_name.unwrap_or_else(|| sender_name(event, &self.me));
        let sender_seed = util::hash64(&sender);
        let sender_avatar = profile_avatar.or_else(|| match event.sender_profile() {
            TimelineDetails::Ready(profile) => profile.avatar_url.as_ref().map(ToString::to_string),
            _ => None,
        });
        let receipts: Vec<String> = event
            .read_receipts()
            .keys()
            .map(ToString::to_string)
            .collect();
        let has_read = self.network.reads_receipts()
            && receipts.iter().any(|u| u.as_str() != self.me.as_str());

        let mapped = match content {
            TimelineItemContent::MsgLike(msglike) => match &msglike.kind {
                MsgLikeKind::Message(message) => {
                    let mut body = message.body().to_owned();
                    // The local echo is the only signal that ties a send to its
                    // transaction id; hand it to the retry registry before the
                    // body is decorated (emote prefix / profile fallback).
                    #[cfg(feature = "live-send")]
                    if event.is_local_echo()
                        && let Some(txn) = event.transaction_id()
                    {
                        self.shared
                            .outgoing
                            .lock()
                            .unwrap()
                            .echo_seen(txn.as_str(), message.body());
                    }
                    if has_fallback {
                        body = strip_profile_fallback(&body, &sender);
                    }
                    let (media, duration) = match message.msgtype() {
                        MessageType::Image(_) => (MediaKind::Image, None),
                        MessageType::Video(v) => (
                            MediaKind::Video,
                            v.info
                                .as_ref()
                                .and_then(|i| i.duration)
                                .map(|d| d.as_millis() as u64),
                        ),
                        MessageType::File(_) => (MediaKind::File, None),
                        MessageType::Audio(a) => {
                            let voice = content_json.get("org.matrix.msc3245.voice").is_some();
                            let _ = voice;
                            (
                                MediaKind::Voice,
                                a.info
                                    .as_ref()
                                    .and_then(|i| i.duration)
                                    .map(|d| d.as_millis() as u64),
                            )
                        }
                        MessageType::Emote(_) => {
                            body = format!("* {body}");
                            (MediaKind::None, None)
                        }
                        _ => (MediaKind::None, None),
                    };
                    let (media_id, media) = self.media_for(&event_id, &content_json, media);
                    if !matches!(media, MediaKind::None) {
                        crate::live::media_trace(format_args!(
                            "image-ish {event_id}: kind={media:?} media_id={} msgtype={:?} keys={:?}",
                            media_id.is_some(),
                            content_json.get("msgtype").and_then(Value::as_str),
                            content_json
                                .as_object()
                                .map(|o| o.keys().cloned().collect::<Vec<_>>())
                                .unwrap_or_default()
                        ));
                    }
                    let mut msg = MsgData::text(sender.clone(), body, ts, is_me);
                    msg.id = util::hash64(&event_id);
                    msg.event_id = Some(event_id.clone());
                    msg.sender_seed = sender_seed;
                    msg.edited = message.is_edited();
                    msg.media = media;
                    msg.media_id = media_id;
                    msg.media_duration_ms = duration;
                    msg.blurhash = media_blurhash(&content_json);
                    msg.media_aspect = media_aspect(&content_json);
                    msg.show_sender = !is_me;
                    msg.status = self.status_for_event(event, &event_id, is_me, has_read);
                    msg.reactions = reactions(&msglike.reactions, &self.me);
                    msg.reply_to = reply_ref(&msglike.in_reply_to);
                    msg.link_preview = link_preview(&content_json);
                    msg.avatar_url = sender_avatar.clone();
                    Mapped {
                        row: RowData {
                            kind: RowKind::Message,
                            label: String::new(),
                            event_id: Some(event_id.clone()),
                            message: Some(msg),
                            accent: false,
                        },
                        status: None,
                    }
                }
                MsgLikeKind::Sticker(_) => {
                    let (media_id, media) =
                        self.media_for(&event_id, &content_json, MediaKind::Sticker);
                    crate::live::media_trace(format_args!(
                        "sticker {event_id}: media_id={} keys={:?} msgtype={:?}",
                        media_id.is_some(),
                        content_json
                            .as_object()
                            .map(|o| o.keys().cloned().collect::<Vec<_>>())
                            .unwrap_or_default(),
                        content_json.get("msgtype").and_then(Value::as_str)
                    ));
                    let mut msg = MsgData::text(sender.clone(), String::new(), ts, is_me);
                    msg.id = util::hash64(&event_id);
                    msg.event_id = Some(event_id.clone());
                    msg.sender_seed = sender_seed;
                    msg.media = media;
                    msg.media_id = media_id;
                    msg.blurhash = media_blurhash(&content_json);
                    msg.media_aspect = media_aspect(&content_json);
                    msg.show_sender = !is_me;
                    msg.avatar_url = sender_avatar.clone();
                    msg.status = self.status_for_event(event, &event_id, is_me, has_read);
                    Mapped {
                        row: RowData {
                            kind: RowKind::Message,
                            label: String::new(),
                            event_id: Some(event_id),
                            message: Some(msg),
                            accent: false,
                        },
                        status: None,
                    }
                }
                MsgLikeKind::Redacted => Mapped {
                    row: RowData {
                        kind: RowKind::Notice,
                        label: "Message deleted".to_owned(),
                        message: None,
                        event_id: Some(event_id),
                        accent: false,
                    },
                    status: None,
                },
                MsgLikeKind::UnableToDecrypt(_) => {
                    let mut msg =
                        MsgData::text(sender.clone(), "Waiting for message keys", ts, is_me);
                    msg.id = util::hash64(&event_id);
                    msg.event_id = Some(event_id.clone());
                    msg.sender_seed = sender_seed;
                    msg.utd = true;
                    msg.avatar_url = sender_avatar.clone();
                    msg.status = self.status_for_event(event, &event_id, is_me, has_read);
                    Mapped {
                        row: RowData {
                            kind: RowKind::Message,
                            label: String::new(),
                            event_id: Some(event_id),
                            message: Some(msg),
                            accent: false,
                        },
                        status: None,
                    }
                }
                _ => Mapped {
                    row: RowData::hidden(),
                    status: None,
                },
            },
            TimelineItemContent::MembershipChange(change) => Mapped {
                row: RowData {
                    kind: RowKind::Notice,
                    label: membership_notice(change),
                    message: None,
                    event_id: Some(event_id),
                    accent: false,
                },
                status: None,
            },
            _ => Mapped {
                row: RowData::hidden(),
                status: None,
            },
        };
        mapped
    }

    fn media_for(
        &self,
        event_id: &str,
        content: &Value,
        kind: MediaKind,
    ) -> (Option<String>, MediaKind) {
        if matches!(kind, MediaKind::None | MediaKind::File) {
            return (None, kind);
        }
        let Some(spec) = media_spec(content, kind) else {
            crate::live::media_trace(format_args!(
                "no media spec for {event_id} ({kind:?}): keys={:?} url={} file_url={} body={:?}",
                content
                    .as_object()
                    .map(|o| o.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default(),
                content.get("url").is_some(),
                content.get("file").and_then(|f| f.get("url")).is_some(),
                content.get("msgtype").and_then(Value::as_str)
            ));
            return (None, kind);
        };
        crate::live::media_trace(format_args!(
            "registered media for {event_id} kind={kind:?}"
        ));
        let id = format!("{event_id}#media");
        self.shared.media.lock().unwrap().register(id.clone(), spec);
        (Some(id), kind)
    }

    fn status_for(&self, event_id: &str, is_me: bool, has_read: bool) -> SendStatus {
        if !is_me {
            return SendStatus::None;
        }
        if has_read {
            return SendStatus::Read;
        }
        self.statuses
            .get(event_id)
            .copied()
            .unwrap_or(SendStatus::Sent)
    }

    /// Tick for one event: local echoes report their send state directly
    /// ("sending" → "sent"/"failed"), remote echoes use Beeper's send status
    /// (`com.beeper.message_send_status`) and read receipts.
    fn status_for_event(
        &self,
        event: &matrix_sdk_ui::timeline::EventTimelineItem,
        event_id: &str,
        is_me: bool,
        has_read: bool,
    ) -> SendStatus {
        if !is_me {
            return SendStatus::None;
        }
        match event.send_state() {
            Some(EventSendState::NotSentYet { .. }) => SendStatus::Sending,
            Some(EventSendState::SendingFailed { .. }) => SendStatus::Failed,
            Some(EventSendState::Sent { .. }) | None => self.status_for(event_id, is_me, has_read),
        }
    }
}

fn sender_name(event: &matrix_sdk_ui::timeline::EventTimelineItem, me: &str) -> String {
    if event.is_own() {
        return "You".to_owned();
    }
    if let TimelineDetails::Ready(profile) = event.sender_profile()
        && let Some(name) = profile.display_name.as_deref()
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    let local = event.sender().localpart();
    let mut chars = local.chars();
    let base = match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Unknown".to_owned(),
    };
    let _ = me;
    base
}

fn strip_profile_fallback(body: &str, name: &str) -> String {
    let prefix = format!("{name}: ");
    body.strip_prefix(&prefix).unwrap_or(body).to_owned()
}

fn reactions(
    reactions: &matrix_sdk_ui::timeline::ReactionsByKeyBySender,
    me: &str,
) -> Vec<Reaction> {
    reactions
        .iter()
        .take(4)
        .map(|(emoji, senders)| Reaction {
            emoji: emoji.clone(),
            count: senders.len() as u32,
            mine: senders.keys().any(|u| u.as_str() == me),
        })
        .collect()
}

fn reply_ref(in_reply_to: &Option<matrix_sdk_ui::timeline::InReplyToDetails>) -> Option<ReplyRef> {
    let reply = in_reply_to.as_ref()?;
    match &reply.event {
        TimelineDetails::Ready(embedded) => Some(ReplyRef {
            sender: sender_from_profile(&embedded.sender_profile, &embedded.sender.to_string()),
            excerpt: excerpt_of(&embedded.content),
        }),
        _ => Some(ReplyRef {
            sender: String::new(),
            excerpt: "…".to_owned(),
        }),
    }
}

fn sender_from_profile(
    profile: &TimelineDetails<matrix_sdk_ui::timeline::Profile>,
    fallback: &str,
) -> String {
    if let TimelineDetails::Ready(profile) = profile
        && let Some(name) = profile.display_name.as_deref()
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    fallback.to_owned()
}

fn excerpt_of(content: &TimelineItemContent) -> String {
    let Some(msglike) = content.as_msglike() else {
        return "…".to_owned();
    };
    match &msglike.kind {
        MsgLikeKind::Message(message) => message.body().replace('\n', " "),
        MsgLikeKind::Redacted => "Message deleted".to_owned(),
        MsgLikeKind::UnableToDecrypt(_) => "Waiting for message keys".to_owned(),
        _ => "…".to_owned(),
    }
}

fn membership_notice(change: &RoomMembershipChange) -> String {
    let who = change
        .display_name()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| change.user_id().localpart().to_owned());
    match change.change() {
        Some(MembershipChange::Joined) | Some(MembershipChange::InvitationAccepted) => {
            format!("{who} joined the chat")
        }
        Some(MembershipChange::Left) => format!("{who} left the chat"),
        Some(MembershipChange::Invited) => format!("{who} was invited"),
        Some(MembershipChange::Kicked) | Some(MembershipChange::KickedAndBanned) => {
            format!("{who} was removed")
        }
        Some(MembershipChange::Banned) => format!("{who} was banned"),
        Some(MembershipChange::Knocked) => format!("{who} asked to join"),
        Some(MembershipChange::InvitationRejected)
        | Some(MembershipChange::InvitationRevoked)
        | Some(MembershipChange::KnockRetracted)
        | Some(MembershipChange::KnockDenied) => format!("{who}'s invite was withdrawn"),
        _ => format!("{who} updated their membership"),
    }
}

// ---------------------------------------------------------------------------
// Beeper content extensions
// ---------------------------------------------------------------------------

/// Parse `com.beeper.message_send_status` content.
pub fn parse_send_status(content: &Value) -> Option<(String, SendStatus)> {
    let target = content
        .get("m.relates_to")?
        .get("event_id")?
        .as_str()?
        .to_owned();
    let status = content.get("status")?.as_str()?;
    let mapped = match status {
        "SUCCESS" => {
            let delivered = content
                .get("delivered_to_users")
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty());
            if delivered {
                SendStatus::Delivered
            } else {
                SendStatus::Sent
            }
        }
        "PENDING" => SendStatus::Sending,
        "FAIL_RETRIABLE" | "FAIL_PERMANENT" => SendStatus::Failed,
        _ => SendStatus::Sent,
    };
    Some((target, mapped))
}

/// `(displayname, avatar_url, has_fallback)` from `com.beeper.per_message_profile`.
pub fn per_message_profile(content: &Value) -> (Option<String>, Option<String>, bool) {
    let Some(profile) = content.get("com.beeper.per_message_profile") else {
        return (None, None, false);
    };
    let name = profile
        .get("displayname")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .filter(|n| !n.trim().is_empty());
    let avatar = profile
        .get("avatar_url")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let has_fallback = profile
        .get("has_fallback")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    (name, avatar, has_fallback)
}

/// The first bundled link preview (bridges fetch these; the client must only
/// render them).
pub fn link_preview(content: &Value) -> Option<LinkPreview> {
    let previews = content.get("com.beeper.linkpreviews")?.as_array()?;
    let first = previews.first()?;
    let title = first
        .get("og:title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let description = first
        .get("og:description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let domain = first
        .get("og:site_name")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .or_else(|| {
            first
                .get("matched_url")
                .or_else(|| first.get("og:url"))
                .and_then(|v| v.as_str())
                .and_then(domain_of)
        })
        .unwrap_or_default();
    if title.is_empty() && description.is_empty() && domain.is_empty() {
        return None;
    }
    if let Some(image) = first
        .get("og:image")
        .or_else(|| first.get("og:image:url"))
        .and_then(Value::as_str)
    {
        crate::live::media_trace(format_args!(
            "link preview image scheme={}",
            image.split(':').next().unwrap_or("?")
        ));
    }
    let url = first
        .get("matched_url")
        .or_else(|| first.get("og:url"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    Some(LinkPreview {
        seed: util::hash64(&format!("{title}{domain}")),
        title,
        domain,
        description,
        has_image: first
            .get("og:image")
            .or_else(|| first.get("og:image:url"))
            .is_some(),
        url,
    })
}

fn domain_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.split('/').next().map(str::to_owned)
}

/// The Beeper-extension payload of a timeline item.
///
/// An edit event carries the effective content under `m.new_content`; bridges
/// use edits for late attachments, so every consumer of Beeper extensions
/// (media, blurhash, link previews, per-message profiles) must read that copy
/// rather than the edit wrapper's own `body`/`msgtype`.
fn effective_content(raw: &Value) -> Value {
    let content = raw.get("content").cloned().unwrap_or(Value::Null);
    content
        .get("m.new_content")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or(content)
}

fn media_spec(content: &Value, kind: MediaKind) -> Option<MediaSpec> {
    let url = content
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .or_else(|| {
            content
                .get("file")
                .and_then(|f| f.get("url"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })?;
    let encrypted = content.get("file").cloned().filter(|v| !v.is_null());
    let info = content.get("info");
    let w = info
        .and_then(|i| i.get("w"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as f32;
    let h = info
        .and_then(|i| i.get("h"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as f32;
    let aspect = if w > 0.0 && h > 0.0 { h / w } else { 0.75 };
    Some(MediaSpec {
        mxc: url,
        encrypted,
        avatar: false,
        aspect: aspect.clamp(0.2, 2.5),
        kind,
    })
}

fn media_blurhash(content: &Value) -> Option<String> {
    content
        .pointer("/info/blurhash")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

fn media_aspect(content: &Value) -> Option<f32> {
    let info = content.get("info")?;
    let w = info.get("w").and_then(|v| v.as_u64()).unwrap_or(0) as f32;
    let h = info.get("h").and_then(|v| v.as_u64()).unwrap_or(0) as f32;
    (w > 0.0 && h > 0.0).then(|| (h / w).clamp(0.2, 2.5))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn send_status_mapping() {
        let base = json!({
            "m.relates_to": {"rel_type": "m.reference", "event_id": "$evt"},
            "status": "SUCCESS",
            "delivered_to_users": ["@whatsapp_1:beeper.com"]
        });
        assert_eq!(
            parse_send_status(&base),
            Some(("$evt".to_owned(), SendStatus::Delivered))
        );

        let sent = json!({
            "m.relates_to": {"event_id": "$evt"},
            "status": "SUCCESS",
            "delivered_to_users": null
        });
        assert_eq!(
            parse_send_status(&sent),
            Some(("$evt".to_owned(), SendStatus::Sent))
        );

        let pending = json!({
            "m.relates_to": {"event_id": "$evt"},
            "status": "PENDING"
        });
        assert_eq!(
            parse_send_status(&pending),
            Some(("$evt".to_owned(), SendStatus::Sending))
        );

        let failed = json!({
            "m.relates_to": {"event_id": "$evt"},
            "status": "FAIL_PERMANENT",
            "message": "User is not on Telegram"
        });
        assert_eq!(
            parse_send_status(&failed),
            Some(("$evt".to_owned(), SendStatus::Failed))
        );
    }

    #[test]
    fn per_message_profile_and_fallback() {
        let content = json!({
            "body": "Deploy Bot: shipped v1.2",
            "com.beeper.per_message_profile": {
                "displayname": "Deploy Bot",
                "avatar_url": "mxc://beeper.com/abc",
                "has_fallback": true
            }
        });
        let (name, avatar, fallback) = per_message_profile(&content);
        assert_eq!(name.as_deref(), Some("Deploy Bot"));
        assert_eq!(avatar.as_deref(), Some("mxc://beeper.com/abc"));
        assert!(fallback);
        assert_eq!(
            strip_profile_fallback("Deploy Bot: shipped v1.2", "Deploy Bot"),
            "shipped v1.2"
        );
    }

    #[test]
    fn link_previews_use_bridge_metadata() {
        let content = json!({
            "com.beeper.linkpreviews": [{
                "matched_url": "https://example.com/a",
                "og:title": "A title",
                "og:description": "Some description",
                "og:site_name": "Example"
            }]
        });
        let preview = link_preview(&content).expect("preview");
        assert_eq!(preview.title, "A title");
        assert_eq!(preview.domain, "Example");
        assert_eq!(preview.description, "Some description");
    }

    #[test]
    fn media_specs_prefer_encrypted_file_and_keep_aspect() {
        let content = json!({
            "url": "mxc://beeper.com/plain",
            "info": {"w": 1200, "h": 600},
            "file": {"url": "mxc://beeper.com/enc", "key": {"kty": "oct"}}
        });
        let spec = media_spec(&content, MediaKind::Image).expect("spec");
        assert_eq!(spec.mxc, "mxc://beeper.com/plain");
        assert!(spec.encrypted.is_some());
        assert!((spec.aspect - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn media_is_always_reencoded_as_png() {
        // GDK on this host has no JPEG pixbuf loader, so small JPEGs must not be
        // passed through unchanged.
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30]))
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .expect("encode jpeg");
        let out = downscale_image(jpeg.into_inner(), 400, 400);
        assert_eq!(&out[..8], b"\x89PNG\r\n\x1a\n");
    }

    /// The decode path must handle every format Beeper bridges deliver:
    /// iMessage/WhatsApp send JPEG and HEIC, Signal and Google Messages send
    /// JPEG/PNG/WebP, and animated GIFs arrive as files. The texture handoff
    /// only understands PNG here, so all of them must decode and re-encode;
    /// an animated GIF keeps its first frame.
    #[test]
    fn downscale_decodes_jpeg_png_webp_and_gif() {
        use image::{ExtendedColorType, ImageFormat, Rgba, RgbaImage};

        let red = RgbaImage::from_pixel(96, 72, Rgba([220, 40, 40, 255]));

        // JPEG (lossy: only assert that it decodes and re-encodes).
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(red.clone())
            .to_rgb8()
            .write_to(&mut jpeg, ImageFormat::Jpeg)
            .expect("encode jpeg");

        // PNG.
        let mut png = std::io::Cursor::new(Vec::new());
        red.write_to(&mut png, ImageFormat::Png)
            .expect("encode png");

        // Lossless WebP.
        let mut webp = std::io::Cursor::new(Vec::new());
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
            .encode(red.as_raw(), 96, 72, ExtendedColorType::Rgba8)
            .expect("encode webp");

        // Two-frame GIF: green first, blue second. Only the first frame is used.
        let mut gif = std::io::Cursor::new(Vec::new());
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            encoder
                .set_repeat(image::codecs::gif::Repeat::Infinite)
                .unwrap();
            for color in [Rgba([0, 200, 0, 255]), Rgba([0, 0, 220, 255])] {
                let frame = image::Frame::from_parts(
                    RgbaImage::from_pixel(96, 72, color),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                );
                encoder.encode_frame(frame).expect("encode gif frame");
            }
        }

        for (name, bytes) in [
            ("jpeg", jpeg.into_inner()),
            ("png", png.into_inner()),
            ("webp", webp.into_inner()),
            ("gif", gif.into_inner()),
        ] {
            assert!(!bytes.is_empty(), "{name} encoder produced nothing");
            let out = downscale_image(bytes, 48, 36);
            assert_eq!(&out[..8], b"\x89PNG\r\n\x1a\n", "{name} output is not PNG");
            let decoded = image::load_from_memory(&out)
                .unwrap_or_else(|e| panic!("{name} output does not decode: {e}"))
                .to_rgba8();
            assert!(
                decoded.width() <= 48 && decoded.height() <= 36,
                "{name} output not downscaled: {}x{}",
                decoded.width(),
                decoded.height()
            );
            if name == "gif" {
                let first = decoded.get_pixel(0, 0);
                assert!(
                    first[1] > 150 && first[0] < 80,
                    "gif decoded the wrong frame: {first:?}"
                );
            }
        }
    }

    /// Beeper bridges send a placeholder `m.notice` first ("Waiting for
    /// attachment …") and then edit it into the real `m.image`, so the media
    /// URL exists only in the edit's `m.new_content`.
    #[test]
    fn edits_supply_the_effective_media_content() {
        let placeholder = json!({
            "type": "m.room.message",
            "content": {"msgtype": "m.notice", "body": "Waiting for attachment 4973"}
        });
        assert!(media_spec(&effective_content(&placeholder), MediaKind::Image).is_none());

        let edit = json!({
            "type": "m.room.message",
            "content": {
                "msgtype": "m.image",
                "body": "* 31da.jpg",
                "m.new_content": {
                    "msgtype": "m.image",
                    "body": "31da.jpg",
                    "file": {
                        "url": "mxc://local.beeper.com/abc",
                        "key": {"kty": "oct", "k": "a2V5", "alg": "A256CTR", "ext": true}
                    },
                    "info": {"w": 3024, "h": 4032, "blurhash": "LKO2?U%2Tw=w]~RBVZRi"}
                }
            }
        });
        let content = effective_content(&edit);
        let spec = media_spec(&content, MediaKind::Image).expect("edited media spec");
        assert_eq!(spec.mxc, "mxc://local.beeper.com/abc");
        assert!(spec.encrypted.is_some());
        assert!((spec.aspect - 4.0 / 3.0).abs() < 1e-6);
        assert_eq!(
            media_blurhash(&content).as_deref(),
            Some("LKO2?U%2Tw=w]~RBVZRi")
        );
        assert!(media_aspect(&content).is_some());
        // The edit wrapper's own body must not be used for media decisions.
        assert_eq!(content["body"], json!("31da.jpg"));
    }

    #[test]
    fn domains_are_extracted() {
        assert_eq!(
            domain_of("https://example.com/path?q=1").as_deref(),
            Some("example.com")
        );
    }

    /// A `Shared` without any UI or live-send state, for the end-to-end timeline
    /// test below.
    fn test_shared() -> Arc<Shared> {
        let (tx, _rx) = channel();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("test runtime");
        Arc::new(Shared {
            config: beeper_lite_core::Config {
                data_dir: std::env::temp_dir().join("beeper-lite-timeline-test"),
                domain: "example.org".to_owned(),
            },
            tx,
            rt,
            state: Mutex::new(super::super::LiveState::default()),
            media: Mutex::new(super::super::MediaRegistry::default()),
            inflight: Mutex::new(std::collections::HashSet::new()),
            caps: Mutex::new(std::collections::HashMap::new()),
            #[cfg(feature = "live-send")]
            active: Mutex::new(None),
            #[cfg(feature = "live-send")]
            outgoing: Mutex::new(super::super::send::Outgoing::default()),
        })
    }

    /// Opening a room whose event cache is empty (223 of 245 on the live
    /// account) must not wait matrix-sdk's 3 s `prev_batch` timeout before the
    /// first page. The open path seeds the pagination token from one history
    /// request, so the first `Reset` is one round-trip away.
    #[tokio::test]
    async fn empty_cache_room_opens_without_the_token_wait() {
        use matrix_sdk::ruma::{room_id, user_id};
        use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
        use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        server.mock_room_state_encryption().plain().mount().await;

        let room_id = room_id!("!empty-cache:example.org");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@contact:example.org"));
        // Known to the store, but from before the event cache was subscribed:
        // the room has no cached events at all.
        server
            .mock_sync()
            .ok(|response| {
                response.add_joined_room(
                    JoinedRoomBuilder::new(room_id).add_timeline_event(
                        factory
                            .text_msg("hello")
                            .server_ts(1_700_000_000_000u64)
                            .into_raw_sync(),
                    ),
                );
            })
            .mount()
            .await;
        client
            .sync_once(matrix_sdk::config::SyncSettings::default())
            .await
            .expect("plain sync");
        client.event_cache().subscribe().expect("subscribe");
        let room = client.get_room(room_id).expect("room");
        let (cache, _handle) = client.event_cache().room(room_id).await.expect("cache");
        assert!(cache.events().await.expect("events").is_empty());

        server
            .mock_room_messages()
            .ok(RoomMessagesResponseTemplate::default().events(vec![
                factory.text_msg("newest").server_ts(1_700_000_010_000u64),
            ]))
            .mount()
            .await;

        let shared = test_shared();
        let shared_keep = shared.clone();
        let (tx, rx) = channel();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let at_start = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<Arc<Timeline>>>> = Arc::new(Mutex::new(None));
        let started = std::time::Instant::now();
        let me = client.user_id().expect("user id").to_string();
        let task = tokio::spawn(run_timeline(
            shared,
            room,
            me,
            Network::WhatsApp,
            tx,
            cancel_rx,
            at_start,
            slot,
        ));

        // Rows reach the pane through the initial `Reset` and/or the diffs that
        // follow it; what matters is when the chat stops being empty.
        let mut rows = 0i64;
        let mut first_rows: Option<std::time::Duration> = None;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while first_rows.is_none() && std::time::Instant::now() < deadline {
            while let Ok(diff) = rx.try_recv() {
                match diff {
                    TimelineDiff::Reset(values) => rows = values.len() as i64,
                    TimelineDiff::Append(values) => rows += values.len() as i64,
                    TimelineDiff::PushBack(_) | TimelineDiff::PushFront(_) => rows += 1,
                    TimelineDiff::Insert { .. } => rows += 1,
                    TimelineDiff::Clear => rows = 0,
                    _ => {}
                }
                if rows > 0 {
                    first_rows = Some(started.elapsed());
                    break;
                }
            }
            if first_rows.is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        let elapsed = first_rows;

        drop(cancel_tx);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), task).await;
        let _ = tokio::task::spawn_blocking(move || drop(shared_keep)).await;

        let elapsed = elapsed.expect("the pane must get its first rows");
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "the first rows took {elapsed:?}; without the seeded token it waits 3 s"
        );
    }

    /// End-to-end reproduction of the live "newest messages are missing" bug.
    ///
    /// The event cache holds a conversation up to `$old3`; the server has two
    /// newer messages that never reached this store (a `/sync` batch consumed by
    /// another process that shares the session, or a sync that dropped this
    /// room's events). A live matrix-sdk-ui timeline is fed by the event cache
    /// and can only paginate *backwards*, so before the fix opening the room
    /// painted the stale tail (`$old3`) and never the new messages.
    ///
    /// The open path now checks the tail against the server (read-only
    /// `/messages`) and rebuilds from the newest page when it is behind.
    #[tokio::test]
    async fn stale_event_cache_tail_is_repaired_on_open() {
        use matrix_sdk::ruma::{OwnedEventId, room_id, user_id};
        use matrix_sdk::test_utils::mocks::{MatrixMockServer, RoomMessagesResponseTemplate};
        use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};

        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        server.mock_room_state_encryption().plain().mount().await;
        client
            .event_cache()
            .subscribe()
            .expect("subscribe the event cache");
        let me = client.user_id().expect("user id").to_string();

        let room_id = room_id!("!stale-tail:example.org");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@contact:example.org"));
        let id =
            |name: &str| OwnedEventId::try_from(format!("${name}:example.org")).expect("event id");
        let ts = |offset: u64| 1_700_000_000_000 + offset;

        // 1. What the store already has: three messages the event cache holds.
        let mut builder = JoinedRoomBuilder::new(room_id);
        for (i, name) in ["old0", "old1", "old2", "old3"].iter().enumerate() {
            builder = builder.add_timeline_event(
                factory
                    .text_msg(*name)
                    .event_id(&id(name))
                    .server_ts(ts(i as u64 * 1000))
                    .into_raw_sync(),
            );
        }
        let room = server.sync_room(&client, builder).await;

        // The event cache consumes sync responses on a task; wait for the tail.
        let mut cached = None;
        for _ in 0..200 {
            cached = cache_tail(&client, room_id).await;
            if cached.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let (cached_newest, cached_len) =
            cached.expect("the event cache should hold the synced events");
        assert_eq!(cached_len, 4);
        assert_eq!(cached_newest, ts(3000) as i64);

        // 2. The server has moved on: these two events never reached the cache.
        server
            .mock_room_messages()
            .ok(RoomMessagesResponseTemplate::default().events(vec![
                factory
                    .text_msg("new1")
                    .event_id(&id("new1"))
                    .server_ts(ts(5000)),
                factory
                    .text_msg("new0")
                    .event_id(&id("new0"))
                    .server_ts(ts(4000)),
                factory
                    .text_msg("old3")
                    .event_id(&id("old3"))
                    .server_ts(ts(3000)),
            ]))
            .mount()
            .await;

        // 3. Open the room exactly like the app does.
        let shared = test_shared();
        let (tx, rx) = channel();
        let (cancel_tx, cancel_rx) = oneshot::channel();
        let at_start = Arc::new(AtomicBool::new(false));
        let slot: Arc<Mutex<Option<Arc<Timeline>>>> = Arc::new(Mutex::new(None));
        // Keep a clone so the test's event-cache runtime is dropped from a
        // blocking thread (dropping a `Runtime` inside async panics).
        let shared_keep = shared.clone();
        let task = tokio::spawn(run_timeline(
            shared,
            room,
            me,
            Network::WhatsApp,
            tx,
            cancel_rx,
            at_start,
            slot,
        ));

        // `run_timeline` sends through a std channel; poll it without blocking
        // the test runtime (`recv()` would stall the executor it runs on).
        let mut resets: Vec<Vec<String>> = Vec::new();
        let mut repaired = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !repaired && std::time::Instant::now() < deadline {
            while let Ok(diff) = rx.try_recv() {
                if let TimelineDiff::Reset(rows) = diff {
                    let ids: Vec<String> =
                        rows.iter().filter_map(|row| row.event_id.clone()).collect();
                    repaired = ids.iter().any(|id| id == "$new1:example.org");
                    resets.push(ids);
                    if repaired {
                        break;
                    }
                }
            }
            if !repaired {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }

        drop(cancel_tx);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), task).await;
        let _ = tokio::task::spawn_blocking(move || drop(shared_keep)).await;
        assert!(
            repaired,
            "the repaired timeline must show the newest message"
        );

        // The first paint was the stale tail (the bug), the repair follows it.
        assert!(!resets[0].iter().any(|id| id == "$new1:example.org"));
        let repaired_ids = resets.last().expect("repaired reset");
        assert!(repaired_ids.iter().any(|id| id == "$new0:example.org"));
        assert!(repaired_ids.iter().any(|id| id == "$new1:example.org"));
        // Read-only: the tail probe and the repair only read room history.
        let requests = server.received_requests().await.expect("recorded requests");
        let room_writes: Vec<String> = requests
            .iter()
            .filter(|request| {
                request.url.path().contains("/rooms/") && request.method.as_str() != "GET"
            })
            .map(|request| format!("{} {}", request.method, request.url.path()))
            .collect();
        assert!(
            room_writes.is_empty(),
            "opening the chat must not write to any room: {room_writes:?}"
        );
        assert!(
            requests
                .iter()
                .any(|request| request.url.path().ends_with("/messages")),
            "the tail check must have read the room's history"
        );
    }
}
