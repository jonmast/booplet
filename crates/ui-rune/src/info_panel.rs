//! Chat info (package P11): the panel's state, its breakpoint and the lists it
//! shows.
//!
//! The GTK app put this in an `AdwOverlaySplitView` with a 286–330 pt sidebar:
//! docked beside the conversation on a desktop window, an overlay sheet on a
//! narrow one. The port keeps the same idea and makes the breakpoint explicit
//! rather than emergent:
//!
//! * `INFO_WIDE_AT = WIDE_AT + INFO_W` — the same rule as the shell's own
//!   breakpoint (the sum of the minimums, the 8fcbd17 lesson), so docking never
//!   squeezes the chat below `CHAT_MIN`.
//! * Wide: the surface is a 300 pt column at the window's trailing edge and the
//!   shell leaves exactly that much room beside the conversation ([`dock`]).
//! * Narrow: the same element, at `(0, 0, w, h)` — a full-screen sheet.
//!
//! Because it is **one element in one parent** in both modes, resizing across
//! the breakpoint is a rect change on a mounted element, not a swap between two
//! surfaces: Rune springs the panel out into the sheet (and back) on its layout
//! spring. `tests/info.rs` resizes across `INFO_WIDE_AT` and asserts there is no
//! single-frame jump in the panel's leading edge.
//!
//! Everything in the panel is a local, read-only view of `AppState` except the
//! actions, which go through the existing `AppMsg::{Mute, Pin, Archive, Leave}` —
//! the same messages the inbox row's actions use, so the write gate (a toast on
//! a read-only live build) cannot drift between the two surfaces.
//!
//! ## The whole chat, not the loaded page (booplet-rb8)
//!
//! The participants list is the backend's member store — the one the composer's
//! `@` picker already fills (booplet-ifp) — so it lists every joined member with
//! their avatar, not the five names classic sync happened to lazy-load. A long
//! roster is a Rune virtual list inside the panel's own scroll: only the rows on
//! screen are built.
//!
//! Shared media is a bounded, resumable walk over the room's decrypted history
//! ([`booplet_ui_model::media_history`]). Opening the panel collects one batch
//! of grid media; the grid shows the loaded timeline's pictures at once and the
//! older rows as their batches arrive, with a "Load more" row that resumes from
//! the `/messages` cursor. Nothing blocks the frame: a live pass runs on the
//! backend's own task, and the mock is pumped one page per frame.

use std::collections::HashSet;

use booplet_ui_model::media_history::{self, Walk};
use booplet_ui_model::model::{Chat, Media, Member, Msg};
use rune::Tx;

use crate::app::{AppMsg, AppState, WIDE_AT};
use crate::search_state::SearchMsg;

pub use booplet_ui_model::media_history::is_grid_media;

/// The docked width. GTK asked the split view for 286–330; 300 is the middle of
/// that range and still leaves a 380 pt chat at `INFO_WIDE_AT`.
pub const INFO_W: f32 = 300.0;
/// The docked form needs the shell's breakpoint *plus* the panel's own width, so
/// the conversation keeps its `CHAT_MIN`. Below this the panel is a sheet.
pub const INFO_WIDE_AT: f32 = WIDE_AT + INFO_W;

/// Whether the panel docks beside the chat (rather than covering the window).
pub fn docked(w: f32) -> bool {
    w >= INFO_WIDE_AT
}

/// Where the conversation column starts: 0 in the compact layout, or after the
/// sidebar and its 1 pt rule when the shell is wide. Both of P11's floating
/// surfaces (the find bar and the info toggle) hang inside the conversation, so
/// they need the same origin. (The Rune port has no icon rail; GTK added 48 pt
/// here.)
pub fn chat_left(wide: bool) -> f32 {
    if wide {
        crate::app::SIDEBAR_W + 1.0
    } else {
        0.0
    }
}

