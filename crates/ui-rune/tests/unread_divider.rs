#![cfg(not(feature = "live"))]

//! The "New messages" divider follows the user's rule: a message is only new
//! if it was unread when the chat loaded.
//!
//! * opening with unread rows puts the divider above the first unread one;
//! * rows arriving while the chat is open never create or move it;
//! * back-pagination leaves it on the same event;
//! * leaving and re-opening recomputes it against the server position and the
//!   client's local read floor;
//! * sending clears it, and it stays cleared for the visit.
//!
//! Backends are fakes: no session, no server, no receipt is ever sent.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use booplet_rune::unread_divider::MARKER_ID;
use booplet_rune::{AppState, app::AppMsg};
use booplet_ui_model::backend::{Backend, BackendEvent};
use booplet_ui_model::live_diff::TimelineChange;
use booplet_ui_model::model::{Chat, Msg, Network, Tick};
use rune::Tx;

/// A scripted backend. `live` selects the event-driven path (a page arrives as
/// `TimelineReadPosition` + `TimelineReset`); otherwise `open_chat` answers
/// synchronously like the mock.
struct Fake {
    live: bool,
    chats: RefCell<Vec<Chat>>,
    pages: RefCell<HashMap<String, Vec<Msg>>>,
    older: RefCell<HashMap<String, Vec<Msg>>>,
}

impl Fake {
    fn new(live: bool, chats: Vec<Chat>, pages: Vec<(&str, Vec<Msg>)>) -> Fake {
        Fake {
            live,
            chats: RefCell::new(chats),
            pages: RefCell::new(
                pages
                    .into_iter()
                    .map(|(id, rows)| (id.to_string(), rows))
                    .collect(),
            ),
            older: RefCell::new(HashMap::new()),
        }
    }
}

impl Backend for Fake {
    fn label(&self) -> &str {
        "fake"
    }

    fn is_live(&self) -> bool {
        self.live
    }

    fn can_send(&self) -> bool {
        !self.live
    }

    fn chats(&self) -> Vec<Chat> {
        self.chats.borrow().clone()
    }

    fn open_chat(&self, chat_id: &str) -> Vec<Msg> {
        self.pages
            .borrow()
            .get(chat_id)
            .cloned()
            .unwrap_or_default()
    }

    fn older(&self, chat_id: &str, _before_ts: i64, _limit: usize) -> Vec<Msg> {
        self.older.borrow_mut().remove(chat_id).unwrap_or_default()
    }

    fn send(&self, _chat_id: &str, _body: &str) -> bool {
        true
    }
}

fn chat(id: &str, name: &str, unread: u32) -> Chat {
    let mut chat = Chat::empty(id, name, Network::WhatsApp);
    chat.unread = unread;
    chat
}

fn msg(id: &str, ts: i64, mine: bool) -> Msg {
    let mut msg = Msg::new(id, if mine { "You" } else { "Maya" }, id, mine, ts);
    if mine {
        msg.tick = Tick::Sent;
    }
    msg
}

fn feed(state: &mut AppState, event: BackendEvent) {
    let mut tx = Tx::default();
    state.update(AppMsg::Backend(event), &mut tx);
}

fn open(state: &mut AppState, chat_id: &str, rows: Vec<Msg>, read_through: Option<&str>) {
    feed(
        state,
        BackendEvent::TimelineReadPosition {
            chat_id: chat_id.to_owned(),
            read_through: read_through.map(str::to_owned),
        },
    );
    feed(
        state,
        BackendEvent::TimelineReset {
            chat_id: chat_id.to_owned(),
            rows,
        },
    );
}

fn select(state: &mut AppState, chat_id: &str) {
    let mut tx = Tx::default();
    state.update(AppMsg::Select(chat_id.to_owned()), &mut tx);
}

fn ids(state: &AppState) -> Vec<&str> {
    state.timeline.iter().map(|msg| msg.id.as_str()).collect()
}

fn marker_at(state: &AppState) -> Option<usize> {
    state.timeline.iter().position(|msg| msg.id == MARKER_ID)
}

