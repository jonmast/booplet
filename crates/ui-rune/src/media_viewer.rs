//! The media viewer's state: lightbox, gallery, zoom/pan, save and video.
//!
//! One owner, like the rest of the app: the view is a pure function of
//! [`Viewer`] + [`AppState`], and every change arrives as a [`MediaMsg`]. The
//! current item's id is mirrored into `AppState::lightbox` (the field P2's
//! bubble and P7's Escape table already read) so there is still one visible
//! "is a lightbox open" answer, and the bubble keeps its `matched` slot.
//!
//! ## Textures
//!
//! Full-size pictures are *not* the timeline's textures: a bubble asks for a few
//! hundred points, the lightbox for [`VIEW_PX`]. The viewer owns
//! [`crate::media_cache::TextureCache`] (bounded by entries and bytes), requests
//! the blob at full size on open, and clears the cache on close so the memory a
//! photo session used goes back. The filmstrip has a second, smaller cache
//! ([`THUMB_BYTES`]) and reuses the timeline's bubble texture whenever it is
//! resident, so the strip paints real pictures rather than blurhash blobs. A HEIC
//! blob is decoded through [`crate::media_heic`] first, because Rune's decoder
//! cannot read HEVC.
//!
//! ## Video
//!
//! There is no decoder in this crate and the brief rules out GStreamer, so a
//! clip shows its poster frame, its length, a Save action and — when its bytes
//! are here — **Open in player**. That handoff is a seam
//! ([`crate::media_video::ExternalPlayer`]): the binary stages the clip in its
//! temp folder and runs `xdg-open`; tests install a recorder that never starts a
//! process. Where Rune has a media backend (macOS/Windows) the saved clip also
//! plays in place through `rune::Player`. See "Media" in `docs/architecture.md`
//! for the exact limits.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use booplet_ui_model::backend::MediaRequest;
use booplet_ui_model::model::{Media, MediaSpec, Msg};
use rune::{ImageCache, Pixels, Player, PlayerState};

use crate::app::{AppMsg, AppState};
use crate::keys::{LightboxKey, TimelineKey};
use crate::media_cache::TextureCache;
use crate::media_heic::{self, Still};
use crate::media_save;
#[cfg(not(feature = "live"))]
use crate::photos;

/// The size the viewer asks the backend for. 1280 px is sharp on a 2× display
/// without making one picture cost a quarter of the memory budget.
pub const VIEW_PX: u32 = 1280;
/// The largest blob the viewer keeps for Save. A 40 MB video is playable in place
/// but not copied into memory as well.
pub const MAX_BLOB_BYTES: usize = 40 * 1024 * 1024;
/// A filmstrip thumbnail's layout box and the gap between thumbs.
pub const FILM_THUMB_PT: f32 = 56.0;
pub const FILM_GAP_PT: f32 = 6.0;
/// The pixels a filmstrip thumbnail is fetched at: the box at 2×.
///
/// The strip first tries the timeline's bubble texture for the same blob (so a
/// picture already on screen is never fetched twice). Only a picture the
/// timeline has not loaded gets this small dedicated texture: a screenful of
/// 112 px thumbs costs well under a megabyte, where fetching each at the
/// bubble's 720 px would spend the viewer's whole byte budget on the strip.
pub const FILM_THUMB_PX: u32 = (FILM_THUMB_PT * 2.0) as u32;
/// Filmstrip textures the viewer may keep, and their decoded-byte budget. The
/// strip is one screen wide, so the count is generous; the byte cap is the one
/// that matters (48 thumbs of 112×280 would be ~6 MB).
pub const THUMB_ENTRIES: usize = 64;
pub const THUMB_BYTES: usize = 8 * 1024 * 1024;
/// Zoom limits. 1.0 is "fit"; below that the picture would float in its own box.
pub const MIN_ZOOM: f32 = 1.0;
pub const MAX_ZOOM: f32 = 8.0;

/// The range of gallery indices a filmstrip of `window_w` shows around `at`.
///
/// One function for the view and for the fetch: the strip must request exactly
/// the thumbnails it draws, and a narrow window shows a window of thumbs around
/// the current one instead of clipping the ends (seven thumbs at 400 pt do not
/// fit).
pub fn strip_range(total: usize, at: usize, window_w: f32) -> (usize, usize) {
    if total == 0 {
        return (0, 0);
    }
    let fits = (((window_w - 24.0) / (FILM_THUMB_PT + FILM_GAP_PT)).floor() as usize).max(1);
    // A trimmed strip spends one slot on its "+N" chip, so the row still fits.
    let slots = if total > fits {
        fits.saturating_sub(1).max(1)
    } else {
        fits
    };
    if total <= slots {
        return (0, total);
    }
    let half = slots / 2;
    let first = at.saturating_sub(half).min(total - slots);
    (first, first + slots)
}

