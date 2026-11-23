//! The favourites order (booplet-8af): `m.favourite` tag `order` arithmetic.
//!
//! Matrix room tags carry an optional `order` between 0 and 1; a lower value is
//! shown first, and a tag without one sorts after every ordered tag (Client-
//! Server API, "Room Tagging"). Beeper's clients use the same field: the pin
//! write appends with `(last + 1) / 2` and the sidebar sorts pins by
//! `pinOrder ?? 1` (SwiftBeeper `Matrix/internal/dispatch/pins.go`,
//! `App/Stores/ChatStore/ChatStore+ChatList.swift`), so an order written here
//! is what Beeper Desktop and mobile read back.
//!
//! A drag rewrites as little as possible: the moved row gets the midpoint of
//! its new neighbours, which is one tag write. A midpoint is impossible when a
//! neighbour has no order, when the two neighbours are inverted, or when their
//! gap has shrunk below [`MIN_GAP`]; then the whole strip is renormalised to
//! evenly spaced values in `(0, 1)`, which is bounded and keeps every client
//! agreeing on the order.

/// The smallest neighbour gap a new midpoint may leave.
///
/// Doubles survive far smaller gaps, but Beeper's clients parse the value as a
/// JSON number and a long run of midpoints would eventually collapse. 1e-4 is
/// about 13 successive halvings between the same pair, well below any real
/// drag count and far above double precision.
pub const MIN_GAP: f64 = 1e-4;

/// The write one reorder needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Reorder {
    /// `(chat id, order)` pairs to write. One row for a midpoint, every row for
    /// a renormalisation.
    pub writes: Vec<(String, f64)>,
    /// The whole strip was rewritten, not just the moved row.
    pub renormalised: bool,
}

impl Reorder {
    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }
}

/// The sort key a favourite contributes: an ordered tag by its order, an
/// unordered one after all of them (the spec's rule, and Beeper's `?? 1`).
pub fn sort_key(order: Option<f64>) -> f64 {
    order.unwrap_or(1.0)
}