fn assert_divider_above(state: &AppState, event_id: &str) {
    let marker = marker_at(state).expect("the divider is on screen");
    assert_eq!(
        state.timeline.get(marker + 1).map(|msg| msg.id.as_str()),
        Some(event_id),
        "the divider sits directly above the first unread row"
    );
}

/// A live-shaped state with chats `A` (launch chat) and `B`. The page arrives
/// through the same events the real adapter sends.
fn live_state() -> AppState {
    let fake = Fake::new(
        true,
        vec![chat("A", "Alice", 0), chat("B", "Bob", 0)],
        vec![],
    );
    AppState::with_backend_for_test(Rc::new(fake), None)
}

#[test]
fn opening_with_unread_puts_the_divider_above_the_first_unread_row() {
    let mut state = live_state();
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
            msg("$c", 1_700_000_120, false),
        ],
        Some("$a"),
    );
    let ids = ids(&state);
    assert_eq!(&ids[..], ["$a", MARKER_ID, "$b", "$c"]);
    assert_divider_above(&state, "$b");
}

#[test]
fn an_empty_placeholder_page_does_not_freeze_the_divider() {
    // booplet-wm1: the live adapter publishes an empty page at once while a slow
    // history fetch runs, then prepends the real page. The placeholder must not
    // decide that the visit has no unread rows.
    let mut state = live_state();
    open(&mut state, "A", Vec::new(), Some("$a"));
    assert_eq!(marker_at(&state), None, "nothing to mark yet");

    feed(
        &mut state,
        BackendEvent::TimelineChanges {
            chat_id: "A".into(),
            changes: vec![TimelineChange::Insert {
                at: 0,
                rows: vec![
                    msg("$a", 1_700_000_000, false),
                    msg("$b", 1_700_000_060, false),
                    msg("$c", 1_700_000_120, false),
                ],
            }],
        },
    );
    assert_eq!(&ids(&state)[..], ["$a", MARKER_ID, "$b", "$c"]);
    assert_divider_above(&state, "$b");
}

#[test]
fn a_message_arriving_while_open_never_moves_or_creates_a_divider() {
    let mut state = live_state();
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
        ],
        Some("$a"),
    );
    assert_divider_above(&state, "$b");

    // A live arrival and a batch insert, both newer than the anchored row.
    feed(
        &mut state,
        BackendEvent::TimelineAppend {
            chat_id: "A".into(),
            msg: msg("$c", 1_700_000_120, false),
        },
    );
    feed(
        &mut state,
        BackendEvent::TimelineChanges {
            chat_id: "A".into(),
            changes: vec![TimelineChange::Insert {
                at: 4,
                rows: vec![msg("$d", 1_700_000_180, false)],
            }],
        },
    );
    assert_eq!(
        ids(&state),
        ["$a", MARKER_ID, "$b", "$c", "$d"],
        "arrivals stay below the divider and do not add another"
    );
    assert_eq!(
        state
            .timeline
            .iter()
            .filter(|msg| msg.id == MARKER_ID)
            .count(),
        1
    );
}

#[test]
fn back_pagination_leaves_the_divider_on_its_event() {
    let mut state = live_state();
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
        ],
        Some("$a"),
    );
    assert_divider_above(&state, "$b");

    feed(
        &mut state,
        BackendEvent::TimelinePrepend {
            chat_id: "A".into(),
            rows: vec![
                msg("$older", 1_699_998_000, false),
                msg("$old", 1_699_999_000, false),
            ],
        },
    );
    assert_divider_above(&state, "$b");
    assert_eq!(
        ids(&state),
        ["$older", "$old", "$a", MARKER_ID, "$b"],
        "older pages land above the divider"
    );
}

#[test]
fn reopening_with_nothing_new_has_no_divider() {
    let mut state = live_state();
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
            msg("$c", 1_700_000_120, false),
        ],
        Some("$a"),
    );
    assert_divider_above(&state, "$b");

    // Leaving commits the local read floor (newest shown: $c).
    select(&mut state, "B");
    select(&mut state, "A");
    // The server position is unchanged but the client has shown everything on
    // the page, so nothing was unread when the chat loaded.
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
            msg("$c", 1_700_000_120, false),
        ],
        Some("$a"),
    );
    assert_eq!(marker_at(&state), None);
    assert_eq!(ids(&state), ["$a", "$b", "$c"]);
}