#[derive(Clone, Debug)]
pub enum MediaMsg {
    /// Open the viewer on this message, with the conversation's media as its gallery.
    Open(String),
    Close,
    /// Next/previous in the gallery (wrapping, like Beeper's viewer).
    Step(i32),
    /// Jump to a filmstrip thumbnail by index.
    Thumb(usize),
    /// Multiply the zoom by `factor` (1.25 in, 1/1.25 out).
    Zoom(f32),
    /// Back to fit: zoom 1, no pan.
    Fit,
    /// A drag on the picture started: remember where the pan was.
    DragStart,
    /// The drag's total travel since the press, in points.
    Pan {
        dx: f32,
        dy: f32,
    },
    DragEnd,
    /// Write the current item to the Downloads folder.
    Save,
    /// Play/pause a voice note (the transport is `AppState::voice`).
    VoiceToggle(String),
    /// Seek a voice note; a seek on a paused note starts it there.
    VoiceSeek {
        id: String,
        fraction: f32,
    },
    /// Play/pause the saved clip in this window (macOS/Windows).
    VideoToggle,
    /// Seek the clip.
    VideoSeek(f32),
    /// Save the clip to the handoff folder and open it in the desktop's video
    /// player (Linux: `xdg-open` through `media_video::ExternalPlayer`).
    OpenExternal,
}

/// One picture in the viewer's gallery.
#[derive(Clone, Debug)]
pub struct Item {
    /// The message's id (the gallery's identity, and `matched`'s).
    pub id: String,
    pub kind: Media,
    /// Height / width, for the fit box before the bytes arrive.
    pub aspect: f32,
    /// The mock's procedural photo index, when the row carries one.
    pub photo: Option<usize>,
    pub spec: Option<MediaSpec>,
    pub duration_ms: Option<u64>,
    /// The message's text (a caption under the picture), never a filename.
    pub caption: String,
    pub sender: String,
}

impl Item {
    pub fn from_msg(msg: &Msg) -> Option<Item> {
        if msg.utd || msg.redacted {
            return None;
        }
        if !matches!(msg.media, Media::Image | Media::Video | Media::Sticker) {
            return None;
        }
        let duration_ms = msg.media_spec.as_ref().and_then(|spec| spec.duration_ms);
        // A mock photo's own pixels know their shape; `timeline_media::aspect_of`
        // reads `mock::PHOTO_RATIO`, which is width / height, so its box is the
        // bubble's (a photo bubbles crop to it). The full-size view boxes the
        // picture to the photo itself, so nothing is letterboxed in a wrong frame.
        let aspect = {
            #[cfg(not(feature = "live"))]
            {
                match msg.photo {
                    Some(index) => photos::aspect(index),
                    None => crate::timeline_media::aspect_of(msg),
                }
            }
            #[cfg(feature = "live")]
            {
                crate::timeline_media::aspect_of(msg)
            }
        };
        Some(Item {
            id: msg.id.clone(),
            kind: msg.media,
            aspect,
            photo: msg.photo,
            spec: msg.media_spec.clone(),
            duration_ms,
            caption: msg.body.trim().to_string(),
            sender: msg.sender.clone(),
        })
    }

    /// The gallery a conversation offers: every picture, clip and sticker in
    /// timeline order. A text-only chat has none.
    pub fn gallery(timeline: &[Msg]) -> Vec<Item> {
        timeline.iter().filter_map(Item::from_msg).collect()
    }

    pub fn is_video(&self) -> bool {
        self.kind == Media::Video
    }

