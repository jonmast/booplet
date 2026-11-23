//! Favourite reordering (booplet-8af): drag state, the keyboard path and the
//! one place that writes `m.favourite` orders.
//!
//! The strip itself is drawn by [`crate::inbox_chrome`]. This module owns the
//! state a drag needs and the pure rules around it: the display order (tag
//! `order`, then recency for pins without one), the midpoint/renormalise plan
//! from `booplet_ui_model::favourite_order`, and the gated hand-off to the
//! write build. A mock applies the plan locally; a live-write build also sends
//! one `m.favourite` tag write per changed row, so Beeper Desktop and mobile
//! read the same order.

use booplet_ui_model::favourite_order::{self, Reorder};
use booplet_ui_model::model::Chat;

use crate::app::AppState;
use crate::inbox_chrome::FavKey;

/// A picker-independent message for the favourites strip. One variant per
/// pointer phase plus the keyboard move, all applied by
/// [`AppState::favourite_msg`].
#[derive(Clone, Debug)]
pub enum FavMsg {
    /// A chip press: remember the row and start the drag.
    Start { id: String, from: usize },
    /// Pointer travel and the slot it now points at.
    Move { dx: f32, dy: f32, to: usize },
    /// Release: commit unless cancelled or the press never moved.
    Drop { cancelled: bool },
    /// Alt+arrow on a focused chip: move it by `step` slots.
    MoveBy { id: String, step: i32 },
    /// A layer or a chat switch ended the gesture without a drop.
    Cancel,
}

/// The drag in progress: which chip, where it started, where it would land and
/// how far the pointer has travelled. `moved` is the click/drag discriminator.
#[derive(Clone, Debug, PartialEq)]
pub struct FavDrag {
    pub id: String,
    pub from: usize,
    pub to: usize,
    pub dx: f32,
    pub dy: f32,
    pub moved: bool,
}

/// How far the pointer travels before a press becomes a drag. The same 4 pt
/// click run Rune uses: a press that never leaves the cell still selects.
pub const DRAG_SLOP: f32 = 4.0;

/// The tag order comparator, shared by the strip and the reorder plan.
pub fn compare(a: &Chat, b: &Chat) -> std::cmp::Ordering {
    favourite_order::sort_key(a.favourite_order)
        .total_cmp(&favourite_order::sort_key(b.favourite_order))
        .then_with(|| booplet_ui_model::model::inbox_order(a, b))
}

/// Every unarchived pin in the order the tag asks for. The strip truncates
/// this to nine; the reorder plan uses the whole list so a hidden tenth pin
/// cannot take a visible slot after a renormalise.
pub fn ordered_favourites(s: &AppState) -> Vec<&Chat> {
    let mut favs: Vec<&Chat> = s.chats.iter().filter(|c| c.pinned && !c.archived).collect();
    favs.sort_by(|a, b| compare(a, b));
    favs
}

/// The `(id, order)` rows the plan works on.
pub fn order_items(s: &AppState) -> Vec<(String, Option<f64>)> {
    ordered_favourites(s)
        .into_iter()
        .map(|chat| (chat.id.clone(), chat.favourite_order))
        .collect()
}