#[test]
fn reopening_after_a_new_message_puts_the_divider_above_it() {
    let mut state = live_state();
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
        ],
        Some("$a"),
    );
    select(&mut state, "B");
    select(&mut state, "A");
    open(
        &mut state,
        "A",
        vec![
            msg("$a", 1_700_000_000, false),
            msg("$b", 1_700_000_060, false),
            msg("$c", 1_700_000_600, false),
        ],
        Some("$a"),
    );
    assert_divider_above(&state, "$c");
    assert_eq!(ids(&state), ["$a", "$b", MARKER_ID, "$c"]);
}

#[test]
fn sending_clears_the_divider_for_the_whole_visit() {
    let fake = Fake::new(
        false,
        vec![chat("A", "Alice", 2)],
        vec![(
            "A",
            vec![
                msg("$a", 1_700_000_000, false),
                msg("$b", 1_700_000_060, false),
                msg("$c", 1_700_000_120, false),
            ],
        )],
    );
    let mut state = AppState::with_backend_for_test(Rc::new(fake), None);
    // The mock's unread count is two: $b and $c were unread at load.
    assert_divider_above(&state, "$b");

    state.composer.text = "reply".into();
    let mut tx = Tx::default();
    state.update(AppMsg::Send, &mut tx);
    assert_eq!(marker_at(&state), None, "sending clears the divider");

    feed(
        &mut state,
        BackendEvent::TimelineAppend {
            chat_id: "A".into(),
            msg: msg("$d", 1_700_000_600, false),
        },
    );
    feed(
        &mut state,
        BackendEvent::TimelineChanges {
            chat_id: "A".into(),
            changes: vec![TimelineChange::Insert {
                at: 5,
                rows: vec![msg("$e", 1_700_000_660, false)],
            }],
        },
    );
    assert_eq!(
        marker_at(&state),
        None,
        "later arrivals must not bring the divider back"
    );
}

#[test]
fn the_local_floor_persists_across_a_restart() {
    let dir = std::env::temp_dir().join(format!(
        "booplet-divider-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let path = dir.join("ui-state.json");
    let page_a = vec![
        msg("$a", 1_700_000_000, false),
        msg("$b", 1_700_000_060, false),
        msg("$c", 1_700_000_120, false),
    ];
    let page_b = vec![msg("$d", 1_700_000_180, false)];

    let mut first = AppState::with_backend_for_test_at(
        Rc::new(Fake::new(
            false,
            vec![chat("A", "Alice", 2), chat("B", "Bob", 0)],
            vec![("A", page_a.clone()), ("B", page_b.clone())],
        )),
        path.clone(),
    );
    // The launch chat is A; two of its rows were unread.
    assert_divider_above(&first, "$b");

    // Leaving for B commits A's floor: the newest row this client showed.
    select(&mut first, "B");
    let floors = booplet_rune::app::load_read_floors_in(&path);
    let floor = floors.get("A").expect("A's floor is persisted");
    assert_eq!(floor.id, "$c");
    assert_eq!(floor.ts, 1_700_000_120);
    assert_eq!(
        booplet_rune::app::load_last_chat_in(&path).as_deref(),
        Some("B")
    );
    drop(first);

    // A restart opens B (the last chat); going back to A finds nothing new even
    // though the backend still reports two unread rows, because the floor says
    // this client already showed them.
    let mut again = AppState::with_backend_for_test_at(
        Rc::new(Fake::new(
            false,
            vec![chat("A", "Alice", 2), chat("B", "Bob", 0)],
            vec![("A", page_a), ("B", page_b)],
        )),
        path,
    );
    assert_eq!(again.selected, "B");
    select(&mut again, "A");
    assert_eq!(
        marker_at(&again),
        None,
        "a restart must not resurrect a divider for rows already shown"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