    pub fn label(&self) -> &'static str {
        match self.kind {
            Media::Video => "Video",
            Media::Sticker => "Sticker",
            _ => "Photo",
        }
    }

    /// The viewer's texture key. Distinct from the bubble's (`view:` prefix and
    /// [`VIEW_PX`]) so opening a photo never re-uses a soft bubble texture.
    pub fn view_key(&self) -> Option<String> {
        self.spec
            .as_ref()
            .filter(|spec| !spec.mxc.is_empty())
            .map(|spec| format!("view:{}", spec.cache_key(VIEW_PX)))
    }

    /// The timeline's bubble texture key for this item, when it has a blob.
    /// The lightbox uses it as the first placeholder and the filmstrip reuses it
    /// so a picture already on screen is never fetched twice.
    pub fn bubble_key(&self) -> Option<String> {
        self.spec
            .as_ref()
            .filter(|spec| !spec.mxc.is_empty())
            .map(|spec| {
                spec.cache_key(crate::media_live::bubble_px(
                    0.0,
                    crate::media_live::REQUEST_SCALE,
                ))
            })
    }

    /// The filmstrip's own small texture key, used only when the timeline has
    /// not loaded the bubble texture.
    pub fn thumb_key(&self) -> Option<String> {
        self.spec
            .as_ref()
            .filter(|spec| !spec.mxc.is_empty())
            .map(|spec| format!("view:thumb:{}", spec.cache_key(FILM_THUMB_PX)))
    }

    /// The texture key of a mock photo's full-size copy: it is generated here, so
    /// there is no blob to fetch and the key names the message. A video carries a
    /// mock photo as its poster as well as a spec for the clip. Mock-only.
    #[cfg(not(feature = "live"))]
    pub fn mock_key(&self) -> Option<String> {
        self.photo
            .is_some()
            .then(|| format!("view:mock:{}", self.id))
    }

    /// Decoded bytes this item is expected to cost: the attachment's real
    /// dimensions when the event carried them, else the requested box.
    pub fn byte_size(&self) -> usize {
        if let Some(spec) = &self.spec
            && spec.width > 0
            && spec.height > 0
        {
            return crate::media_cache::estimate(spec.width, spec.height);
        }
        crate::media_cache::estimate(
            VIEW_PX,
            (VIEW_PX as f32 * self.aspect).round().max(1.0) as u32,
        )
    }

    /// Whether this item can be saved: a live blob, or a mock photo we can encode.
    pub fn has_bytes(&self) -> bool {
        self.photo.is_some() || self.spec.is_some()
    }
}

pub struct Viewer {
    pub items: Vec<Item>,
    /// The current item's index in `items`.
    pub at: usize,
    /// 1.0 = fit; the picture scales about its centre above that.
    pub zoom: f32,
    /// Pan in points, from the fit position. Clamped to the zoomed overflow by the view.
    pub pan: [f32; 2],
    /// The pan when the current drag started.
    grab: Option<[f32; 2]>,
    /// Full-size textures, bounded by entries *and* bytes.
    pub textures: TextureCache,
    /// Filmstrip textures at [`FILM_THUMB_PX`], for items whose bubble texture
    /// the timeline has not loaded. Bounded separately so a wide strip cannot
    /// push the current photo out of [`Viewer::textures`].
    pub thumbs: TextureCache,
    /// Filmstrip keys this viewer asked for and has not heard back about.
    thumb_want: HashSet<String>,
    /// Filmstrip keys that failed: do not ask again while the viewer is open.
    thumb_failed: HashSet<String>,
    /// The full-size key this viewer is waiting for.
    pub want: Option<String>,
    /// The current item's encoded blob, kept for Save (one item at a time).
    blob: Option<(String, Arc<[u8]>)>,
    /// What a HEIC still became, for the line under it.
    pub still: Option<Still>,
    /// The last saved file, shown in the panel and (for video) played.
    pub saved: Option<PathBuf>,
    /// The copy this viewer staged in the handoff folder, if any. One per media
    /// key: staging another item replaces (and removes) the previous one, so
    /// repeated presses do not accumulate clips in temp.
    staged: Option<PathBuf>,
    player: Option<(String, Player)>,
    decoder: Option<ImageCache>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self::new()
    }
}

impl Viewer {
    pub fn new() -> Viewer {
        Viewer {
            items: Vec::new(),
            at: 0,
            zoom: MIN_ZOOM,
            pan: [0.0, 0.0],
            grab: None,
            textures: TextureCache::default(),
            thumbs: TextureCache::new(THUMB_ENTRIES, THUMB_BYTES),
            thumb_want: HashSet::new(),
            thumb_failed: HashSet::new(),
            want: None,
            blob: None,
            still: None,
            saved: None,
            staged: None,
            player: None,
            decoder: None,
        }
    }

    /// Rune's image cache (built where the window's waker exists). Without one
    /// the viewer draws what it has — the mock's photos, or a placeholder — and a
    /// live blob is remembered for Save but not decoded.
    pub fn attach_waker(&mut self, waker: rune::Waker) {
        self.decoder = Some(ImageCache::new(waker));
    }

