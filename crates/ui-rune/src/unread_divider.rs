//! The "New messages" divider: one per visit to a chat.
//!
//! The rule is *membership at load*: a message is only new if it was unread
//! when the chat loaded. Rows that arrive while the chat is open never join
//! that set and never move or create the divider.
//!
//! Two read positions decide which rows were unread:
//!
//! * the server's fully-read position for the loaded page ([`anchor`]'s
//!   `read_through`), supplied by the live adapter from matrix-sdk's read
//!   marker, and
//! * this client's *local read floor* ([`ReadFloor`]): the newest event it had
//!   shown for the chat when the user last left or closed it. Without sending
//!   receipts the server position cannot know that Booplet itself displayed
//!   those rows.
//!
//! The later of the two wins, own messages and notices are skipped (own
//! messages are read by definition), and the first remaining row's event id is
//! the anchor the visit keeps. Anchoring by id, not index, is what keeps
//! back-pagination from moving the divider.
//!
//! Read-only: this module never sends a receipt; it only interprets positions.

use booplet_ui_model::model::Msg;

/// The divider row's stable id, shared with the live mapper's notice so tests,
/// goldens and the model agree on one identity.
pub const MARKER_ID: &str = "virtual:read-marker";
pub const MARKER_BODY: &str = "New messages";

/// The newest event this client has shown for a chat.
///
/// `id` is the event itself (so a re-opened page can find it exactly); `ts` is
/// the fallback when the page no longer contains it (it was paged out or the
/// timeline was rebuilt) and is what "newer than" is measured by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadFloor {
    pub id: String,
    pub ts: i64,
}

impl ReadFloor {
    /// The newest row of a loaded page, skipping the divider itself.
    pub fn newest(rows: &[Msg]) -> Option<ReadFloor> {
        rows.iter()
            .rev()
            .find(|msg| msg.id != MARKER_ID)
            .map(|msg| ReadFloor {
                id: msg.id.clone(),
                ts: msg.ts,
            })
    }
}

/// The divider for the current visit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Divider {
    /// The event the divider sits directly above.
    anchor: String,
    /// Sending a message clears it for the whole visit; it must not come back
    /// when later rows arrive.
    cleared: bool,
}

impl Divider {
    pub fn new(anchor: impl Into<String>) -> Divider {
        Divider {
            anchor: anchor.into(),
            cleared: false,
        }
    }

    pub fn anchor(&self) -> &str {
        &self.anchor
    }

    pub fn clear(&mut self) {
        self.cleared = true;
    }

    pub fn is_cleared(&self) -> bool {
        self.cleared
    }
}

/// The divider row, drawn centred like a notice.
pub fn marker_row() -> Msg {
    let mut msg = Msg::new(MARKER_ID, "", MARKER_BODY, false, 0);
    msg.notice = true;
    msg
}

/// The first received row that was unread when the page loaded, or `None`.
///
/// * `read_through`: the server's read position, an event id on this page.
/// * `floor`: this client's newest shown event for the chat.
///
/// With neither position there is no way to tell read from unread, so no
/// divider is invented (a first open whose page is all history must not claim
/// the whole page is new).
pub fn anchor(
    rows: &[Msg],
    read_through: Option<&str>,
    floor: Option<&ReadFloor>,
) -> Option<String> {
    if read_through.is_none() && floor.is_none() {
        return None;
    }
    let server = read_through.map(|id| {
        rows.iter()
            .position(|msg| msg.id == id)
            .map_or(0, |index| index + 1)
    });
    let local = floor.map(|floor| {
        rows.iter()
            .position(|msg| msg.id == floor.id)
            .map(|index| index + 1)
            // The floor's row may have been paged out; its timestamp still
            // says how far the client had read.
            .unwrap_or_else(|| {
                rows.iter()
                    .position(|msg| msg.ts > floor.ts)
                    .unwrap_or(rows.len())
            })
    });
    let start = server.max(local).unwrap_or(0).min(rows.len());
    rows[start..]
        .iter()
        .find(|msg| !msg.mine && !msg.notice)
        .map(|msg| msg.id.clone())
}

