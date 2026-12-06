//! Row planning for the timeline: which indices draw, how a run of messages
//! groups, which consecutive media rows collapse into one gallery, and where a
//! reply quote jumps.
//!
//! Everything here is a pure function of `&[Msg]` and an index, so the rules are
//! unit-tested without a window and the view only decides *how* to draw a plan.
//! The grouping rules were carried over from the GTK app: a run breaks on a
//! sender, direction or day change, and after a five-minute gap; a gallery is
//! up to four back-to-back images/videos on one day, drawn by its first row
//! while the rest collapse.

use booplet_ui_model::model::{Media, Msg};

/// Beeper breaks a message run after a five-minute gap as well as on a sender
/// or day change.
pub const GROUP_WINDOW_SECS: i64 = 5 * 60;

/// The most tiles one gallery draws. A longer run starts a second gallery.
pub const GALLERY_MAX: usize = 4;

/// What a timeline index draws as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowKind {
    /// A message bubble.
    Message,
    /// A membership/state notice: centred, never a bubble.
    Notice,
    /// A redacted message: it keeps its slot and loses its content.
    Deleted,
    /// Consumed by a gallery drawn on an earlier row.
    Hidden,
}

/// How one index draws: its kind, the day divider above it, its place in a
/// sender run and, for a gallery leader, the inclusive tile range.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RowPlan {
    pub kind: RowKind,
    /// A local day starts above this row: draw a divider.
    pub day: bool,
    /// First of a sender run: avatar, sender name and the group's top margin.
    pub first: bool,
    /// Last of a sender run: the time and delivery ticks belong to this row.
    pub last: bool,
    /// `(first, last_exclusive)` message indices this row draws as a gallery.
    pub gallery: Option<(usize, usize)>,
}

fn is_media(msg: &Msg) -> bool {
    matches!(msg.media, Media::Image | Media::Video)
}

/// Two messages that may share a run: same sender and direction, same local day,
/// and inside the five-minute window.
fn run_mate(a: &Msg, b: &Msg) -> bool {
    !a.notice
        && !b.notice
        && a.sender == b.sender
        && a.mine == b.mine
        && a.day == b.day
        && (b.ts - a.ts).abs() <= GROUP_WINDOW_SECS
}

/// A media row that may share a gallery. Only the leader's bubble draws, so a
/// reply (its quote), a deleted row or an undecryptable one stands alone.
fn galleryable(msg: &Msg) -> bool {
    is_media(msg) && msg.reply.is_none() && !msg.redacted && !msg.utd
}

/// Two adjacent rows that may sit in one gallery: both galleryable and in the
/// same sender run.
fn gallery_mates(a: &Msg, b: &Msg) -> bool {
    galleryable(a) && galleryable(b) && run_mate(a, b)
}

/// The contiguous media run around `index`, as `[start, end_exclusive)`. Empty
/// when `index` is not a galleryable media row.
fn media_run(timeline: &[Msg], index: usize) -> (usize, usize) {
    let Some(anchor) = timeline.get(index) else {
        return (0, 0);
    };
    if !galleryable(anchor) {
        return (0, 0);
    }
    let mut start = index;
    while start > 0 && gallery_mates(&timeline[start - 1], &timeline[start]) {
        start -= 1;
    }
    let mut end = index + 1;
    while timeline
        .get(end)
        .is_some_and(|m| gallery_mates(&timeline[end - 1], m))
    {
        end += 1;
    }
    (start, end)
}

/// The gallery chunk `index` belongs to: `(leader, tiles)` where `tiles` is the
/// inclusive message range the leader draws. `None` for non-media rows and for
/// a chunk of one, which draws as a plain bubble.
pub fn gallery_at(timeline: &[Msg], index: usize) -> Option<(usize, (usize, usize))> {
    let (start, end) = media_run(timeline, index);
    if end <= start || index >= end {
        return None;
    }
    let chunk = (index - start) / GALLERY_MAX;
    let leader = start + chunk * GALLERY_MAX;
    let last = ((leader + GALLERY_MAX).min(end)).max(leader + 1);
    if last - leader < 2 {
        return None;
    }
    Some((leader, (leader, last)))
}

/// Whether an earlier row's gallery draws this index's media.
fn consumed(timeline: &[Msg], index: usize) -> bool {
    gallery_at(timeline, index).is_some_and(|(leader, _)| leader != index)
}

