//! When a chat counts as read (booplet-9yd).
//!
//! Opening a chat is not reading it: Beeper marks a chat read only while the
//! window is focused, the chat is the one on screen, and the timeline is at (or
//! past) its newest event. A receipt that goes out too eagerly is visible to the
//! other side and cannot be taken back, so this module is the one place that
//! decides, and it is pure: [`AppState`](crate::app::AppState) owns the timeline
//! and the hand-off.
//!
//! Two more rules live here:
//!
//! * **Debounce.** The reader has to stay on the newest event for
//!   [`DEBOUNCE_SECS`] before a receipt goes out. Alt-tabbing through a chat, or
//!   a page that is still landing, must not mark anything read.
//! * **Monotonic and never repeated.** [`Markers`] remembers the newest event
//!   each chat has already reported, so a tick-only batch, a repaired page, or a
//!   chat switched away and back never sends the same or an earlier marker
//!   again.
//!
//! The marker is the *newest event that is on screen*, not the newest event in
//! the room: a receipt is only sent while the timeline is at the bottom, so the
//! two agree, but [`target`] clamps to the viewport's last row anyway and the
//! scrolled-up case stays "what has been seen".

use std::collections::VecDeque;

use booplet_ui_model::model::Msg;

/// How long the reader must stay at the newest event before the receipt goes
/// out. Long enough that a scroll gesture passing the bottom, or a quick
/// look-and-leave, sends nothing; short enough that a phone sees "read" while
/// the reader is still in the chat.
pub const DEBOUNCE_SECS: f64 = 0.75;

/// How close to the end of the timeline counts as "at the newest event". Rune
/// pins the viewport to the bottom (`stick_bottom`), so this only absorbs
/// sub-pixel and image-resize slack.
pub const BOTTOM_SLACK: f32 = 48.0;

/// How many chats remember their newest marker. The inbox can hold thousands;
/// a marker older than this is not worth a receipt anyway, because the row is
/// long since read on every client.
pub const MAX_CHATS: usize = 512;

/// The facts a receipt depends on, as plain values so a test can assert the
/// rule instead of a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conditions {
    /// The window has keyboard focus.
    pub focused: bool,
    /// The window is on screen (not hidden to the tray or covered).
    pub visible: bool,
    /// The chat is the page the window shows (in the narrow layout the inbox
    /// may be covering it).
    pub showing_chat: bool,
    /// The timeline viewport is at (or past) its newest row.
    pub at_bottom: bool,
    /// A loaded `/context` window is showing rows that are not the live tail.
    pub context: bool,
}

impl Conditions {
    /// The reader is looking at this chat right now.
    pub fn looking(&self) -> bool {
        self.focused && self.visible && self.showing_chat && !self.context
    }

    /// A read marker may be sent: the reader is looking at the chat *and* at its
    /// newest event.
    pub fn eligible(&self) -> bool {
        self.looking() && self.at_bottom
    }
}

/// Whether `[offset, max]` (the viewport's scroll numbers, in points) is at the
/// newest row. `max == 0` is a timeline shorter than its viewport, which is
/// always fully seen.
pub fn at_bottom(scroll: [f32; 2]) -> bool {
    let [offset, max] = scroll;
    max <= 0.0 || max - offset <= BOTTOM_SLACK
}

/// The index of the newest event a receipt may name, or `None` when the
/// timeline holds no server event yet.
///
/// `visible_end` is the viewport's exclusive row bound (Rune's
/// `on_visible_rows`), and `at_bottom` short-circuits it: a freshly loaded page
/// has no reported window yet, but a pinned viewport has its newest row on
/// screen by construction. Rows whose id is not an event id (a local echo's
/// transaction id, the unread divider) are never named.
pub fn target(rows: &[Msg], visible_end: Option<usize>, at_bottom: bool) -> Option<usize> {
    let last = match (at_bottom, visible_end) {
        (true, _) => rows.len(),
        (false, Some(end)) => end.min(rows.len()),
        (false, None) => return None,
    };
    rows[..last].iter().rposition(is_event)
}

/// A row that names an account event (not a local echo or a divider marker).
fn is_event(msg: &Msg) -> bool {
    msg.id.starts_with('$')
}

/// The newest event a chat has already reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub chat: String,
    pub event_id: String,
    /// The row's timestamp, the tie-breaker when the event has fallen out of
    /// the loaded page and cannot be positioned by index any more.
    pub ts: i64,
}

/// What has been marked read, newest per chat, most recent chat last.
#[derive(Clone, Debug, Default)]
pub struct Markers {
    sent: VecDeque<Marker>,
}

impl Markers {
    pub fn get(&self, chat: &str) -> Option<&Marker> {
        self.sent.iter().find(|marker| marker.chat == chat)
    }

