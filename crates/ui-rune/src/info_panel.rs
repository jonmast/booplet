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

use booplet_ui_model::model::{Chat, Media, Msg};
use rune::Tx;

use crate::app::{AppMsg, AppState, WIDE_AT};
use crate::search_state::SearchMsg;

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

/// How many participants the panel lists before folding the rest into a count.
pub const PEOPLE_SHOWN: usize = 14;
/// How many shared-media tiles the grid draws.
pub const MEDIA_SHOWN: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoMsg {
    /// The header's info button and the panel's close button.
    Toggle,
    Close,
}

/// Open/close the surface. Opening closes the find bar: both are panels over the
/// conversation, and leaving the find field focused under a full-screen sheet
/// would route typing to a field nobody can see.
pub fn apply(s: &mut AppState, msg: InfoMsg, tx: &mut Tx) {
    match msg {
        InfoMsg::Toggle => {
            if s.info_open {
                s.info_open = false;
                return;
            }
            if s.search.find {
                s.update(AppMsg::Search(SearchMsg::Close), tx);
            }
            s.info_open = true;
        }
        InfoMsg::Close => s.info_open = false,
    }
}

/// The participants section.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct People {
    pub names: Vec<String>,
    /// Group members the list does not name (`+ N other members`), from the
    /// chat's own member count. DMs never have any.
    pub more: u32,
}

impl People {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

/// Who is in the chat, from the row the backend already gave us. A DM's
/// counterpart is the chat itself; a group's names come from
/// `Chat::member_names`, which the mock fills and the live mapper fills from the
/// room's members. An empty list is honest — the panel says the member list
/// appears once the room syncs, as GTK did.
pub fn people(chat: &Chat) -> People {
    if chat.is_dm {
        let mut names = vec![chat.name.clone()];
        names.push("You".to_string());
        return People { names, more: 0 };
    }
    let names: Vec<String> = chat
        .member_names
        .iter()
        .take(PEOPLE_SHOWN)
        .cloned()
        .collect();
    let shown = names.len() as u32;
    let more = chat.members.saturating_sub(shown);
    People { names, more }
}

/// One tile in the shared-media grid.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaTile {
    pub msg_id: String,
    /// The mock photo this row carries (the tile paints real pixels).
    pub photo: Option<usize>,
    pub media: Media,
    /// The row is a live attachment with no mock photo: the tile paints the
    /// timeline thumbnail if it is resident, else the kind's placeholder. The
    /// lightbox it opens fetches the real blob.
    pub placeholder: bool,
}

/// A chat's media from the messages this build has loaded: newest first, capped
/// at [`MEDIA_SHOWN`]. `total` is how many there are, so the grid can say
/// `+ N more` rather than pretending the page is the chat.
///
/// Beeper's grid is pictures and clips: photos, videos and stickers. A voice
/// note or a file is an attachment but not a *thumbnail*, and drawing one as a
/// square placeholder made the grid look broken (voice notes have no poster).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaList {
    pub tiles: Vec<MediaTile>,
    pub total: usize,
}

/// The kinds the grid shows.
pub fn is_grid_media(media: Media) -> bool {
    matches!(media, Media::Image | Media::Video | Media::Sticker)
}

pub fn media(timeline: &[Msg]) -> MediaList {
    let mut all: Vec<MediaTile> = timeline
        .iter()
        .filter(|m| !m.redacted && is_grid_media(m.media))
        .rev()
        .map(|m| MediaTile {
            msg_id: m.id.clone(),
            photo: m.photo,
            media: m.media,
            placeholder: m.photo.is_none(),
        })
        .collect();
    let total = all.len();
    all.truncate(MEDIA_SHOWN);
    MediaList { tiles: all, total }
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
        let p = people(&dm);
        assert_eq!(p.names, ["Maya Chen", "You"]);
        assert_eq!(p.more, 0);

        let mut group = Chat::empty("g", "Family", Network::Signal);
        group.is_dm = false;
        group.members = 9;
        group.member_names = vec!["Ana".into(), "Bo".into()];
        let p = people(&group);
        assert_eq!(p.names.len(), 2);
        assert_eq!(p.more, 7);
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
            list.tiles.iter().all(|t| is_grid_media(t.media)),
            "only pictures, clips and stickers"
        );
        assert_eq!(
            list.tiles.first().map(|t| t.msg_id.as_str()),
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
                .all(|t| t.placeholder && t.photo.is_none())
        );
    }
}
