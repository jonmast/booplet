//! Incremental timeline diffs over *visible rows*.
//!
//! matrix-sdk-ui hands the backend a stream of `VectorDiff`s over its item
//! vector, which includes hidden items (date dividers, send-status reports,
//! state events). The foundation re-mapped the whole page after every batch and
//! sent a `TimelineReset`, which rebuilt every bubble in the UI.
//!
//! [`TimelineWindow`] mirrors the source vector one slot at a time and reports
//! only what the view must change: insert a run of rows at a visible index,
//! remove a run, update one row, or patch a delivery tick. Applying those
//! changes to `Vec<Msg>` is equivalent to re-mapping the page — the unit test at
//! the bottom asserts exactly that over a mixed sequence.

use std::collections::HashMap;

use crate::live_map::{EventInput, Kind, MapContext, map_event, merge_tick};
use crate::model::{Msg, Tick};

/// A structural diff over a source vector. Mirrors `eyeball_im::VectorDiff` so
/// the live adapter can convert one into the other; kept plain so the window is
/// testable without matrix-sdk.
#[derive(Clone, Debug)]
pub enum SourceDiff<T> {
    Append { values: Vec<T> },
    Clear,
    PushFront { value: T },
    PushBack { value: T },
    PopFront,
    PopBack,
    Insert { index: usize, value: T },
    Set { index: usize, value: T },
    Remove { index: usize },
    Truncate { length: usize },
    Reset { values: Vec<T> },
}

/// One change the view applies to its row list.
#[derive(Clone, Debug, PartialEq)]
pub enum TimelineChange {
    /// A new page, a cache repair or a clear: replace the list.
    Replace(Vec<Msg>),
    /// `rows` are inserted before the visible row at `at` (append is
    /// `at == len`; a prepended page is `at == 0`).
    Insert { at: usize, rows: Vec<Msg> },
    /// `len` rows are removed starting at visible index `at`.
    Remove { at: usize, len: usize },
    /// The row at `at` changed in place (an edit, a redaction, new reactions).
    Update { at: usize, msg: Msg },
    /// A send-status report for a row that is already on screen.
    Tick { event_id: String, tick: Tick },
}

struct Slot {
    msg: Option<Msg>,
    event_id: Option<String>,
    /// Creation order. Equal timestamps keep arrival order, and an update to a
    /// row keeps its place among its timestamp peers.
    seq: u64,
    /// The timestamp of the event a timestamp-less virtual item precedes
    /// (matrix-sdk's "Beginning of conversation" notice), so it stays at its
    /// source position instead of sorting as epoch zero. `i64::MAX` when
    /// nothing visible follows it.
    ceiling: i64,
    /// Sent by this account, even when the row is a notice (a membership event
    /// we sent maps to a notice and does not carry `Msg::mine`).
    own: bool,
    /// matrix-sdk's "New messages" virtual item. It is not drawn at its source
    /// position; the window places [`crate::live_map::read_marker_row`] against
    /// the visible rows instead.
    read_marker: bool,
}

impl Slot {
    fn hidden(seq: u64) -> Slot {
        Slot {
            msg: None,
            event_id: None,
            seq,
            ceiling: i64::MAX,
            own: false,
            read_marker: false,
        }
    }

    /// The display key: timestamp first, arrival order as the stable tie-break.
    fn sort_key(&self) -> (i64, u64) {
        match &self.msg {
            // A virtual item has no `origin_server_ts`; its source position is
            // what says where it belongs. Rank it just before the event it
            // precedes (rank 0 sorts before every real row, whose seq starts at
            // 1), so the "New messages" marker neither jumps to the top nor
            // runs ahead of a late row that belongs after it.
            Some(msg) if msg.notice && msg.ts <= 0 => (self.ceiling, 0),
            Some(msg) => (msg.ts, self.seq),
            None => (i64::MAX, self.seq),
        }
    }
}

/// The open room's mapped page plus the source-vector mirror that makes
/// incremental diffs exact.
///
/// `slots` stays in matrix-sdk's source order: every `Set`/`Remove` index refers
/// to it, and re-ordering the mirror would silently retarget those diffs.
/// `order` is the *display* order (slot indices sorted by timestamp), and every
/// [`TimelineChange`] index is a position in it. A bridge replay therefore
/// inserts an older row in the middle of the screen without disturbing the
/// source indices a later edit or redaction arrives with.
pub struct TimelineWindow {
    ctx: MapContext,
    statuses: HashMap<String, Tick>,
    slots: Vec<Slot>,
    order: Vec<usize>,
    next_seq: u64,
    /// Where the "New messages" divider sits in the displayed rows, when it is
    /// shown. `order` and every `TimelineChange` index are marker-free: the
    /// divider is an overlay placed just above the first unread row, so it
    /// cannot be frozen at a source position or at a fixed timestamp ceiling.
    marker_at: Option<usize>,
}