    /// Whether `index` is strictly newer than what this chat last reported, so a
    /// receipt would advance the marker instead of repeating or rewinding it.
    ///
    /// The last event's position in the timeline is the authority while it is
    /// still loaded (ids do not order, and two events can share a second). Once
    /// it has been paged out, the timestamp answers.
    pub fn advances(&self, chat: &str, rows: &[Msg], index: usize) -> bool {
        let Some(row) = rows.get(index) else {
            return false;
        };
        if !is_event(row) {
            return false;
        }
        let Some(last) = self.get(chat) else {
            return true;
        };
        if last.event_id == row.id {
            return false;
        }
        match rows.iter().position(|msg| msg.id == last.event_id) {
            Some(at) => index > at,
            None => row.ts > last.ts,
        }
    }

    /// Remember `event_id` as this chat's newest reported event.
    pub fn record(&mut self, chat: &str, event_id: &str, ts: i64) {
        self.sent.retain(|marker| marker.chat != chat);
        self.sent.push_back(Marker {
            chat: chat.to_owned(),
            event_id: event_id.to_owned(),
            ts,
        });
        while self.sent.len() > MAX_CHATS {
            self.sent.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.sent.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sent.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, ts: i64) -> Msg {
        Msg::new(id, "Maya", "hello", false, ts)
    }

    fn rows() -> Vec<Msg> {
        vec![
            row("$a", 10),
            row("$b", 20),
            row("$c", 30),
            row("txn-1", 40),
        ]
    }

    #[test]
    fn a_receipt_needs_focus_visibility_and_the_newest_event() {
        let looking = Conditions {
            focused: true,
            visible: true,
            showing_chat: true,
            at_bottom: true,
            context: false,
        };
        assert!(looking.eligible());
        for off in [
            Conditions {
                focused: false,
                ..looking
            },
            Conditions {
                visible: false,
                ..looking
            },
            Conditions {
                showing_chat: false,
                ..looking
            },
            Conditions {
                at_bottom: false,
                ..looking
            },
            Conditions {
                context: true,
                ..looking
            },
        ] {
            assert!(!off.eligible(), "{off:?} must not mark a chat read");
        }
        // Scrolled up but focused: the reader is looking, just not at the end.
        assert!(
            Conditions {
                at_bottom: false,
                ..looking
            }
            .looking()
        );
    }

    #[test]
    fn scrolled_up_names_only_the_last_visible_event() {
        let rows = rows();
        // Rows 0..2 are on screen: the newest seen event is $b, never $c.
        assert_eq!(target(&rows, Some(2), false), Some(1));
        assert_eq!(
            target(&rows, Some(1), false),
            Some(0),
            "a single visible row names its own event"
        );
        assert_eq!(
            target(&rows, None, false),
            None,
            "nothing is on screen yet"
        );
        // At the bottom the pinned viewport decides, and a local echo after the
        // newest event is never named.
        assert_eq!(target(&rows, None, true), Some(2));
        assert_eq!(target(&rows, Some(4), true), Some(2));
        assert_eq!(target(&rows[..3], Some(2), true), Some(2));
    }

    #[test]
    fn a_marker_advances_only_forward_and_never_repeats() {
        let rows = rows();
        let mut markers = Markers::default();
        assert!(markers.advances("room", &rows, 0));
        markers.record("room", "$a", 10);
        assert!(!markers.advances("room", &rows, 0), "the same event again");
        assert!(markers.advances("room", &rows, 1));
        markers.record("room", "$b", 20);
        assert!(!markers.advances("room", &rows, 0), "never backwards");
        assert!(markers.advances("room", &rows, 2));
        // Another chat has its own position.
        assert!(markers.advances("other", &rows, 0));
        // A local echo or marker row is not an event.
        assert!(!markers.advances("room", &rows, 3));
    }

    #[test]
    fn a_page_that_dropped_the_last_marker_uses_the_timestamp() {
        let mut markers = Markers::default();
        markers.record("room", "$gone", 100);
        let newer = vec![row("$new", 200)];
        assert!(markers.advances("room", &newer, 0));
        let older = vec![row("$old", 50)];
        assert!(!markers.advances("room", &older, 0));
    }

    #[test]
    fn the_marker_table_is_bounded_and_moves_a_chat_to_the_end() {
        let mut markers = Markers::default();
        for i in 0..(MAX_CHATS + 10) {
            markers.record(&format!("room-{i}"), "$e", i as i64);
        }
        assert_eq!(markers.len(), MAX_CHATS);
        assert!(markers.get("room-0").is_none(), "the oldest fell out");
        markers.record("room-5", "$newer", 1000);
        assert_eq!(markers.get("room-5").map(|m| m.event_id.as_str()), Some("$newer"));
        assert_eq!(markers.len(), MAX_CHATS, "one entry per chat");
    }

    #[test]
    fn the_bottom_slack_absorbs_pixels_but_not_a_scroll_up() {
        assert!(at_bottom([0.0, 0.0]), "a short timeline is fully seen");
        assert!(at_bottom([900.0, 930.0]));
        assert!(at_bottom([900.0, 940.0]), "pin slack");
        assert!(!at_bottom([900.0, 2000.0]), "a screen up is not the bottom");
        assert!(!at_bottom([0.0, 100.0]));
    }
}