/// The chat header's height, from `view/timeline.rs` (62 wide, 58 compact). The
/// find bar and the info toggle hang just under it.
pub fn header_h(wide: bool) -> f32 {
    if wide { 62.0 } else { 58.0 }
}

/// The conversation's width for `w`, once the sidebar and a docked info panel
/// are out of the way.
pub fn chat_width(w: f32, wide: bool, info_open: bool) -> f32 {
    (w - chat_left(wide) - dock(w, info_open)).max(240.0)
}

/// What the shell reserves beside the conversation: the panel plus its 1 pt
/// leading rule. Zero while the panel is closed or a sheet.
pub fn dock(w: f32, open: bool) -> f32 {
    if open && docked(w) { INFO_W + 1.0 } else { 0.0 }
}

/// The window width the panel itself is drawn for. `poll` publishes the root's
/// drawn width one frame after a resize ([`AppState::width`]); using that here
/// keeps the resize frame (which Rune lays out instantly) on the old geometry and
/// puts the dock↔sheet change on the next commit, where the panel's `REFLOW`
/// layout spring carries it. Before the first drawn frame there is nothing to
/// defer to, so the immediate viewport is the right answer.
pub fn frame_width(s: &AppState, w: f32) -> f32 {
    if s.frame_known && s.width > 0.0 {
        s.width
    } else {
        w
    }
}

/// How many shared-media tiles the timeline-only helper keeps. The panel itself
/// shows everything the walk has collected; this cap belongs to [`media`], the
/// loaded-page fallback the unit tests and the first paint use.
pub const MEDIA_SHOWN: usize = 18;
/// The participant row height, in points. The virtual list estimates rows at
/// this size, so the scrollbar is honest before a row is measured.
pub const PERSON_H: f32 = 34.0;
/// Above this many participants the panel switches to a virtual list: below it,
/// building every row is cheaper than the windowing bookkeeping.
pub const PEOPLE_PLAIN_MAX: usize = 12;
/// The member avatar's size in the panel, in points.
pub const INFO_AVATAR_PT: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoMsg {
    /// The header's info button and the panel's close button.
    Toggle,
    Close,
    /// The shared-media grid's "Load more" row: one more bounded pass over the
    /// room's history, from the last batch's cursor.
    MediaMore,
}

/// Open/close the surface. Opening closes the find bar: both are panels over the
/// conversation, and leaving the find field focused under a full-screen sheet
/// would route typing to a field nobody can see.
pub fn apply(s: &mut AppState, msg: InfoMsg, tx: &mut Tx) {
    match msg {
        InfoMsg::Toggle => {
            if s.info_open {
                s.info_close();
                return;
            }
            if s.search.find {
                s.update(AppMsg::Search(SearchMsg::Close), tx);
            }
            s.info_open = true;
            s.info_open_media();
        }
        InfoMsg::Close => s.info_close(),
        InfoMsg::MediaMore => s.info_media_more(),
    }
}

/// The participants section.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct People {
    pub members: Vec<Member>,
    /// Group members the list does not name (`+ N other members`), from the
    /// chat's own member count. A full roster has none; DMs never do.
    pub more: u32,
}

impl People {
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
}

/// Who is in the chat, from the backend's member store.
///
/// The store is the one the composer's `@` picker fills ([`Backend::members`]),
/// and it lists every joined member (this account included). A build whose
/// backend has not answered yet falls back to the row's own names, which is what
/// the panel always had: `Chat::member_names` (the mock's fixtures, the live
/// mapper's few lazy-loaded names) plus the folded count.
pub fn people(chat: &Chat, members: &[Member]) -> People {
    if !members.is_empty() {
        let more = chat.members.saturating_sub(members.len() as u32);
        return People {
            members: members.to_vec(),
            more,
        };
    }
    if chat.is_dm {
        let mut out = vec![Member::new(chat.id.clone(), chat.name.clone())];
        out.push(Member::me("you", "You"));
        return People {
            members: out,
            more: 0,
        };
    }
    let members: Vec<Member> = chat
        .member_names
        .iter()
        .map(|name| Member::new(name.clone(), name.clone()))
        .collect();
    let more = chat.members.saturating_sub(members.len() as u32);
    People { members, more }
}