impl TimelineWindow {
    pub fn new(ctx: MapContext) -> TimelineWindow {
        TimelineWindow {
            ctx,
            statuses: HashMap::new(),
            slots: Vec::new(),
            order: Vec::new(),
            next_seq: 0,
            marker_at: None,
        }
    }

    /// Map a full source page. Returns the window (for later diffs) and the
    /// visible rows for the first paint, in display order.
    pub fn from_inputs(
        ctx: MapContext,
        inputs: impl IntoIterator<Item = EventInput>,
    ) -> (TimelineWindow, Vec<Msg>) {
        let mut window = TimelineWindow::new(ctx);
        for input in inputs {
            // The ceiling of a virtual item is only known once the whole page
            // exists; `rebuild_order` fills it in below.
            let (slot, _) = window.slot_for(&input);
            window.slots.push(slot);
        }
        window.rebuild_order();
        window.marker_at = window.desired_marker_at();
        let rows = window.rows();
        (window, rows)
    }

    pub fn rows(&self) -> Vec<Msg> {
        let mut rows: Vec<Msg> = self
            .order
            .iter()
            .filter_map(|&index| self.slots[index].msg.clone())
            .collect();
        if let Some(at) = self.marker_at {
            rows.insert(at.min(rows.len()), crate::live_map::read_marker_row());
        }
        rows
    }

    /// Borrow the visible rows, for a caller that only inspects them (the live
    /// adapter asks which replies still need their quote details).
    pub fn msgs(&self) -> impl Iterator<Item = &Msg> {
        self.order
            .iter()
            .filter_map(|&index| self.slots[index].msg.as_ref())
    }

    /// How many rows the view is showing.
    pub fn visible_len(&self) -> usize {
        self.order.len()
    }

    /// How many source items the mirror holds (visible + hidden).
    pub fn source_len(&self) -> usize {
        self.slots.len()
    }

    pub fn tick_for(&self, event_id: &str) -> Option<Tick> {
        self.statuses.get(event_id).copied()
    }