    pub fn is_open(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.at)
    }

    /// The picture to draw for the current item: the full-size texture (a decoded
    /// live blob, or the mock's generated hi-res photo), else nothing and the view
    /// falls back to the bubble's texture.
    pub fn pixels(&self) -> Option<&Pixels> {
        let item = self.current()?;
        if let Some(key) = item.view_key()
            && let Some(pixels) = self.textures.peek(&key)
        {
            return Some(pixels);
        }
        #[cfg(not(feature = "live"))]
        if let Some(key) = item.mock_key()
            && let Some(pixels) = self.textures.peek(&key)
        {
            return Some(pixels);
        }
        None
    }

    pub fn player(&self) -> Option<&Player> {
        let item = self.current()?;
        self.player
            .as_ref()
            .filter(|(id, _)| id == &item.id)
            .map(|(_, player)| player)
    }

    /// The filmstrip's small texture for `item`, when it has arrived.
    pub fn thumb_pixels(&self, item: &Item) -> Option<&Pixels> {
        self.thumbs.peek(&item.thumb_key()?)
    }

    /// A filmstrip fetch failed: stop asking for it this session.
    pub fn thumb_failed(&mut self, key: &str) {
        if key.starts_with("view:thumb:") {
            self.thumb_want.remove(key);
            self.thumb_failed.insert(key.to_owned());
        }
    }

    /// Filmstrip keys still in flight, so closing the viewer can cancel them.
    pub fn pending_thumbs(&self) -> Vec<String> {
        self.thumb_want.iter().cloned().collect()
    }

    /// Whether the saved clip can play here (`false` on a platform Rune has no
    /// backend for, which is every Linux build).
    pub fn player_ready(&self) -> bool {
        self.player()
            .is_some_and(|p| !matches!(p.state(), PlayerState::Failed(_)))
    }

    fn reset_view(&mut self) {
        self.zoom = MIN_ZOOM;
        self.pan = [0.0, 0.0];
        self.grab = None;
    }

    /// Everything that belongs to *one* item: dropped when the reader moves on.
    fn clear_item(&mut self) {
        self.want = None;
        self.blob = None;
        self.still = None;
        self.saved = None;
        self.player = None;
    }

    /// A blob arrived. False when it was not this viewer's (the timeline decodes
    /// its own bubbles).
    pub fn loaded(&mut self, key: &str, bytes: &[u8]) -> bool {
        if self.thumb_want.remove(key) {
            // A filmstrip texture: small, decoded into its own bounded cache.
            // The full-size path below must not claim it (the strip can be
            // waiting while the current picture is still on its way).
            let Some(decoder) = self.decoder.as_ref() else {
                return false;
            };
            let image = match media_heic::still(bytes) {
                Some(Still::Pixels {
                    width,
                    height,
                    rgba,
                }) => decoder.rgba(width, height, rgba),
                Some(_) => return false,
                None => decoder.load(bytes.to_vec()),
            };
            let size =
                crate::media_cache::estimate(FILM_THUMB_PX, (FILM_THUMB_PX as f32 * 2.5) as u32);
            self.thumbs
                .insert(key.to_owned(), image.pixels().clone(), size);
            return true;
        }
        if self.want.as_deref() != Some(key) {
            return false;
        }
        self.want = None;
        if bytes.len() <= MAX_BLOB_BYTES {
            self.blob = Some((key.to_string(), Arc::from(bytes)));
        }
        let decoded = match media_heic::still(bytes) {
            Some(Still::Pixels {
                width,
                height,
                rgba,
            }) => self
                .decoder
                .as_ref()
                .map(|decoder| decoder.rgba(width, height, rgba)),
            Some(other) => {
                self.still = Some(other);
                None
            }
            None => self
                .decoder
                .as_ref()
                .map(|decoder| decoder.load(bytes.to_vec())),
        };
        match decoded {
            Some(image) => {
                let bytes = self
                    .current()
                    .map(Item::byte_size)
                    .unwrap_or_else(|| crate::media_cache::estimate(VIEW_PX, VIEW_PX));
                self.textures
                    .insert(key.to_string(), image.pixels().clone(), bytes);
                true
            }
            None => false,
        }
    }

    /// Drop everything a closed viewer held: the textures (the memory story), the
    /// blob, the player. Called from `Close` and a chat switch.
    pub fn release(&mut self) {
        self.textures.clear();
        self.thumbs.clear();
        self.thumb_want.clear();
        self.thumb_failed.clear();
        self.items.clear();
        self.at = 0;
        self.reset_view();
        self.want = None;
        self.blob = None;
        self.still = None;
        self.saved = None;
        self.player = None;
    }

    /// Whether a full encoded blob is held for Save and the external handoff.
    pub fn has_blob(&self) -> bool {
        self.blob.is_some()
    }

    /// The encoded bytes and extension for the current item: a live blob
    /// verbatim, or a mock photo encoded as PNG.
    fn export_bytes(&self) -> Result<(Vec<u8>, &'static str), String> {
        let Some(item) = self.current() else {
            return Err("Nothing to save".into());
        };
        if let Some((_, blob)) = &self.blob {
            let ext = media_save::extension(item.spec.as_ref().and_then(|s| s.mimetype.as_deref()));
            return Ok((blob.to_vec(), ext));
        }
        #[cfg(not(feature = "live"))]
        if let Some(index) = item.photo {
            let (w, h, rgba) = photos::save_rgba(index);
            return media_save::encode_png(w, h, &rgba)
                .map(|png| (png, "png"))
                .map_err(|why| format!("Could not prepare the photo: {why}"));
        }
        let _ = item;
        Err("The bytes have not arrived yet".into())
    }

    /// Save the current item, returning the toast text.
    fn save(&mut self, dir: Option<PathBuf>) -> String {
        let Some(item) = self.current().cloned() else {
            return "Nothing to save".into();
        };
        let (bytes, ext) = match self.export_bytes() {
            Ok(export) => export,
            Err(why) => return why,
        };
        let Some(dir) = dir else {
            return "Saving is off in this build".into();
        };
        let kind = match item.kind {
            Media::Video => "clip",
            Media::Sticker => "sticker",
            _ => "photo",
        };
        let name = media_save::file_name(kind, &item.id, ext);
        match media_save::save(&dir, &name, &bytes) {
            Ok(path) => {
                let shown = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.clone());
                self.saved = Some(path.clone());
                if item.is_video() {
                    // A file Rune can open plays here; where it has no backend the
                    // panel says so and the saved file is still there.
                    self.player = Some((item.id.clone(), Player::file(path)));
                }
                format!("Saved {shown}")
            }
            Err(why) => format!("Could not save: {why}"),
        }
    }

    /// Write the current clip to `dir` for the external player. Unlike Save this
    /// is the app's private handoff folder, so the panel does not call the file
    /// "Saved" (the player may read it while it runs).
    pub fn handoff(&mut self, dir: Option<&std::path::Path>) -> Result<PathBuf, String> {
        let Some(item) = self.current().cloned() else {
            return Err("Nothing to open".into());
        };
        let Some(dir) = dir else {
            return Err("Opening clips is off in this build".into());
        };
        let (bytes, ext) = self.export_bytes()?;
        let name = media_save::file_name("clip", &item.id, ext);
        // One staged file per media key: write over the same name instead of
        // asking `save` for a `-1`, `-2` copy, and drop the previous clip's copy
        // so a session cannot fill temp with every clip it opened.
        let path = media_save::stage(dir, &name, &bytes)
            .map_err(|why| format!("Could not prepare the clip: {why}"))?;
        if let Some(previous) = self.staged.replace(path.clone())
            && previous != path
        {
            let _ = std::fs::remove_file(previous);
        }
        Ok(path)
    }
}