/// One tile in the shared-media grid.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaTile {
    /// The row itself: the mock photo index, the live media spec and the id the
    /// tile's key and lightbox need all live here.
    pub msg: Msg,
}

impl MediaTile {
    pub fn id(&self) -> &str {
        &self.msg.id
    }

    pub fn media(&self) -> Media {
        self.msg.media
    }

    pub fn photo(&self) -> Option<usize> {
        self.msg.photo
    }

    /// A live attachment with no mock photo: the tile paints the timeline
    /// thumbnail once it is resident, else the kind's placeholder.
    pub fn placeholder(&self) -> bool {
        self.msg.photo.is_none()
    }
}

/// A chat's media from the messages a timeline slice holds: newest first, capped
/// at [`MEDIA_SHOWN`]. `total` is how many there are, so the grid can say
/// `+ N more` rather than pretending the page is the chat. The panel uses the
/// walk instead; this is the loaded-page fallback and the unit-test seam.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaList {
    pub tiles: Vec<MediaTile>,
    pub total: usize,
}

pub fn media(timeline: &[Msg]) -> MediaList {
    let mut all: Vec<MediaTile> = timeline
        .iter()
        .filter(|m| !m.redacted && is_grid_media(m.media))
        .rev()
        .map(|msg| MediaTile { msg: msg.clone() })
        .collect();
    let total = all.len();
    all.truncate(MEDIA_SHOWN);
    MediaList { tiles: all, total }
}

/// The panel's shared-media pass: the timeline's own pictures plus everything
/// the walk has collected below them.
///
/// `older` is newest first, exactly as `/messages` hands it over. `next` is the
/// continuation ("Load more" resumes there); `cursor` is the mock's timestamp
/// cursor. `walk` exists only while the mock is being pumped by the UI — a live
/// pass runs on the backend's task and answers with
/// [`booplet_ui_model::BackendEvent::MediaBatch`].
#[derive(Clone, Debug, Default)]
pub struct SharedMedia {
    /// The chat this pass belongs to. A batch for another chat (or a superseded
    /// pass id) is dropped.
    pub chat_id: String,
    pub id: u64,
    pub older: Vec<Msg>,
    pub next: Option<String>,
    pub cursor: Option<i64>,
    pub scanned: usize,
    /// `scanned` at the start of the mock's current pass, so the running total
    /// survives "Load more" (a new walk starts its own count).
    pub scanned_base: usize,
    pub pages: usize,
    pub at_start: bool,
    pub running: bool,
    /// A pass has been started for this chat. The "Load more" row only exists
    /// after one: a panel whose state was set directly (a scene, a test) still
    /// shows the loaded timeline's media without claiming there is more.
    pub started: bool,
    pub walk: Option<Walk>,
}

impl SharedMedia {
    /// The grid, newest first: the loaded timeline's pictures, then the walk's
    /// older rows. One row per event id, so the overlap between the first page
    /// and the timeline is not drawn twice.
    pub fn tiles(&self, timeline: &[Msg]) -> Vec<MediaTile> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for msg in timeline
            .iter()
            .rev()
            .chain(self.older.iter())
            .filter(|m| !m.redacted && is_grid_media(m.media))
        {
            if seen.insert(msg.id.clone()) {
                out.push(MediaTile { msg: msg.clone() });
            }
        }
        out
    }

    /// The lightbox's gallery for this chat, oldest first: the walk's rows (in
    /// history order) then the loaded timeline, one per event id. A tile the
    /// walk found but the timeline has not loaded still opens, and stepping
    /// through the gallery visits the whole chat's media.
    pub fn gallery(&self, timeline: &[Msg]) -> Vec<Msg> {
        let mut seen = HashSet::new();
        self.older
            .iter()
            .rev()
            .chain(timeline.iter())
            .filter(|m| seen.insert(m.id.clone()))
            .cloned()
            .collect()
    }
}