/// The nearest row above `index` that is not consumed by a gallery, so a
/// collapsed media row does not break the sender run around it.
fn prev_drawn(timeline: &[Msg], index: usize) -> Option<usize> {
    (0..index).rev().find(|&j| !consumed(timeline, j))
}

fn next_drawn(timeline: &[Msg], index: usize) -> Option<usize> {
    (index + 1..timeline.len()).find(|&j| !consumed(timeline, j))
}

/// How `index` draws. `RowKind::Hidden` means "draw nothing" (a consumed
/// gallery tile); an out-of-range index is hidden too, never a panic.
pub fn plan(timeline: &[Msg], index: usize) -> RowPlan {
    let hidden = RowPlan {
        kind: RowKind::Hidden,
        day: false,
        first: false,
        last: false,
        gallery: None,
    };
    let Some(msg) = timeline.get(index) else {
        return hidden;
    };
    let previous_day = timeline[..index].iter().rev().find(|prev| !prev.notice);
    let day = previous_day.map(|prev| prev.day != msg.day).unwrap_or(true);

    if consumed(timeline, index) {
        return RowPlan { day, ..hidden };
    }

    let gallery =
        gallery_at(timeline, index).and_then(|(leader, tiles)| (leader == index).then_some(tiles));

    if msg.notice {
        // A notice has no day of its own to divide (a generated "New messages"
        // marker carries no timestamp), so it never draws a divider. The message
        // after it does, once, which is what stops two "Today"s around a marker.
        return RowPlan {
            kind: RowKind::Notice,
            day: false,
            first: true,
            last: true,
            gallery: None,
        };
    }
    if msg.redacted {
        let first = prev_drawn(timeline, index)
            .and_then(|j| timeline.get(j))
            .is_none_or(|prev| !run_mate(prev, msg));
        let last = next_drawn(timeline, index)
            .and_then(|j| timeline.get(j))
            .is_none_or(|next| !run_mate(msg, next));
        return RowPlan {
            kind: RowKind::Deleted,
            day,
            first,
            last,
            gallery: None,
        };
    }
    let first = prev_drawn(timeline, index)
        .and_then(|j| timeline.get(j))
        .is_none_or(|prev| !run_mate(prev, msg));
    let last = next_drawn(timeline, index)
        .and_then(|j| timeline.get(j))
        .is_none_or(|next| !run_mate(msg, next));
    RowPlan {
        kind: RowKind::Message,
        day,
        first,
        last,
        gallery,
    }
}

/// The index a reply quote jumps to: the event id when the backend supplies
/// one, else the newest earlier message from the quoted sender whose body
/// starts with the quoted excerpt (the mock has no event ids).
pub fn jump_target(timeline: &[Msg], index: usize) -> Option<usize> {
    let msg = timeline.get(index)?;
    let reply = msg.reply.as_ref()?;
    if let Some(id) = &reply.event_id
        && let Some(found) = timeline.iter().position(|m| &m.id == id)
    {
        return Some(found);
    }
    let want = reply.excerpt.trim_end_matches('…').trim();
    if want.is_empty() {
        return None;
    }
    timeline[..index]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(j, m)| {
            (!m.notice && m.sender == reply.sender && m.body.starts_with(want)).then_some(j)
        })
}

/// The messages a gallery row draws, in order: `(index, msg)`.
pub fn gallery_tiles<'a>(
    timeline: &'a [Msg],
    tiles: (usize, usize),
) -> impl Iterator<Item = (usize, &'a Msg)> {
    timeline
        .get(tiles.0..tiles.1)
        .unwrap_or(&[])
        .iter()
        .enumerate()
        .map(move |(k, m)| (tiles.0 + k, m))
}