/// Show the current item and set the viewer up for it: fit zoom, no pan, the
/// full-size blob requested, the lightbox's id in sync, and keyboard focus on the
/// overlay (its arrows and Escape are element-handler keys).
fn begin(s: &mut AppState, tx: &mut rune::Tx) {
    s.viewer.clear_item();
    s.viewer.reset_view();
    s.lightbox = s.viewer.current().map(|item| item.id.clone());
    let Some(item) = s.viewer.current().cloned() else {
        return;
    };
    #[cfg(not(feature = "live"))]
    if let Some(index) = item.photo {
        // A mock photo has no blob: generate its full-size copy and put it in the
        // same bounded cache, so opening and closing a viewer accounts for it.
        let pixels = photos::detail(index);
        if let Some(key) = item.mock_key() {
            let (w, h) = pixels.size();
            let bytes = crate::media_cache::estimate(w, h);
            s.viewer.textures.insert(key, pixels, bytes);
        }
    }
    if let Some(spec) = &item.spec {
        let key = format!("view:{}", spec.cache_key(VIEW_PX));
        if !s.viewer.textures.contains(&key) && !spec.mxc.is_empty() {
            let backend = std::rc::Rc::clone(&s.backend);
            backend.request_media(MediaRequest {
                key: key.clone(),
                spec: spec.clone(),
                px: VIEW_PX,
            });
            s.viewer.want = Some(key);
        }
    }
    request_thumbs(s);
    tx.focus(LightboxKey::raw().as_str(), false);
    tx.animated();
}