impl AppState {
    /// Close the panel, releasing a live media pass and the roster it no longer
    /// shows. The collected tiles stay for the next open of the same chat.
    pub fn info_close(&mut self) {
        self.info_open = false;
        if self.info_media.running {
            self.backend.cancel_media_history(self.info_media.id);
        }
        self.info_media.running = false;
        self.info_media.walk = None;
    }

    /// Opening the panel: make sure the roster is the full one and start (or
    /// resume) the shared-media pass for the open chat.
    pub fn info_open_media(&mut self) {
        let chat_id = self.selected.clone();
        if chat_id.is_empty() {
            return;
        }
        // The member store is filled when a chat opens; a lazy-loaded room can
        // hold only the senders the sync saw, so the panel asks for the complete
        // `/members` list when the store is shorter than the row's count.
        let short = self
            .chat(&chat_id)
            .is_some_and(|chat| self.members.len() < chat.members as usize);
        if short {
            self.backend.request_full_members(&chat_id);
        }
        self.plan_member_avatars();
        if self.info_media.chat_id != chat_id || !self.info_media.started {
            self.info_media_start();
        }
    }

    /// Start a fresh pass for the open chat: the timeline's media shows at once,
    /// and the first batch covers everything older.
    pub fn info_media_start(&mut self) {
        let chat_id = self.selected.clone();
        if chat_id.is_empty() {
            return;
        }
        if self.info_media.running {
            self.backend.cancel_media_history(self.info_media.id);
        }
        let id = self.info_media.id.wrapping_add(1).max(1);
        self.info_media = SharedMedia {
            chat_id,
            id,
            cursor: self.timeline.first().map(|m| m.ts),
            started: true,
            running: true,
            ..Default::default()
        };
        self.request_media_page();
    }

    /// The "Load more" row: one more bounded pass from where the last stopped.
    pub fn info_media_more(&mut self) {
        if !self.info_open
            || !self.info_media.started
            || self.info_media.running
            || self.info_media.at_start
        {
            return;
        }
        self.info_media.running = true;
        self.info_media.pages = 0;
        self.request_media_page();
    }

    /// Ask for the next page: a backend task on live, a walk the frame pump
    /// advances on the mock.
    fn request_media_page(&mut self) {
        let request = media_history::Request {
            id: self.info_media.id,
            chat_id: self.info_media.chat_id.clone(),
            from: self.info_media.next.clone(),
            limit: media_history::BATCH,
        };
        if self.backend.is_live() {
            self.info_media.walk = None;
            self.backend.media_history(request);
        } else {
            self.info_media.scanned_base = self.info_media.scanned;
            self.info_media.walk = Some(Walk::new(request));
        }
    }

    /// One frame's worth of the media pass. A live pass arrives as events (this
    /// only plans the grid's thumbnails); the mock is pumped one page per frame
    /// here, exactly as the find bar pumps its history walk.
    pub fn info_media_tick(&mut self) -> bool {
        if !self.info_open || !self.info_media.started {
            return false;
        }
        if self.backend.is_live() {
            self.plan_info_media();
            return false;
        }
        if !self.info_media.running {
            return false;
        }
        let chat_id = self.info_media.chat_id.clone();
        let Some(chat) = self.chat(&chat_id).cloned() else {
            self.finish_media_page(true);
            return true;
        };
        let cursor = self
            .info_media
            .cursor
            .or_else(|| self.timeline.first().map(|m| m.ts))
            .unwrap_or_else(crate::util::now_secs);
        let rows = self.backend.older(&chat.id, cursor, media_history::PAGE);
        if rows.is_empty() {
            self.finish_media_page(true);
            return true;
        }
        let oldest = rows.iter().map(|m| m.ts).min().unwrap_or(cursor);
        let floor = self.backend.history_start(&chat.id);
        let (delta, scanned) = match self.info_media.walk.as_mut() {
            Some(walk) => {
                let delta = walk.feed(&rows);
                (delta, walk.scanned)
            }
            None => (Vec::new(), rows.len()),
        };
        self.info_media.scanned = self.info_media.scanned_base + scanned;
        self.info_media.cursor = Some(oldest);
        self.info_media.pages += 1;
        self.info_media.older.extend(delta);
        let done = self.info_media.walk.as_ref().is_some_and(|walk| walk.done);
        let at_start = floor.is_some_and(|floor| oldest <= floor)
            || self.info_media.pages >= media_history::MAX_PAGES;
        if done || at_start {
            self.finish_media_page(floor.is_some_and(|floor| oldest <= floor));
        }
        true
    }

