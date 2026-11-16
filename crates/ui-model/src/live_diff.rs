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
}

impl Slot {
    fn hidden() -> Slot {
        Slot {
            msg: None,
            event_id: None,
        }
    }
}

/// The open room's mapped page plus the source-vector mirror that makes
/// incremental diffs exact.
pub struct TimelineWindow {
    ctx: MapContext,
    statuses: HashMap<String, Tick>,
    slots: Vec<Slot>,
    visible: usize,
}

impl TimelineWindow {
    pub fn new(ctx: MapContext) -> TimelineWindow {
        TimelineWindow {
            ctx,
            statuses: HashMap::new(),
            slots: Vec::new(),
            visible: 0,
        }
    }

    /// Map a full source page. Returns the window (for later diffs) and the
    /// visible rows for the first paint.
    pub fn from_inputs(
        ctx: MapContext,
        inputs: impl IntoIterator<Item = EventInput>,
    ) -> (TimelineWindow, Vec<Msg>) {
        let mut window = TimelineWindow::new(ctx);
        for input in inputs {
            let (slot, _) = window.slot_for(&input);
            if slot.msg.is_some() {
                window.visible += 1;
            }
            window.slots.push(slot);
        }
        let rows = window.rows();
        (window, rows)
    }

    pub fn rows(&self) -> Vec<Msg> {
        self.slots
            .iter()
            .filter_map(|slot| slot.msg.clone())
            .collect()
    }

    /// Borrow the visible rows, for a caller that only inspects them (the live
    /// adapter asks which replies still need their quote details).
    pub fn msgs(&self) -> impl Iterator<Item = &Msg> {
        self.slots.iter().filter_map(|slot| slot.msg.as_ref())
    }

    /// How many rows the view is showing.
    pub fn visible_len(&self) -> usize {
        self.visible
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
                let at = self.visible;
                let mut rows = Vec::new();
                let mut ticks = Vec::new();
                for value in values {
                    let (slot, change) = self.slot_for(&value);
                    if let Some(msg) = slot.msg.clone() {
                        rows.push(msg);
                    }
                    self.slots.push(slot);
                    if let Some(change) = change {
                        ticks.push(change);
                    }
                }
                self.visible += rows.len();
                if !rows.is_empty() {
                    out.push(TimelineChange::Insert { at, rows });
                }
                out.extend(ticks);
            }
            SourceDiff::PushBack { value } => {
                let at = self.visible;
                let (slot, change) = self.slot_for(&value);
                let msg = slot.msg.clone();
                self.slots.push(slot);
                if let Some(msg) = msg {
                    self.visible += 1;
                    out.push(TimelineChange::Insert {
                        at,
                        rows: vec![msg],
                    });
                }
                out.extend(change);
            }
            SourceDiff::PushFront { value } => {
                let (slot, change) = self.slot_for(&value);
                let msg = slot.msg.clone();
                self.slots.insert(0, slot);
                if let Some(msg) = msg {
                    self.visible += 1;
                    out.push(TimelineChange::Insert {
                        at: 0,
                        rows: vec![msg],
                    });
                }
                out.extend(change);
            }
            SourceDiff::Insert { index, value } => {
                let index = index.min(self.slots.len());
                let at = self.visible_before(index);
                let (slot, change) = self.slot_for(&value);
                let msg = slot.msg.clone();
                self.slots.insert(index, slot);
                if let Some(msg) = msg {
                    self.visible += 1;
                    out.push(TimelineChange::Insert {
                        at,
                        rows: vec![msg],
                    });
                }
                out.extend(change);
            }
            SourceDiff::Set { index, value } => {
                if index >= self.slots.len() {
                    return self.apply(SourceDiff::PushBack { value });
                }
                let at = self.visible_before(index);
                let was_visible = self.slots[index].msg.is_some();
                let (slot, change) = self.slot_for(&value);
                let msg = slot.msg.clone();
                self.slots[index] = slot;
                match (was_visible, msg) {
                    (true, Some(msg)) => out.push(TimelineChange::Update { at, msg }),
                    (false, Some(msg)) => {
                        self.visible += 1;
                        out.push(TimelineChange::Insert {
                            at,
                            rows: vec![msg],
                        });
                    }
                    (true, None) => {
                        self.visible = self.visible.saturating_sub(1);
                        out.push(TimelineChange::Remove { at, len: 1 });
                    }
                    (false, None) => {}
                }
                out.extend(change);
            }
            SourceDiff::Remove { index } => {
                if index < self.slots.len() {
                    let at = self.visible_before(index);
                    let removed = self.slots.remove(index);
                    if removed.msg.is_some() {
                        self.visible = self.visible.saturating_sub(1);
                        out.push(TimelineChange::Remove { at, len: 1 });
                    }
                }
            }
            SourceDiff::PopFront => {
                if let Some(removed) = self.slots.first().map(|s| s.msg.is_some()) {
                    self.slots.remove(0);
                    if removed {
                        self.visible = self.visible.saturating_sub(1);
                        out.push(TimelineChange::Remove { at: 0, len: 1 });
                    }
                }
            }
            SourceDiff::PopBack => {
                if let Some(removed) = self.slots.last().map(|s| s.msg.is_some()) {
                    self.slots.pop();
                    if removed {
                        self.visible = self.visible.saturating_sub(1);
                        out.push(TimelineChange::Remove {
                            at: self.visible,
                            len: 1,
                        });
                    }
                }
            }
            SourceDiff::Truncate { length } => {
                let length = length.min(self.slots.len());
                let at = self.visible_before(length);
                let removed = self.visible.saturating_sub(at);
                self.slots.truncate(length);
                self.visible = at;
                if removed > 0 {
                    out.push(TimelineChange::Remove { at, len: removed });
                }
            }
            SourceDiff::Clear => {
                self.slots.clear();
                self.visible = 0;
                out.push(TimelineChange::Replace(Vec::new()));
            }
            SourceDiff::Reset { values } => {
                self.slots.clear();
                self.visible = 0;
                for value in values {
                    let (slot, _) = self.slot_for(&value);
                    if slot.msg.is_some() {
                        self.visible += 1;
                    }
                    self.slots.push(slot);
                }
                out.push(TimelineChange::Replace(self.rows()));
            }
        }
        out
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
            return (Slot::hidden(), change);
        }
        let mapped = map_event(input, &self.ctx, &self.statuses);
        match mapped.row {
            Some(msg) => (
                Slot {
                    event_id: Some(input.event_id.clone()),
                    msg: Some(msg),
                },
                None,
            ),
            None => (
                Slot::hidden(),
                mapped
                    .tick
                    .map(|(event_id, tick)| TimelineChange::Tick { event_id, tick }),
            ),
        }
    }

    fn visible_before(&self, index: usize) -> usize {
        self.slots
            .iter()
            .take(index.min(self.slots.len()))
            .filter(|slot| slot.msg.is_some())
            .count()
    }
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