impl AppState {
    /// Why a favourite cannot be reordered, or `None`.
    ///
    /// The order is room account data, so a read-only build cannot write it;
    /// the drag still shows its preview only after this gate.
    pub fn favourite_reorder_block(&self) -> Option<&'static str> {
        (!self.can_write()).then_some("Read-only account — favourites can't be reordered")
    }

    /// Apply a favourite drag message. Every pointer phase and the keyboard
    /// path come through here, so a drag and Alt+arrow share the same commit.
    pub fn favourite_msg(&mut self, msg: crate::favourites::FavMsg, tx: &mut rune::Tx) {
        use crate::favourites::FavMsg::*;
        match msg {
            Start { id, from } => {
                // A previous drag that ended outside its chip leaves the
                // swallow flag set; this press is a new gesture.
                self.fav_swallow_press = false;
                if let Some(reason) = self.favourite_reorder_block() {
                    self.toast(reason.into());
                    return;
                }
                self.fav_drag = Some(FavDrag {
                    id,
                    from,
                    to: from,
                    dx: 0.0,
                    dy: 0.0,
                    moved: false,
                });
            }
            Move { dx, dy, to } => {
                let count = self.fav_count();
                let Some(drag) = self.fav_drag.as_mut() else {
                    return;
                };
                if drag.id.is_empty() {
                    return;
                }
                if dx.abs() > DRAG_SLOP || dy.abs() > DRAG_SLOP {
                    drag.moved = true;
                }
                drag.dx = dx;
                drag.dy = dy;
                drag.to = to.min(count.saturating_sub(1));
                tx.animated();
            }
            Drop { cancelled } => {
                let Some(drag) = self.fav_drag.take() else {
                    return;
                };
                // `on_press` follows the drag's Up in the same frame. A drag
                // that moved must not also open the chat it was dropped on,
                // even when the gesture was cancelled.
                self.fav_swallow_press = drag.moved;
                if cancelled || !drag.moved || drag.to == drag.from {
                    return;
                }
                self.move_favourite(&drag.id, drag.to);
            }
            MoveBy { id, step } => {
                if let Some(reason) = self.favourite_reorder_block() {
                    self.toast(reason.into());
                    return;
                }
                let items = order_items(self);
                let Some(from) = items.iter().position(|(chat_id, _)| chat_id == &id) else {
                    return;
                };
                if items.is_empty() {
                    return;
                }
                let to = (from as i32 + step).clamp(0, items.len() as i32 - 1) as usize;
                if to == from {
                    return;
                }
                self.move_favourite(&id, to);
                // The focused chip stays with the row the keyboard moved.
                tx.focus(FavKey::new(&id).as_str(), false);
            }
            Cancel => {
                self.fav_drag = None;
            }
        }
    }

    /// The focused chip's press: a drag that moved already played its gesture,
    /// so it is not also a click. Returns true when the press was swallowed.
    pub fn favourite_press_is_drag(&mut self) -> bool {
        std::mem::take(&mut self.fav_swallow_press)
    }

    fn fav_count(&self) -> usize {
        self.chats
            .iter()
            .filter(|c| c.pinned && !c.archived)
            .count()
    }

    /// Plan and apply a move of `id` to `to` in the strip's order.
    ///
    /// The local order changes first (one frame of feedback, and a mock has no
    /// other copy), then a live-write build sends the tag writes. A failed
    /// write is a toast; the next sync is the source of truth and corrects the
    /// local row if the server kept a different value.
    pub fn move_favourite(&mut self, id: &str, to: usize) {
        let items = order_items(self);
        let Some(from) = items.iter().position(|(chat_id, _)| chat_id == id) else {
            return;
        };
        let plan: Reorder = favourite_order::plan(&items, from, to);
        if plan.is_empty() {
            return;
        }
        for (chat_id, order) in &plan.writes {
            if let Some(chat) = self.chats.iter_mut().find(|c| &c.id == chat_id) {
                chat.favourite_order = Some(*order);
            }
        }
        if !self.backend.is_live() {
            // The mock's local order is the whole write.
            let _ = self.backend.set_favourite_order(id, plan.writes[0].1);
            return;
        }
        if !self.can_write() {
            self.toast("Read-only account — favourites can't be reordered".into());
            return;
        }
        let mut failed = false;
        for (chat_id, order) in &plan.writes {
            if !crate::write_live::submit_favourite_order(&*self.backend, chat_id, *order) {
                failed = true;
                break;
            }
        }
        if failed {
            self.toast("Could not save the favourites order — try again".into());
        }
    }
}

#[cfg(all(test, not(feature = "live")))]
mod tests {
    use super::*;

    fn pinned(id: &str, ts: i64, order: Option<f64>) -> Chat {
        let mut chat = Chat::empty(id, id, booplet_ui_model::model::Network::Telegram);
        chat.pinned = true;
        chat.ts = ts;
        chat.favourite_order = order;
        chat
    }

    #[test]
    fn the_strip_sorts_by_tag_order_then_recency_and_none_last() {
        let mut state = AppState::fixture();
        state.chats = vec![
            pinned("late", 300, Some(0.9)),
            pinned("first", 10, Some(0.1)),
            pinned("unset-old", 20, None),
            pinned("unset-new", 400, None),
            pinned("middle", 200, Some(0.5)),
        ];
        let ids: Vec<&str> = ordered_favourites(&state)
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["first", "middle", "late", "unset-new", "unset-old"],
            "ordered tags first, then unordered pins newest first"
        );
    }
}