    /// End the current pass. `at_start` means the room's first message was
    /// reached; otherwise the cursor stays for "Load more".
    fn finish_media_page(&mut self, at_start: bool) {
        self.info_media.running = false;
        self.info_media.walk = None;
        self.info_media.at_start |= at_start;
        if at_start {
            self.info_media.next = None;
        }
    }

    /// Apply one batch from a live pass. A batch for a superseded pass, another
    /// chat, or after the panel closed is dropped: the drill is by id, never by
    /// "the latest".
    pub fn apply_media_batch(&mut self, batch: media_history::Batch) -> bool {
        if !self.info_open
            || batch.id != self.info_media.id
            || batch.chat_id != self.info_media.chat_id
            || batch.chat_id != self.selected
        {
            return false;
        }
        self.info_media.older.extend(batch.tiles);
        self.info_media.scanned += batch.scanned;
        self.info_media.next = batch.next;
        self.info_media.at_start = batch.at_start;
        self.info_media.running = false;
        self.info_media.walk = None;
        true
    }

    /// The grid's rows for this frame.
    pub fn info_media_tiles(&self) -> Vec<MediaTile> {
        if !self.info_open || self.info_media.chat_id != self.selected {
            return media(&self.timeline).tiles;
        }
        self.info_media.tiles(&self.timeline)
    }

    /// The lightbox's gallery for the open chat, including media the walk found
    /// below the loaded timeline.
    pub fn info_media_gallery(&self) -> Vec<Msg> {
        if !self.info_open || self.info_media.chat_id != self.selected {
            return self.timeline.clone();
        }
        self.info_media.gallery(&self.timeline)
    }