/// The number of media rows a sender run shares, for the grid's column count.
pub fn gallery_columns(n: usize) -> usize {
    match n {
        0 | 1 => 1,
        2 | 4 => 2,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use booplet_ui_model::model::ReplyRef;

    fn msg(id: &str, sender: &str, ts: i64, mine: bool) -> Msg {
        Msg::new(id, sender, "body", mine, ts)
    }

    fn image(id: &str, sender: &str, ts: i64) -> Msg {
        let mut m = msg(id, sender, ts, false);
        m.media = Media::Image;
        m
    }

    #[test]
    fn a_run_breaks_on_sender_direction_day_and_gap() {
        let base = 1_700_000_000;
        let tl = vec![
            msg("a", "Maya", base, false),
            msg("b", "Maya", base + 60, false),
            msg("c", "Tom", base + 90, false),
            msg("d", "Tom", base + 90 + GROUP_WINDOW_SECS + 1, false),
            msg("e", "Tom", base + 90 + 2 * GROUP_WINDOW_SECS, true),
        ];
        assert!(plan(&tl, 0).first && !plan(&tl, 0).last);
        assert!(!plan(&tl, 1).first && plan(&tl, 1).last);
        assert!(plan(&tl, 2).first, "a new sender starts a run");
        assert!(plan(&tl, 3).first, "a five-minute gap starts a run");
        assert!(plan(&tl, 4).first, "my own reply starts a run");
        assert!(plan(&tl, 4).last);
    }

    #[test]
    fn day_dividers_land_on_the_first_row_of_a_day() {
        let day = 1_700_000_000_i64.div_euclid(86_400);
        let tl = vec![
            msg("a", "Maya", day * 86_400, false),
            msg("b", "Maya", day * 86_400 + 60, false),
            msg("c", "Maya", (day + 1) * 86_400, false),
        ];
        assert!(plan(&tl, 0).day);
        assert!(!plan(&tl, 1).day);
        assert!(plan(&tl, 2).day);
        // A day change also breaks the sender run.
        assert!(plan(&tl, 2).first);
    }

    #[test]
    fn a_notice_never_draws_a_day_divider() {
        let base = 1_700_000_000;
        let mut notice = Msg::new("n", "", "New messages", false, base + 30);
        notice.notice = true;
        notice.day = 0; // a generated marker carries no day
        let tl = vec![
            msg("a", "Maya", base, false),
            notice,
            msg("b", "Maya", base + 60, false),
        ];
        assert!(!plan(&tl, 1).day, "the marker itself draws no divider");
        assert!(
            !plan(&tl, 2).day,
            "and the message after it is the same day"
        );
        // A real day change after a notice still divides once, at the message.
        let next_day = vec![
            msg("a", "Maya", base, false),
            {
                let mut n = Msg::new("n", "", "New messages", false, base + 30);
                n.notice = true;
                n.day = 0;
                n
            },
            msg("c", "Maya", base + 86_400, false),
        ];
        assert!(plan(&next_day, 2).day);
    }

    #[test]
    fn notices_and_redactions_do_not_group() {
        let base = 1_700_000_000;
        let mut notice = Msg::new("n", "", "Maya joined the chat", false, base + 30);
        notice.notice = true;
        let mut deleted = msg("d", "Maya", base + 60, false);
        deleted.redacted = true;
        let tl = vec![msg("a", "Maya", base, false), notice, deleted];
        assert_eq!(plan(&tl, 1).kind, RowKind::Notice);
        assert_eq!(plan(&tl, 2).kind, RowKind::Deleted);
        assert!(plan(&tl, 2).first && plan(&tl, 2).last);
    }

    #[test]
    fn consecutive_media_collapses_into_one_gallery() {
        let base = 1_700_000_000;
        let tl = vec![
            image("i1", "Maya", base),
            image("i2", "Maya", base + 10),
            image("i3", "Maya", base + 20),
            msg("t", "Maya", base + 30, false),
        ];
        let first = plan(&tl, 0);
        assert_eq!(first.gallery, Some((0, 3)));
        assert_eq!(plan(&tl, 1).kind, RowKind::Hidden);
        assert_eq!(plan(&tl, 2).kind, RowKind::Hidden);
        assert_eq!(plan(&tl, 3).kind, RowKind::Message);
        // The text row groups against the last collapsed image.
        assert!(!plan(&tl, 3).first);
        assert_eq!(
            gallery_tiles(&tl, first.gallery.unwrap_or((0, 0)))
                .map(|(_, m)| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["i1", "i2", "i3"]
        );
    }

    #[test]
    fn a_fifth_media_row_starts_a_second_gallery() {
        let base = 1_700_000_000;
        let tl: Vec<Msg> = (0..5)
            .map(|k| image(&format!("i{k}"), "Maya", base + k as i64 * 5))
            .collect();
        assert_eq!(plan(&tl, 0).gallery, Some((0, GALLERY_MAX)));
        assert_eq!(plan(&tl, 3).kind, RowKind::Hidden);
        // The fifth tile is a leader of its own, one-tile chunk: a plain bubble.
        assert_eq!(plan(&tl, 4).gallery, None);
        assert_eq!(plan(&tl, 4).kind, RowKind::Message);
    }

    #[test]
    fn a_single_media_row_is_a_bubble_not_a_gallery() {
        let base = 1_700_000_000;
        let tl = vec![
            image("i1", "Maya", base),
            msg("t", "Maya", base + 30, false),
        ];
        assert_eq!(plan(&tl, 0).gallery, None);
        assert_eq!(plan(&tl, 0).kind, RowKind::Message);
    }

    #[test]
    fn a_gallery_does_not_cross_a_day() {
        let day = 1_700_000_000_i64.div_euclid(86_400);
        let tl = vec![
            image("i1", "Maya", (day + 1) * 86_400 - 5),
            image("i2", "Maya", (day + 1) * 86_400 + 5),
        ];
        assert_eq!(plan(&tl, 0).gallery, None);
        assert_eq!(plan(&tl, 1).gallery, None);
    }

    #[test]
    fn a_gallery_does_not_cross_a_sender_or_direction() {
        let base = 1_700_000_000;
        let mut mine = image("m", "You", base + 10);
        mine.mine = true;
        let tl = vec![
            image("i1", "Maya", base),
            mine,
            image("i2", "Tom", base + 20),
        ];
        for k in 0..tl.len() {
            assert_eq!(plan(&tl, k).gallery, None, "row {k}");
            assert_eq!(plan(&tl, k).kind, RowKind::Message, "row {k}");
        }
    }

    #[test]
    fn a_reply_with_an_image_stands_alone() {
        let base = 1_700_000_000;
        let mut reply = image("r", "Maya", base + 10);
        reply.reply = Some(ReplyRef {
            sender: "Maya".into(),
            excerpt: "body".into(),
            event_id: Some("i1".into()),
        });
        let tl = vec![
            image("i1", "Maya", base),
            reply,
            image("i2", "Maya", base + 20),
        ];
        for k in 0..tl.len() {
            assert_eq!(plan(&tl, k).gallery, None, "row {k}");
            assert_eq!(plan(&tl, k).kind, RowKind::Message, "row {k}");
        }
    }

    #[test]
    fn a_reply_jumps_by_event_id_then_by_excerpt() {
        let base = 1_700_000_000;
        let tl = vec![
            msg("a", "Maya", base, false),
            msg("b", "Maya", base + 60, false),
            msg("c", "You", base + 120, true),
        ];
        let mut by_id = tl.clone();
        if let Some(m) = by_id.get_mut(2) {
            m.reply = Some(ReplyRef {
                sender: "Maya".into(),
                excerpt: "body".into(),
                event_id: Some("a".into()),
            });
        }
        assert_eq!(jump_target(&by_id, 2), Some(0));
        let mut by_text = by_id.clone();
        if let Some(m) = by_text.get_mut(2).and_then(|m| m.reply.as_mut()) {
            m.event_id = None;
        }
        assert_eq!(jump_target(&by_text, 2), Some(1), "newest match wins");
        let mut nowhere = by_text;
        if let Some(m) = nowhere.get_mut(2) {
            m.reply = Some(ReplyRef {
                sender: "Nobody".into(),
                excerpt: "gone".into(),
                event_id: None,
            });
        }
        assert_eq!(jump_target(&nowhere, 2), None);
    }

    #[test]
    fn an_out_of_range_index_is_hidden_not_a_panic() {
        let tl = vec![msg("a", "Maya", 0, false)];
        assert_eq!(plan(&tl, 7).kind, RowKind::Hidden);
        assert_eq!(jump_target(&tl, 7), None);
    }

    #[test]
    fn columns_never_leave_a_hole() {
        assert_eq!(gallery_columns(1), 1);
        assert_eq!(gallery_columns(2), 2);
        assert_eq!(gallery_columns(3), 2);
        assert_eq!(gallery_columns(4), 2);
    }
}