/// Ask for the filmstrip's thumbnails: the ones the strip draws around the
/// current item, at [`FILM_THUMB_PX`].
///
/// The timeline's bubble texture is reused when it is resident, so a picture the
/// reader has already seen in the conversation costs no second fetch. Only the
/// ones the timeline has not loaded get the small strip texture, which is why a
/// full strip is a few hundred kB rather than a second screenful of 720 px
/// decodes.
fn request_thumbs(s: &mut AppState) {
    let total = s.viewer.items.len();
    if total == 0 {
        return;
    }
    let window_w = if s.width > 0.0 { s.width } else { 1000.0 };
    let (first, last) = strip_range(total, s.viewer.at, window_w);
    let wants: Vec<(String, MediaSpec)> = (first..last)
        .filter_map(|index| s.viewer.items.get(index))
        .filter_map(|item| {
            // A mock photo already has pixels; there is nothing to fetch.
            if item.photo.is_some() {
                return None;
            }
            let spec = item
                .spec
                .as_ref()
                .filter(|spec| !spec.mxc.is_empty())?
                .clone();
            if item
                .bubble_key()
                .is_some_and(|key| s.media_pixels(&key).is_some())
            {
                return None;
            }
            let key = item.thumb_key()?;
            if s.viewer.thumbs.contains(&key) || s.viewer.thumb_failed.contains(&key) {
                return None;
            }
            Some((key, spec))
        })
        .collect();
    let mut asks = Vec::new();
    for (key, spec) in wants {
        if s.viewer.thumb_want.insert(key.clone()) {
            asks.push((key, spec));
        }
    }
    let backend = std::rc::Rc::clone(&s.backend);
    for (key, spec) in asks {
        backend.request_media(MediaRequest {
            key,
            spec,
            px: FILM_THUMB_PX,
        });
    }
}

/// The ceiling for one voice note's bytes. Matrix voice notes are a few MB;
/// a bridged attachment claiming to be a note but 100 MB is refused rather than
/// downloaded into the UI process.
pub const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;

fn timeline_msg<'a>(timeline: &'a [Msg], id: &str) -> Option<&'a Msg> {
    timeline.iter().find(|msg| msg.id == id)
}

/// The bridge's own duration for a note, when it sent one.
fn spec_duration(s: &AppState, id: &str) -> Option<u64> {
    timeline_msg(&s.timeline, id)
        .and_then(|msg| msg.media_spec.as_ref())
        .and_then(|spec| spec.duration_ms)
}

/// The transport's length: the bridge's number, else the decoded clip's, else
/// the old twelve-second placeholder (a mock row with no decoded bytes).
fn voice_duration(s: &AppState, id: &str, fallback: u64) -> u64 {
    spec_duration(s, id)
        .or_else(|| s.audio.duration_ms(id))
        .unwrap_or(fallback)
}

/// A live note's bytes arrived (and decoded): start the transport with the
/// sound, not before it. `id` is the message the pending fetch belonged to.
pub fn voice_loaded(s: &mut AppState, id: &str, tx: &mut rune::Tx) {
    match s.audio.finish(id) {
        Ok(decoded) => {
            let duration = spec_duration(s, id).unwrap_or(decoded);
            s.voice.begin(id, duration);
            if let Err(why) = s.audio.start(id, 0) {
                s.toast(why);
            }
            tx.animated();
        }
        Err(why) => s.toast(why),
    }
}