    /// Plan thumbnail fetches for the walk's rows, bounded by the shared
    /// in-flight cap. A live tile paints its gradient until its texture lands;
    /// nothing waits on the fetch.
    fn plan_info_media(&mut self) {
        if !self.backend.is_live() || self.info_media.older.is_empty() {
            return;
        }
        let free = crate::media_live::MAX_INFLIGHT.saturating_sub(self.media.inflight_len());
        if free == 0 {
            return;
        }
        let mut requests = Vec::new();
        for msg in &self.info_media.older {
            if requests.len() >= free {
                break;
            }
            if let Some(request) = self.media.plan_info_row(msg) {
                requests.push(request);
            }
        }
        for request in requests {
            self.backend.request_media(request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use booplet_ui_model::model::Network;

    #[test]
    fn the_breakpoint_keeps_the_chat_at_its_minimum() {
        assert_eq!(INFO_WIDE_AT, WIDE_AT + INFO_W);
        assert!(INFO_WIDE_AT - WIDE_AT >= crate::app::CHAT_MIN - 80.0);
        assert!(!docked(WIDE_AT));
        assert!(docked(INFO_WIDE_AT));
        assert_eq!(dock(WIDE_AT, true), 0.0, "a sheet reserves nothing");
        assert_eq!(dock(INFO_WIDE_AT, true), INFO_W + 1.0);
        assert_eq!(dock(1600.0, false), 0.0, "closed reserves nothing");
    }

    #[test]
    fn a_dm_lists_its_counterpart_and_groups_fold_the_rest() {
        let mut dm = Chat::empty("d", "Maya Chen", Network::WhatsApp);
        dm.is_dm = true;
        let p = people(&dm, &[]);
        assert_eq!(
            p.members
                .iter()
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            ["Maya Chen", "You"]
        );
        assert_eq!(p.more, 0);

        let mut group = Chat::empty("g", "Family", Network::Signal);
        group.is_dm = false;
        group.members = 9;
        group.member_names = vec!["Ana".into(), "Bo".into()];
        let p = people(&group, &[]);
        assert_eq!(p.members.len(), 2);
        assert_eq!(p.more, 7);
    }

    #[test]
    fn the_member_store_is_the_full_roster() {
        let mut group = Chat::empty("g", "Family", Network::Signal);
        group.is_dm = false;
        group.members = 30;
        let members: Vec<Member> = (0..30)
            .map(|i| Member::new(format!("@m{i}:mock.local"), format!("Member {i}")))
            .collect();
        let p = people(&group, &members);
        assert_eq!(p.members.len(), 30, "every joined member is listed");
        assert_eq!(p.more, 0, "nothing is folded away");
    }

    #[test]
    fn shared_media_is_newest_first_and_counts_what_it_does_not_show() {
        let mut rows = Vec::new();
        for i in 0..(MEDIA_SHOWN + 4) {
            let mut m = Msg::new(format!("m{i}"), "Maya", "", false, i as i64);
            m.media = if i % 3 == 0 {
                Media::Video
            } else {
                Media::Image
            };
            m.photo = Some(i % 3);
            rows.push(m);
        }
        let mut gone = Msg::new("gone", "Maya", "", false, 99);
        gone.media = Media::Image;
        gone.redacted = true;
        rows.push(gone);
        // A voice note and a file are attachments, not thumbnails.
        let mut voice = Msg::new("voice", "Maya", "", false, 98);
        voice.media = Media::Voice;
        rows.push(voice);
        let mut file = Msg::new("file", "Maya", "", false, 97);
        file.media = Media::File;
        rows.push(file);

        let list = media(&rows);
        assert_eq!(list.tiles.len(), MEDIA_SHOWN);
        assert_eq!(list.total, MEDIA_SHOWN + 4, "a redaction is not media");
        assert!(
            list.tiles.iter().all(|t| is_grid_media(t.media())),
            "only pictures, clips and stickers"
        );
        assert_eq!(
            list.tiles.first().map(|t| t.id()),
            Some("m21"),
            "newest first"
        );
    }

    #[test]
    fn a_live_attachment_without_pixels_is_a_placeholder() {
        let mut m = Msg::new("live-1", "Maya", "", false, 1);
        m.media = Media::Image;
        m.photo = None;
        let list = media(&[m]);
        assert_eq!(list.tiles.len(), 1);
        assert!(
            list.tiles
                .iter()
                .all(|t| t.placeholder() && t.photo().is_none())
        );
    }

    #[test]
    fn the_walk_and_the_timeline_are_one_row_per_event() {
        let mut timeline = vec![Msg::new("t1", "Maya", "", false, 1)];
        let mut newest = Msg::new("a", "Maya", "", false, 10);
        newest.media = Media::Image;
        let mut older = Msg::new("b", "Maya", "", false, 5);
        older.media = Media::Video;
        timeline.push(newest.clone());

        let state = SharedMedia {
            chat_id: "c".into(),
            older: vec![newest, older],
            ..Default::default()
        };
        let tiles = state.tiles(&timeline);
        assert_eq!(
            tiles.iter().map(|t| t.id()).collect::<Vec<_>>(),
            vec!["a", "b"],
            "the overlap between the tail and the timeline is drawn once"
        );
        let gallery = state.gallery(&timeline);
        assert_eq!(
            gallery.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "t1"],
            "the gallery is in history order, one row per event"
        );
    }
}