/// Plan a move of `from` to `to` in the current display order.
///
/// `items` is the strip in the order it shows, with each row's current order.
/// `to` is the destination index in the list *without* the moved row (the usual
/// "insert before this slot" drag index after clamping). The returned writes
/// are what the caller sends; a midpoint writes only the moved id, a
/// renormalisation writes all of them.
pub fn plan(items: &[(String, Option<f64>)], from: usize, to: usize) -> Reorder {
    let n = items.len();
    if n < 2 || from >= n {
        return Reorder {
            writes: Vec::new(),
            renormalised: false,
        };
    }
    let to = to.min(n - 1);
    if from == to {
        return Reorder {
            writes: Vec::new(),
            renormalised: false,
        };
    }

    let mut order: Vec<(String, Option<f64>)> = items.to_vec();
    let moved = order.remove(from);
    order.insert(to, moved);
    let id = order[to].0.clone();

    let prev = (to > 0).then(|| order[to - 1].1).flatten();
    let next = order.get(to + 1).and_then(|row| row.1);
    let candidate = match (to, prev, next) {
        // Front: half the first neighbour's order, which is in (0, 1).
        (0, _, Some(high)) if high > 0.0 => Some(high / 2.0),
        // End: Beeper's append rule, `(last + 1) / 2`.
        (last, Some(low), _) if last == n - 1 => Some((low + 1.0) / 2.0),
        // A middle slot needs an ordered, increasing pair with room to split.
        (_, Some(low), Some(high)) if high > low + 2.0 * MIN_GAP => Some((low + high) / 2.0),
        _ => None,
    };

    if let Some(value) = candidate.filter(|value| {
        value.is_finite()
            && *value > 0.0
            && *value < 1.0
            && prev.is_none_or(|low| *value > low + MIN_GAP)
            && next.is_none_or(|high| *value < high - MIN_GAP)
    }) {
        return Reorder {
            writes: vec![(id, value)],
            renormalised: false,
        };
    }

    // No representable midpoint: give every row a fresh, evenly spaced value in
    // (0, 1). `(i+1)/(n+1)` leaves room at both ends for the next drag.
    let writes = order
        .iter()
        .enumerate()
        .map(|(index, (id, _))| (id.clone(), (index + 1) as f64 / (n + 1) as f64))
        .collect();
    Reorder {
        writes,
        renormalised: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, order: Option<f64>) -> (String, Option<f64>) {
        (id.to_owned(), order)
    }

    fn moved(reorder: &Reorder) -> Option<f64> {
        reorder.writes.first().map(|(_, order)| *order)
    }

    #[test]
    fn a_middle_move_is_the_midpoint_of_its_new_neighbours() {
        let items = [
            row("a", Some(0.1)),
            row("b", Some(0.2)),
            row("c", Some(0.3)),
        ];
        // Move c between a and b.
        let middle = plan(&items, 2, 1);
        assert!(!middle.renormalised);
        assert_eq!(middle.writes.len(), 1);
        assert_eq!(middle.writes[0].0, "c");
        assert!((middle.writes[0].1 - 0.15).abs() < 1e-12);
        // Move a between b and c.
        let middle = plan(&items, 0, 1);
        assert_eq!(middle.writes.len(), 1);
        assert_eq!(middle.writes[0].0, "a");
        assert!((middle.writes[0].1 - 0.25).abs() < 1e-12);
    }

    #[test]
    fn the_front_is_half_the_first_and_the_end_is_beepers_append() {
        let items = [
            row("a", Some(0.2)),
            row("b", Some(0.5)),
            row("c", Some(0.9)),
        ];
        assert!((moved(&plan(&items, 2, 0)).unwrap_or_default() - 0.1).abs() < 1e-12);
        // Beeper's pin write appends with (last + 1) / 2.
        assert!((moved(&plan(&items, 0, 2)).unwrap_or_default() - 0.95).abs() < 1e-12);
    }

    #[test]
    fn a_tiny_gap_renormalises_every_row() {
        let low = 0.5;
        let high = low + MIN_GAP / 4.0;
        let items = [
            row("a", Some(0.1)),
            row("b", Some(low)),
            row("c", Some(high)),
            row("d", Some(0.9)),
        ];
        // Move d between b and c: the pair has no representable midpoint.
        let full = plan(&items, 3, 2);
        assert!(full.renormalised);
        assert_eq!(full.writes.len(), 4);
        assert_eq!(
            full.writes,
            vec![
                ("a".into(), 0.2),
                ("b".into(), 0.4),
                ("d".into(), 0.6),
                ("c".into(), 0.8),
            ]
        );
    }

    #[test]
    fn a_pin_without_an_order_forces_a_renormalisation() {
        let items = [row("a", Some(0.2)), row("b", None), row("c", Some(0.8))];
        let full = plan(&items, 2, 1);
        assert!(full.renormalised);
        assert_eq!(full.writes.len(), 3);
        // The moved row lands between a and b in the new array.
        assert_eq!(full.writes[1], ("c".into(), 0.5));
    }

    #[test]
    fn a_move_to_the_same_slot_writes_nothing() {
        let items = [row("a", Some(0.2)), row("b", Some(0.8))];
        assert!(plan(&items, 0, 0).is_empty());
        assert!(plan(&items, 0, 0).writes.is_empty());
    }

    #[test]
    fn the_append_rule_matches_the_beeper_pin_write() {
        // SwiftBeeper: lastOrder starts at 0, each pin is (last + 1) / 2.
        let mut last = 0.0;
        let mut values = Vec::new();
        for _ in 0..4 {
            last = (last + 1.0) / 2.0;
            values.push(last);
        }
        assert_eq!(values, [0.5, 0.75, 0.875, 0.9375]);
    }
}