/// Apply one viewer message. The single entry point `AppMsg::Media` calls, so
/// every lightbox gesture is greppable and unit-testable.
pub fn apply(s: &mut AppState, msg: MediaMsg, tx: &mut rune::Tx) {
    match msg {
        MediaMsg::Open(id) => {
            // The info panel's grid can name a row below the loaded timeline
            // (booplet-rb8): its gallery is the walk's rows plus the timeline,
            // so opening an old tile shows that picture and stepping visits the
            // whole chat. With the panel closed this is just the timeline.
            let gallery = s.info_media_gallery();
            let items = Item::gallery(&gallery);
            if items.is_empty() {
                s.toast("No photos in this conversation".into());
                return;
            }
            // The info grid can name a row the gallery skipped (an
            // undecryptable attachment, or a redacted one): opening item 0
            // instead would show a different photo than the one pressed.
            let Some(at) = items.iter().position(|item| item.id == id) else {
                s.toast("That attachment is not available yet".into());
                return;
            };
            s.viewer.items = items;
            s.viewer.at = at;
            begin(s, tx);
        }
        MediaMsg::Close => close(s, tx),
        MediaMsg::Step(step) => {
            let n = s.viewer.items.len();
            if n < 2 {
                return;
            }
            let next = (s.viewer.at as i32 + step).rem_euclid(n as i32) as usize;
            show_at(s, next, tx);
        }
        MediaMsg::Thumb(index) => show_at(s, index, tx),
        MediaMsg::Zoom(factor) => {
            let next = (s.viewer.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            if (next - s.viewer.zoom).abs() < f32::EPSILON {
                return;
            }
            s.viewer.zoom = next;
            if next <= MIN_ZOOM + 0.001 {
                s.viewer.pan = [0.0, 0.0];
            }
            tx.animated();
        }
        MediaMsg::Fit => {
            s.viewer.zoom = MIN_ZOOM;
            s.viewer.pan = [0.0, 0.0];
            tx.animated();
        }
        MediaMsg::DragStart => {
            s.viewer.grab = Some(s.viewer.pan);
        }
        MediaMsg::Pan { dx, dy } => {
            let Some(start) = s.viewer.grab else {
                return;
            };
            // Pan only means something zoomed in; at fit the picture fills its box.
            if s.viewer.zoom <= MIN_ZOOM + 0.001 {
                return;
            }
            s.viewer.pan = [start[0] + dx, start[1] + dy];
            tx.animated();
        }
        MediaMsg::DragEnd => s.viewer.grab = None,
        MediaMsg::Save => {
            let dir = s.media_save_dir.clone();
            let text = s.viewer.save(dir);
            s.toast(text);
            tx.animated();
        }
        MediaMsg::VoiceToggle(id) => {
            let duration = voice_duration(s, &id, 12_000);
            if s.audio.has_clip(&id) {
                s.voice.toggle(&id, duration);
                let position = s.voice.position_ms(s.clock()).max(0.0) as u64;
                if s.voice.is_playing() {
                    if let Err(why) = s.audio.start(&id, position) {
                        s.toast(why);
                    }
                } else {
                    s.audio.pause();
                }
                tx.animated();
                return;
            }
            if s.backend.is_live() {
                // Ask for the bytes once; the transport starts when they arrive
                // (`MediaLoaded` -> `audio.loaded`).
                let Some(spec) = timeline_msg(&s.timeline, &id).and_then(|m| m.media_spec.clone())
                else {
                    s.toast("This voice note has no file".into());
                    return;
                };
                if spec.size.is_some_and(|bytes| bytes > MAX_AUDIO_BYTES) {
                    s.toast("That voice note is too large to play here".into());
                    return;
                }
                if let Some(key) = s.audio.want(&id, &spec) {
                    let backend = std::rc::Rc::clone(&s.backend);
                    backend.request_media(MediaRequest { key, spec, px: 0 });
                }
                tx.animated();
                return;
            }
            // Mock rows carry no bytes; the mock's note is the embedded fixture.
            #[cfg(not(feature = "live"))]
            {
                match s.audio.load_mock(&id) {
                    Ok(decoded) => {
                        let duration = spec_duration(s, &id).unwrap_or(decoded);
                        s.voice.toggle(&id, duration);
                        if s.voice.is_playing()
                            && let Err(why) = s.audio.start(&id, 0)
                        {
                            s.toast(why);
                        }
                    }
                    Err(why) => s.toast(why),
                }
                tx.animated();
            }
        }
        MediaMsg::VoiceSeek { id, fraction } => {
            if !s.voice.is_current(&id) {
                s.update(AppMsg::Media(MediaMsg::VoiceToggle(id.clone())), tx);
                // A live note has no transport until its bytes arrive; there is
                // nothing to seek yet. The mock starts it synchronously.
                if !s.voice.is_current(&id) {
                    return;
                }
            }
            // A press or a key on the waveform plays from that point, as
            // Beeper's does; a drag keeps seeking without restarting.
            if !s.voice.is_playing() {
                s.update(AppMsg::Media(MediaMsg::VoiceToggle(id)), tx);
            }
            s.voice.seek(fraction);
            s.audio.seek(s.voice.position_ms(s.clock()).max(0.0) as u64);
            tx.animated();
        }
        MediaMsg::VideoToggle => {
            if let Some(player) = s.viewer.player().cloned() {
                if player.is_playing() {
                    player.pause();
                } else {
                    player.play();
                }
                tx.animated();
            }
        }
        MediaMsg::VideoSeek(fraction) => {
            if let Some(player) = s.viewer.player().cloned()
                && let Some(duration) = player.duration()
            {
                player.seek(f64::from(fraction.clamp(0.0, 1.0)) * duration);
                tx.animated();
            }
        }
        MediaMsg::OpenExternal => {
            let path = match s.viewer.saved.clone() {
                Some(path) => path,
                None => {
                    let dir = s.media_handoff_dir.clone();
                    match s.viewer.handoff(dir.as_deref()) {
                        Ok(path) => path,
                        Err(why) => {
                            s.toast(why);
                            return;
                        }
                    }
                }
            };
            let shown = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "the clip".into());
            match s.external.open(&path) {
                Ok(()) => s.toast(format!("Opening {shown} in your video player")),
                Err(why) => s.toast(why),
            }
            tx.animated();
        }
    }
}