    /// Apply one source diff, returning the visible-row changes it caused.
    pub fn apply(&mut self, diff: SourceDiff<EventInput>) -> Vec<TimelineChange> {
        let mut out = Vec::new();
        match diff {
            SourceDiff::Append { values } => {
                for value in values {
                    let index = self.slots.len();
                    self.push_slot(index, value, &mut out);
                }
            }
            SourceDiff::PushBack { value } => {
                let index = self.slots.len();
                self.push_slot(index, value, &mut out);
            }
            SourceDiff::PushFront { value } => {
                self.push_slot(0, value, &mut out);
            }
            SourceDiff::Insert { index, value } => {
                let index = index.min(self.slots.len());
                self.push_slot(index, value, &mut out);
            }
            SourceDiff::Set { index, value } => {
                if index >= self.slots.len() {
                    return self.apply(SourceDiff::PushBack { value });
                }
                let was_visible = self.slots[index].msg.is_some();
                let old_pos = self.display_pos(index);
                let old_key = self.slots[index].sort_key();
                let seq = self.slots[index].seq;
                let (mut slot, change) = self.slot_for(&value);
                // The same source item updated: it keeps its arrival rank.
                slot.seq = seq;
                slot.ceiling = self.ceiling_from(index + 1);
                let now_visible = slot.msg.is_some();
                let msg = slot.msg.clone();
                self.slots[index] = slot;
                let new_key = self.slots[index].sort_key();
                match (was_visible, now_visible) {
                    (true, true) => {
                        if let (Some(pos), Some(msg)) = (old_pos, msg) {
                            if old_key == new_key {
                                out.push(TimelineChange::Update { at: pos, msg });
                            } else {
                                // The timestamp moved the row: take it out of
                                // the display list and slot it back in at its
                                // new time.
                                self.order.remove(pos);
                                let at = self.insert_ordered(index);
                                if at == pos {
                                    out.push(TimelineChange::Update { at, msg });
                                } else {
                                    out.push(TimelineChange::Remove { at: pos, len: 1 });
                                    push_insert(&mut out, at, msg);
                                }
                            }
                        }
                    }
                    (false, true) => {
                        if let Some(msg) = msg {
                            let at = self.insert_ordered(index);
                            push_insert(&mut out, at, msg);
                        }
                    }
                    (true, false) => {
                        if let Some(pos) = old_pos {
                            self.order.remove(pos);
                            out.push(TimelineChange::Remove { at: pos, len: 1 });
                        }
                    }
                    _ => {}
                }
                out.extend(change);
            }
            SourceDiff::Remove { index } => {
                if let Some(at) = self.remove_slot(index) {
                    out.push(TimelineChange::Remove { at, len: 1 });
                }
            }
            SourceDiff::PopFront => {
                if !self.slots.is_empty()
                    && let Some(at) = self.remove_slot(0)
                {
                    out.push(TimelineChange::Remove { at, len: 1 });
                }
            }
            SourceDiff::PopBack => {
                if !self.slots.is_empty()
                    && let Some(at) = self.remove_slot(self.slots.len() - 1)
                {
                    out.push(TimelineChange::Remove { at, len: 1 });
                }
            }
            SourceDiff::Truncate { length } => {
                let length = length.min(self.slots.len());
                let mut positions: Vec<usize> = self
                    .order
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| **slot >= length)
                    .map(|(pos, _)| pos)
                    .collect();
                self.slots.truncate(length);
                self.order.retain(|&slot| slot < length);
                // Descending, so each `Remove` index is still valid in the
                // view after the runs below it are gone.
                positions.sort_unstable();
                let mut k = positions.len();
                while k > 0 {
                    let last = positions[k - 1];
                    let mut first = last;
                    k -= 1;
                    while k > 0 && positions[k - 1] + 1 == first {
                        first = positions[k - 1];
                        k -= 1;
                    }
                    out.push(TimelineChange::Remove {
                        at: first,
                        len: last - first + 1,
                    });
                }
            }
            SourceDiff::Clear => {
                self.slots.clear();
                self.order.clear();
                self.marker_at = None;
                out.push(TimelineChange::Replace(Vec::new()));
            }
            SourceDiff::Reset { values } => {
                self.slots.clear();
                self.order.clear();
                for value in values {
                    let (slot, _) = self.slot_for(&value);
                    self.slots.push(slot);
                }
                self.rebuild_order();
                // The replacement page carries the divider too; compute its
                // overlay index before `rows()` builds that page.
                self.marker_at = self.desired_marker_at();
                out.push(TimelineChange::Replace(self.rows()));
            }
        }
        self.reconcile_marker(&mut out);
        out
    }

    /// Insert one source item at `index` and place its visible row by time.
    fn push_slot(&mut self, index: usize, value: EventInput, out: &mut Vec<TimelineChange>) {
        let (mut slot, change) = self.slot_for(&value);
        // An insert at `index` shifts the item now there to `index + 1`, so the
        // new row's ceiling starts at `index`, not after it.
        slot.ceiling = self.ceiling_from(index);
        if index < self.slots.len() {
            self.slots.insert(index, slot);
            for pos in &mut self.order {
                if *pos >= index {
                    *pos += 1;
                }
            }
        } else {
            self.slots.push(slot);
        }
        if let Some(msg) = self.slots[index].msg.clone() {
            let at = self.insert_ordered(index);
            push_insert(out, at, msg);
        }
        out.extend(change);
    }

    /// The timestamp of the first visible event from `start`: a virtual item
    /// sits just before it. `i64::MAX` when nothing visible follows.
    fn ceiling_from(&self, start: usize) -> i64 {
        self.slots[start.min(self.slots.len())..]
            .iter()
            .find_map(|slot| slot.msg.as_ref().filter(|msg| msg.ts > 0).map(|msg| msg.ts))
            .unwrap_or(i64::MAX)
    }

    /// Place a visible slot in the display list; returns its visible index.
    fn insert_ordered(&mut self, index: usize) -> usize {
        let key = self.slots[index].sort_key();
        let at = self
            .order
            .partition_point(|&slot| self.slots[slot].sort_key() <= key);
        self.order.insert(at, index);
        at
    }

    /// Where a source slot sits in the display list (`None` if hidden).
    fn display_pos(&self, index: usize) -> Option<usize> {
        self.order.iter().position(|&slot| slot == index)
    }

    /// Remove a source slot and return the visible index it occupied.
    fn remove_slot(&mut self, index: usize) -> Option<usize> {
        if index >= self.slots.len() {
            return None;
        }
        let at = self.display_pos(index);
        self.slots.remove(index);
        if let Some(at) = at {
            self.order.remove(at);
        }
        for pos in &mut self.order {
            if *pos > index {
                *pos -= 1;
            }
        }
        at
    }

    fn rebuild_order(&mut self) {
        // A full page arrives oldest-first with the virtual items already in
        // place; their ceiling is only known once every slot exists.
        for index in 0..self.slots.len() {
            let timestampless = self.slots[index]
                .msg
                .as_ref()
                .is_some_and(|msg| msg.notice && msg.ts <= 0);
            if timestampless {
                self.slots[index].ceiling = self.ceiling_from(index + 1);
            }
        }
        self.order.clear();
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.msg.is_some() {
                self.order.push(index);
            }
        }
        let slots = &self.slots;
        self.order.sort_by_key(|&index| slots[index].sort_key());
    }

    /// Map one source item into its slot, recording a send-status report and
    /// patching the row it targets.
    fn slot_for(&mut self, input: &EventInput) -> (Slot, Option<TimelineChange>) {
        if let Kind::SendStatus { target, tick } = &input.kind {
            let merged = match self.statuses.get(target) {
                Some(old) => merge_tick(*old, *tick),
                None => *tick,
            };
            self.statuses.insert(target.clone(), merged);
            let patched = self
                .slots
                .iter_mut()
                .rev()
                .find(|slot| slot.event_id.as_deref() == Some(target.as_str()))
                .and_then(|slot| slot.msg.as_mut())
                .map(|msg| msg.tick = merged)
                .is_some();
            let change = patched.then(|| TimelineChange::Tick {
                event_id: target.clone(),
                tick: merged,
            });
            return (Slot::hidden(self.next_seq()), change);
        }
        let seq = self.next_seq();
        if matches!(input.kind, Kind::ReadMarker) {
            // Not a visible row: the window places one divider itself, above
            // the first unread row, so the source position cannot pin it.
            let slot = Slot {
                read_marker: true,
                ..Slot::hidden(seq)
            };
            return (slot, None);
        }
        let mapped = map_event(input, &self.ctx, &self.statuses);
        match mapped.row {
            Some(msg) => (
                Slot {
                    event_id: Some(input.event_id.clone()),
                    msg: Some(msg),
                    seq,
                    ceiling: i64::MAX,
                    own: input.own,
                    read_marker: false,
                },
                None,
            ),
            None => (
                Slot::hidden(seq),
                mapped
                    .tick
                    .map(|(event_id, tick)| TimelineChange::Tick { event_id, tick }),
            ),
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    /// The display index where the divider belongs: just above the first
    /// visible row that this account did not send, after the read position.
    ///
    /// matrix-sdk's virtual read-marker item only says *where the server's
    /// fully-read event was in the source vector*. That position is not a
    /// display position: the events after it can be delivery reports (never
    /// drawn) or our own messages (always read). Anchoring on it left the
    /// divider at the visible bottom with nothing below it (booplet-clu) and,
    /// once a newer own message arrived below it, above a row the user had
    /// already read (booplet-jyi).
    ///
    /// Sending is the strongest local signal that everything up to that row has
    /// been seen, so our own visible rows advance the boundary too. Nothing is
    /// written: this is a view of the server's read position, not a receipt.
    fn desired_marker_at(&self) -> Option<usize> {
        let marker = self.slots.iter().rposition(|slot| slot.read_marker)?;
        let boundary = self
            .slots
            .iter()
            .enumerate()
            .skip(marker)
            .filter(|(_, slot)| slot.own && slot.msg.is_some())
            .map(|(index, _)| index)
            .next_back()
            .unwrap_or(marker);
        let first_unread = self
            .slots
            .iter()
            .enumerate()
            .skip(boundary + 1)
            .find(|(_, slot)| slot.msg.is_some() && !slot.own)
            .map(|(index, _)| index)?;
        self.display_pos(first_unread)
    }

    /// Keep the divider overlay in step with the rows just changed.
    ///
    /// The change list was built in marker-free coordinates, so the marker row
    /// is taken out of the view first, the changes are applied, and the marker
    /// is put back at its new index. Otherwise a row inserted below the marker
    /// would splice in at a visible index that still counts the marker.
    fn reconcile_marker(&mut self, out: &mut Vec<TimelineChange>) {
        let desired = self.desired_marker_at();
        if desired == self.marker_at {
            return;
        }
        let previous = self.marker_at;
        self.marker_at = desired;
        if let Some(at) = previous {
            out.insert(0, TimelineChange::Remove { at, len: 1 });
        }
        if let Some(at) = desired {
            out.push(TimelineChange::Insert {
                at,
                rows: vec![crate::live_map::read_marker_row()],
            });
        }
    }
}

/// Append one row to a trailing `Insert` when it continues the same run, so an
/// append batch is still one change for the view.
fn push_insert(out: &mut Vec<TimelineChange>, at: usize, msg: Msg) {
    if let Some(TimelineChange::Insert { at: first, rows }) = out.last_mut()
        && *first + rows.len() == at
    {
        rows.push(msg);
        return;
    }
    out.push(TimelineChange::Insert {
        at,
        rows: vec![msg],
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_map::SendState;
    use crate::model::Network;
    use serde_json::json;

    fn ctx() -> MapContext {
        MapContext::new("@me:beeper.com", Network::WhatsApp)
    }

    fn text(id: &str, body: &str, own: bool) -> EventInput {
        EventInput {
            event_id: id.into(),
            sender_id: if own {
                "@me:beeper.com".into()
            } else {
                "@maya:beeper.com".into()
            },
            sender_name: Some("Maya".into()),
            avatar_url: None,
            own,
            timestamp_ms: 1_700_000_000_000,
            kind: Kind::Message {
                content: json!({"msgtype": "m.text", "body": body}),
                edited: false,
            },
            send_state: SendState::Sent,
            read_by_others: false,
            reactions: Vec::new(),
            reply: None,
        }
    }

    /// A message at an explicit second, for the ordering tests (`text` pins
    /// every row to one timestamp so grouping is not what is under test).
    fn at(id: &str, ts: i64) -> EventInput {
        let mut input = text(id, id, false);
        input.timestamp_ms = ts * 1_000;
        input
    }

    fn sending(id: &str, ts: i64) -> EventInput {
        let mut input = at(id, ts);
        input.own = true;
        input.sender_id = "@me:beeper.com".into();
        input.send_state = SendState::NotSentYet;
        input
    }

    /// An own message that the server has accepted (no longer a local echo).
    fn sent(id: &str, ts: i64) -> EventInput {
        let mut input = at(id, ts);
        input.own = true;
        input.sender_id = "@me:beeper.com".into();
        input
    }

    fn read_marker() -> EventInput {
        let mut input = at("marker", 0);
        input.kind = Kind::ReadMarker;
        input
    }

    /// A `com.beeper.message_send_status` report: a bridge event that maps to
    /// no visible row.
    fn send_status(id: &str, target: &str, ts: i64) -> EventInput {
        let mut input = at(id, ts);
        input.sender_id = "@whatsapp_bridge:beeper.com".into();
        input.kind = Kind::SendStatus {
            target: target.into(),
            tick: Tick::Sent,
        };
        input
    }

    /// Apply a change list to a plain row vector, exactly as the UI does.
    fn apply_changes(rows: &mut Vec<Msg>, changes: &[TimelineChange]) {
        for change in changes {
            match change {
                TimelineChange::Replace(next) => *rows = next.clone(),
                TimelineChange::Insert { at, rows: new } => {
                    let at = (*at).min(rows.len());
                    rows.splice(at..at, new.iter().cloned());
                }
                TimelineChange::Remove { at, len } => {
                    let end = (at + len).min(rows.len());
                    if *at < end {
                        rows.drain(*at..end);
                    }
                }
                TimelineChange::Update { at, msg } => {
                    if let Some(slot) = rows.get_mut(*at) {
                        *slot = msg.clone();
                    }
                }
                TimelineChange::Tick { event_id, tick } => {
                    if let Some(row) = rows.iter_mut().find(|row| &row.id == event_id) {
                        row.tick = *tick;
                    }
                }
            }
        }
    }

    fn ids(rows: &[Msg]) -> Vec<&str> {
        rows.iter().map(|row| row.id.as_str()).collect()
    }

    #[test]
    fn diffs_produce_the_same_rows_as_a_full_remap() {
        let initial = vec![
            text("$a", "a", false),
            text("$b", "b", false),
            text("$c", "c", true),
        ];
        let (mut window, first) = TimelineWindow::from_inputs(ctx(), initial);
        let mut shown = first.clone();
        assert_eq!(ids(&shown), ["$a", "$b", "$c"]);

        // A date divider (hidden) and a status report land in the source vector.
        let divider = EventInput {
            event_id: "divider".into(),
            sender_id: String::new(),
            sender_name: None,
            avatar_url: None,
            own: false,
            timestamp_ms: 1_700_000_000_000,
            kind: Kind::Hidden,
            send_state: SendState::None,
            read_by_others: false,
            reactions: Vec::new(),
            reply: None,
        };
        let status = EventInput {
            event_id: "$status1".into(),
            sender_id: "@me:beeper.com".into(),
            sender_name: None,
            avatar_url: None,
            own: false,
            timestamp_ms: 1_700_000_000_000,
            kind: Kind::SendStatus {
                target: "$c".into(),
                tick: Tick::Delivered,
            },
            send_state: SendState::None,
            read_by_others: false,
            reactions: Vec::new(),
            reply: None,
        };

        for diff in [
            SourceDiff::PushBack { value: divider },
            SourceDiff::PushBack {
                value: text("$d", "d", false),
            },
            SourceDiff::PushBack { value: status },
            // A bridge-late row sorts to the top; every source index below now
            // maps to a different visible index, which is exactly what the
            // following `Set`/`Remove` have to get right.
            SourceDiff::PushBack {
                value: at("$late", 1_699_999_000),
            },
            SourceDiff::Insert {
                index: 1,
                value: text("$a2", "a2", false),
            },
            SourceDiff::Set {
                index: 2,
                value: text("$a", "a, edited", false),
            },
            SourceDiff::Remove { index: 0 },
        ] {
            let changes = window.apply(diff);
            apply_changes(&mut shown, &changes);
            assert_eq!(shown, window.rows(), "visible diff and full map diverged");
        }
        assert_eq!(ids(&shown).first().copied(), Some("$late"));

        // The status report patched the on-screen row without re-sending it.
        assert_eq!(
            shown.iter().find(|row| row.id == "$c").map(|row| row.tick),
            Some(Tick::Delivered)
        );
        assert!(window.source_len() > window.visible_len());
    }

    #[test]
    fn append_coalesces_into_one_insert_at_the_end() {
        let (mut window, _) = TimelineWindow::from_inputs(ctx(), vec![text("$a", "a", false)]);
        let changes = window.apply(SourceDiff::Append {
            values: vec![
                text("$b", "b", false),
                text("$c", "c", false),
                text("$d", "d", false),
            ],
        });
        assert_eq!(
            changes,
            vec![TimelineChange::Insert {
                at: 1,
                rows: window.rows()[1..].to_vec(),
            }]
        );
    }

    /// A bridge replay/backfill delivers an event whose `origin_server_ts` is
    /// older than rows already on screen (the reported "17:37 above 17:36"
    /// shape). matrix-sdk appends it at the source tail; the visible list must
    /// still read in timestamp order.
    #[test]
    fn a_late_event_lands_in_timestamp_order() {
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![at("$a", 1_700_000_000), at("$b", 1_700_000_060)],
        );
        let mut shown = first.clone();

        // 17:36:30 arrives after 17:37.
        let changes = window.apply(SourceDiff::PushBack {
            value: at("$late", 1_700_000_030),
        });
        apply_changes(&mut shown, &changes);

        assert_eq!(ids(&window.rows()), ["$a", "$late", "$b"]);
        assert_eq!(shown, window.rows(), "the view and the map must agree");
        let ts: Vec<i64> = shown.iter().map(|row| row.ts).collect();
        assert!(
            ts.windows(2).all(|pair| pair[0] <= pair[1]),
            "no descending pair may be drawn: {ts:?}"
        );
    }

    /// The same shape across a day boundary: a late row from yesterday joins
    /// yesterday's block instead of starting a second "Yesterday" section below
    /// today.
    #[test]
    fn a_late_row_from_an_earlier_day_joins_its_block() {
        let day = 1_700_006_400_i64.div_euclid(86_400);
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$y1", day * 86_400),
                at("$y2", day * 86_400 + 60),
                at("$today", (day + 1) * 86_400),
            ],
        );
        let mut shown = first;

        let changes = window.apply(SourceDiff::PushBack {
            value: at("$late", day * 86_400 + 30),
        });
        apply_changes(&mut shown, &changes);

        assert_eq!(ids(&shown), ["$y1", "$late", "$y2", "$today"]);
        // One divider per local day, on its first row: yesterday once, today once.
        let days: Vec<bool> = (0..shown.len())
            .map(|index| {
                let previous = shown[..index].iter().rev().find(|row| !row.notice);
                previous.is_none_or(|prev| prev.day != shown[index].day)
            })
            .collect();
        assert_eq!(days, [true, false, false, true]);
    }

    /// The risk in re-ordering the visible list: later `Set`/`Remove` indices
    /// are matrix-sdk's *source* indices. They must keep addressing the same
    /// source item after a row was slotted in earlier.
    #[test]
    fn later_set_and_remove_indices_stay_on_their_source_item() {
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$a", 1_700_000_100),
                at("$b", 1_700_000_160),
                at("$c", 1_700_000_220),
            ],
        );
        let mut shown = first;

        // Source index 1 is $b; the late row lands above it.
        let changes = window.apply(SourceDiff::PushBack {
            value: at("$late", 1_700_000_130),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$late", "$b", "$c"]);

        // Set source index 1 ($b) edits it in place: the visible index is 2 now,
        // not the source index.
        let changes = window.apply(SourceDiff::Set {
            index: 1,
            value: at("$b", 1_700_000_160),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$late", "$b", "$c"]);
        assert_eq!(shown, window.rows());

        // Set source index 3 ($late) to a newer timestamp: the row moves below
        // $c, and the change list still leaves the view equal to the map.
        let mut moved = at("$late", 1_700_000_300);
        moved.kind = Kind::Message {
            content: json!({"msgtype": "m.text", "body": "moved"}),
            edited: true,
        };
        let changes = window.apply(SourceDiff::Set {
            index: 3,
            value: moved,
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$b", "$c", "$late"]);
        assert_eq!(shown, window.rows());

        // Remove source index 1 ($b): visible index 1.
        let changes = window.apply(SourceDiff::Remove { index: 1 });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$c", "$late"]);
        assert_eq!(shown, window.rows());
    }

    /// Equal timestamps keep arrival order; a late same-second row goes after
    /// the rows already drawn rather than jumping over them.
    #[test]
    fn equal_timestamps_keep_arrival_order() {
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![at("$a", 1_700_000_000), at("$b", 1_700_000_000)],
        );
        let mut shown = first;
        let changes = window.apply(SourceDiff::PushBack {
            value: at("$c", 1_700_000_000),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$b", "$c"]);
    }

    /// A local echo is pending at the tail; an older remote row slots above it
    /// and the pending send stays the last row until its remote echo arrives.
    #[test]
    fn a_pending_send_stays_at_the_bottom_when_an_older_row_arrives() {
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![at("$a", 1_700_000_000), sending("~!local", 1_700_000_060)],
        );
        let mut shown = first;
        assert_eq!(ids(&shown), ["$a", "~!local"]);

        let changes = window.apply(SourceDiff::PushBack {
            value: at("$late", 1_700_000_030),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$late", "~!local"]);
        assert_eq!(shown, window.rows());
    }

    /// matrix-sdk's virtual items ("New messages", "Beginning of conversation")
    /// carry no `origin_server_ts` (zero). Their place is the source position
    /// between two events, not the top of the room.
    #[test]
    fn a_timestampless_notice_keeps_its_place_in_the_source_order() {
        let mut marker = at("virtual:read-marker", 0);
        marker.kind = Kind::ReadMarker;
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![at("$a", 1_700_000_000), marker, at("$b", 1_700_000_060)],
        );
        let mut shown = first;
        assert_eq!(ids(&shown), ["$a", "virtual:read-marker", "$b"]);

        let changes = window.apply(SourceDiff::PushBack {
            value: at("$late", 1_700_000_030),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(
            ids(&shown),
            ["$a", "$late", "virtual:read-marker", "$b"],
            "the marker stays between the rows it arrived between"
        );
        assert_eq!(shown, window.rows());

        // The marker can also arrive by `Insert` (a read receipt advanced
        // mid-page): it belongs above the event that follows it, not at the end.
        let mut inserted = at("virtual:read-marker", 0);
        inserted.kind = Kind::ReadMarker;
        let (mut window, shown) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$a", 1_700_000_000),
                at("$b", 1_700_000_060),
                at("$c", 1_700_000_120),
            ],
        );
        assert_eq!(ids(&shown), ["$a", "$b", "$c"]);
        let changes = window.apply(SourceDiff::Insert {
            index: 2,
            value: inserted,
        });
        assert_eq!(
            ids(&window.rows()),
            ["$a", "$b", "virtual:read-marker", "$c"]
        );
        assert!(!changes.is_empty());
    }

    /// booplet-clu: matrix-sdk inserts the read marker before the first event
    /// after the fully-read one. That event is often a
    /// `com.beeper.message_send_status` report, which this client maps to no
    /// row, so the divider had nothing visible below it and sat at the bottom.
    #[test]
    fn a_marker_with_only_hidden_rows_below_it_is_not_drawn() {
        let (window, rows) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$a", 1_700_000_000),
                read_marker(),
                send_status("$status", "$a", 1_700_000_000),
            ],
        );
        assert_eq!(ids(&rows), ["$a"], "no divider with nothing visible below");
        assert_eq!(window.visible_len(), 1);
    }

    /// The same shape as booplet-clu, reached through a send: the SDK appends
    /// the echo and then its delivery report after the read marker's source
    /// position. The divider must not reappear at the bottom.
    #[test]
    fn sending_a_message_does_not_leave_a_marker_at_the_bottom() {
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$a", 1_700_000_000),
                read_marker(),
                send_status("$status", "$a", 1_700_000_000),
            ],
        );
        let mut shown = first;
        for diff in [
            SourceDiff::PushBack {
                value: sent("$m", 1_700_000_060),
            },
            SourceDiff::PushBack {
                value: send_status("$status2", "$m", 1_700_000_060),
            },
        ] {
            let changes = window.apply(diff);
            apply_changes(&mut shown, &changes);
            assert_eq!(shown, window.rows(), "the view and the map must agree");
        }
        assert_eq!(ids(&shown), ["$a", "$m"]);
    }

    /// booplet-jyi: the marker used to sort by a fixed timestamp ceiling, so
    /// every row newer than the ceiling (including our own just-sent, therefore
    /// read, message) landed below it. It must instead sit above the first
    /// unread row, and a send of ours must never move it below our own row.
    #[test]
    fn a_newer_sent_row_never_sits_below_the_marker() {
        let (mut window, first) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$a", 1_700_000_000),
                read_marker(),
                at("$b", 1_700_000_060),
            ],
        );
        let mut shown = first;
        assert_eq!(ids(&shown), ["$a", "virtual:read-marker", "$b"]);

        // Replying means the user has seen everything so far; nothing newer
        // has arrived, so no divider belongs on screen at all.
        let changes = window.apply(SourceDiff::PushBack {
            value: sent("$m", 1_700_000_120),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(
            ids(&shown),
            ["$a", "$b", "$m"],
            "the divider must not drift above our own read message"
        );
        assert_eq!(shown, window.rows());

        // A message that really is newer than the read position gets the
        // divider directly above it, below our own row.
        let changes = window.apply(SourceDiff::PushBack {
            value: at("$c", 1_700_000_180),
        });
        apply_changes(&mut shown, &changes);
        assert_eq!(ids(&shown), ["$a", "$b", "$m", "virtual:read-marker", "$c"]);
        assert_eq!(shown, window.rows());
    }

    /// Skipping hidden rows must not skip a visible one: the divider stays
    /// just above the first unread message even with a delivery report in
    /// between.
    #[test]
    fn a_marker_skips_hidden_rows_but_not_the_unread_message() {
        let (_window, rows) = TimelineWindow::from_inputs(
            ctx(),
            vec![
                at("$a", 1_700_000_000),
                read_marker(),
                send_status("$status", "$a", 1_700_000_000),
                at("$b", 1_700_000_060),
            ],
        );
        assert_eq!(
            ids(&rows),
            ["$a", "virtual:read-marker", "$b"],
            "the divider belongs above the message, not above the hidden report"
        );
    }

    #[test]
    fn a_status_before_its_message_is_applied_when_the_message_maps() {
        let status = EventInput {
            event_id: "$status".into(),
            sender_id: String::new(),
            sender_name: None,
            avatar_url: None,
            own: false,
            timestamp_ms: 0,
            kind: Kind::SendStatus {
                target: "$m".into(),
                tick: Tick::Delivered,
            },
            send_state: SendState::None,
            read_by_others: false,
            reactions: Vec::new(),
            reply: None,
        };
        let (window, rows) =
            TimelineWindow::from_inputs(ctx(), vec![status, text("$m", "hello", true)]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tick, Tick::Delivered);
        assert_eq!(window.visible_len(), 1);
    }

    #[test]
    fn redaction_keeps_the_reactions_it_was_given() {
        let mut input = text("$m", "hello", false);
        input.reactions = vec![crate::live_map::ReactionInput {
            emoji: "👍".into(),
            senders: vec!["@maya:beeper.com".into()],
        }];
        input.kind = Kind::Redacted;
        let (_window, rows) = TimelineWindow::from_inputs(ctx(), vec![input]);
        assert!(rows[0].redacted);
        assert_eq!(rows[0].reactions.len(), 1);
        assert_eq!(rows[0].reactions[0].count, 1);
    }
}