/// The read position implied by the mock inbox's unread count: the row just
/// before the newest `unread` received messages.
///
/// The mock has no server read marker, so this is how its `Chat::unread`
/// becomes a boundary. An empty id means "before the first row" (the whole
/// page is unread); `None` only when the page has no received message at all.
pub fn mock_read_through(rows: &[Msg], unread: u32) -> Option<String> {
    if unread == 0 {
        // Everything loaded is read: the boundary is the newest row.
        return ReadFloor::newest(rows).map(|floor| floor.id);
    }
    let mut left = unread as usize;
    for (index, msg) in rows.iter().enumerate().rev() {
        if msg.id == MARKER_ID || msg.notice || msg.mine {
            continue;
        }
        left -= 1;
        if left == 0 {
            return Some(if index == 0 {
                String::new()
            } else {
                rows[index - 1].id.clone()
            });
        }
    }
    // Fewer received rows than the count: the whole page is unread.
    Some(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, ts: i64, mine: bool) -> Msg {
        Msg::new(id, if mine { "You" } else { "Maya" }, id, mine, ts)
    }

    fn notice(id: &str, ts: i64) -> Msg {
        let mut msg = msg(id, ts, false);
        msg.notice = true;
        msg
    }

    #[test]
    fn the_server_position_picks_the_first_received_row_after_it() {
        let rows = vec![
            msg("a", 10, false),
            msg("b", 20, false),
            msg("c", 30, false),
        ];
        assert_eq!(anchor(&rows, Some("a"), None).as_deref(), Some("b"));
        assert_eq!(anchor(&rows, Some("c"), None), None);
        assert_eq!(anchor(&rows, None, None), None);
    }

    #[test]
    fn the_later_of_the_server_position_and_the_local_floor_wins() {
        let rows = vec![
            msg("a", 10, false),
            msg("b", 20, false),
            msg("c", 30, false),
        ];
        let floor_b = ReadFloor {
            id: "b".into(),
            ts: 20,
        };
        assert_eq!(
            anchor(&rows, Some("a"), Some(&floor_b)).as_deref(),
            Some("c")
        );
        assert_eq!(anchor(&rows, Some("a"), None).as_deref(), Some("b"));
        // The floor beyond the page: everything loaded is read.
        let floor_newer = ReadFloor {
            id: "gone".into(),
            ts: 40,
        };
        assert_eq!(anchor(&rows, Some("a"), Some(&floor_newer)), None);
        // The floor's row was paged out but its timestamp still applies.
        let floor_mid = ReadFloor {
            id: "gone".into(),
            ts: 20,
        };
        assert_eq!(
            anchor(&rows, Some("a"), Some(&floor_mid)).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn own_messages_and_notices_are_never_the_anchor() {
        let rows = vec![
            msg("a", 10, false),
            msg("m", 20, true),
            notice("n", 25),
            msg("b", 30, false),
        ];
        assert_eq!(anchor(&rows, Some("a"), None).as_deref(), Some("b"));
        // Our own row is not "new", so a server boundary on it still finds b.
        assert_eq!(anchor(&rows, Some("m"), None).as_deref(), Some("b"));
    }

    #[test]
    fn the_floor_is_the_newest_row_but_not_the_marker() {
        let mut rows = vec![msg("a", 10, false), msg("b", 20, false), marker_row()];
        assert_eq!(
            ReadFloor::newest(&rows),
            Some(ReadFloor {
                id: "b".into(),
                ts: 20
            })
        );
        rows.clear();
        rows.push(marker_row());
        assert_eq!(ReadFloor::newest(&rows), None);
    }

    #[test]
    fn the_mock_unread_count_names_the_first_of_its_newest_rows() {
        let rows = vec![
            msg("a", 10, false),
            msg("b", 20, false),
            msg("c", 30, false),
        ];
        assert_eq!(mock_read_through(&rows, 0).as_deref(), Some("c"));
        assert_eq!(mock_read_through(&rows, 1).as_deref(), Some("b"));
        assert_eq!(mock_read_through(&rows, 2).as_deref(), Some("a"));
        // The first row itself is unread: the boundary is before the page.
        assert_eq!(mock_read_through(&rows, 3), Some(String::new()));
        assert_eq!(mock_read_through(&rows, 9), Some(String::new()));
        // Own rows do not count toward the received unread count.
        let with_own = vec![msg("a", 10, false), msg("m", 15, true), msg("b", 20, false)];
        assert_eq!(mock_read_through(&with_own, 1).as_deref(), Some("m"));
        // Fewer received rows than the count: the page starts unread.
        assert_eq!(mock_read_through(&with_own, 2), Some(String::new()));
    }

    #[test]
    fn clearing_is_sticky() {
        let mut divider = Divider::new("b");
        assert_eq!(divider.anchor(), "b");
        assert!(!divider.is_cleared());
        divider.clear();
        assert!(divider.is_cleared());
        // A cloned visit keeps the clear.
        assert!(divider.clone().is_cleared());
    }
}