fn show_at(s: &mut AppState, index: usize, tx: &mut rune::Tx) {
    if index >= s.viewer.items.len() || index == s.viewer.at {
        return;
    }
    s.viewer.at = index;
    begin(s, tx);
}

/// Close the lightbox: release its textures, stop a clip, and give the keyboard
/// back to the conversation.
pub fn close(s: &mut AppState, tx: &mut rune::Tx) {
    if let Some(key) = s.viewer.want.take() {
        let backend = std::rc::Rc::clone(&s.backend);
        backend.cancel_media(&key);
    }
    // The strip's small textures are this session's too: cancel the fetches and
    // release the cache with the full-size ones.
    let pending = s.viewer.pending_thumbs();
    if !pending.is_empty() {
        let backend = std::rc::Rc::clone(&s.backend);
        for key in pending {
            backend.cancel_media(&key);
        }
    }
    let was_open = s.lightbox.is_some() || !s.viewer.items.is_empty();
    if let Some(dead) = s.viewer.player.take() {
        dead.1.pause();
    }
    s.viewer.release();
    s.lightbox = None;
    if was_open {
        tx.focus(TimelineKey::new(&s.selected).as_str(), false);
        tx.animated();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use booplet_ui_model::model::Tick;

    fn image(id: &str, at: i64) -> Msg {
        let mut msg = Msg::new(id, "Maya", "", false, at);
        msg.media = Media::Image;
        msg.photo = Some(0);
        msg.tick = Tick::Read;
        msg
    }

    #[test]
    fn the_gallery_is_the_conversations_media_in_order() {
        let mut timeline = vec![
            Msg::new("t1", "Maya", "hello", false, 1),
            image("m1", 2),
            {
                let mut utd = image("m2", 3);
                utd.utd = true;
                utd
            },
            image("m3", 4),
        ];
        let mut file = Msg::new("f1", "Maya", "a.pdf", false, 5);
        file.media = Media::File;
        timeline.push(file);
        let gallery = Item::gallery(&timeline);
        let ids: Vec<&str> = gallery.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["m1", "m3"],
            "text, undecryptable and files are out"
        );
    }

    #[test]
    fn a_view_key_is_not_a_bubble_key() {
        let mut msg = image("m1", 1);
        let mut spec = MediaSpec::avatar("mxc://beeper.com/x");
        spec.avatar = false;
        msg.media_spec = Some(spec);
        let item = Item::from_msg(&msg).expect("an image item");
        let key = item.view_key().expect("a live key");
        assert!(key.starts_with("view:media:mxc://beeper.com/x:"), "{key}");
        assert!(key.ends_with(&VIEW_PX.to_string()));
    }

    #[test]
    fn a_mock_photo_has_bytes_a_live_row_without_bytes_has_none() {
        let mock = Item::from_msg(&image("m1", 1)).expect("item");
        assert!(mock.has_bytes(), "a procedural photo can be encoded");
        let mut live = image("m2", 2);
        live.photo = None;
        live.media_spec = Some(MediaSpec::avatar("mxc://beeper.com/y"));
        let live = Item::from_msg(&live).expect("item");
        assert!(live.has_bytes(), "a spec is a fetchable blob");
        assert!(live.view_key().is_some());
    }
}
