//! The inbox: the chat sidebar and its chrome.
//!
//! The chrome lives in `inbox_chrome`; one row lives in `inbox_row`. This module
//! is the pane's layout and its keyboard model. There is no icon rail: the
//! filters are the chip cluster above the list.
//!
//! The sidebar is a presence element: it mounts at `width >= WIDE_AT` and
//! leaves through `motion::presence_sidebar()`. There is deliberately **no
//! persisted compact flag** — the layout is a function of the current width, so
//! the GTK bug where a stale preview-written "compact" pin forced the narrow
//! layout on a wide window (8fcbd17) cannot come back.
//!
//! Ordering is Beeper's: pinned chats first, then the newest *real* message.
//! Rows are keyed by chat id, so when a message moves one the keyed row slides
//! to its new place (Rune measures keyed reorders); a filter change re-keys the
//! window instead.

use std::borrow::Cow;
use std::rc::Rc;

use booplet_ui_model::model::{Chat, inbox_order};
use rune::{El, GrowthSpec, ScrollSpec, Tx, col, el};

use crate::app::{AppMsg, AppState};
use crate::inbox_row::{ROW_H, chat_row, list_key};
use crate::keys::{ChatListKey, ChatRowKey, ChatRowsKey, SidebarKey};
use crate::motion;
use crate::theme::Skin;

/// Rows passing the current filter, in inbox order. The keyboard cursor walks
/// this same list, so it can never point at a row the pane is not showing.
pub fn rows<'a>(s: &'a AppState) -> Vec<&'a Chat> {
    let mut rows: Vec<&Chat> = s.chats.iter().filter(|c| s.filter.matches(c)).collect();
    rows.sort_by(|a, b| inbox_order(a, b));
    rows
}

/// A cheap order fingerprint: `virtual_rows_version` reuses the last commit's
/// keys when it matches, so a reorder with the same row count must change it or
/// rows keep the keys of the chat that used to sit at their index.
fn order_version(order: &[String]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for id in order {
        for b in id.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub fn sidebar(s: &AppState, sk: &Skin, full: bool) -> El {
    let chats = rows(s);
    let order: Vec<String> = chats.iter().map(|c| c.id.clone()).collect();
    let version = (order.len(), order_version(&order));
    let order_for_rows = Rc::new(order.clone());
    let order_for_keys = order_for_rows.clone();
    let sk_c = sk.clone();

    let list = col()
        .key(ChatListKey::raw())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll_edge_fade(18.0)
        .focusable(true)
        .no_focus_ring()
        .on_key(list_key)
        // Menu / Shift+F10 with the viewport focused opens the cursor row's
        // menu, so the key works before any row has focus.
        .on_secondary_press(|s: &mut AppState, _p: rune::PointerPress, tx: &mut Tx| {
            let id = s
                .cursor
                .clone()
                .or_else(|| (!s.selected.is_empty()).then(|| s.selected.clone()));
            if let Some(id) = id {
                s.update(AppMsg::RowMenu(Some(id)), tx);
            }
        })
        .child(
            col()
                .key(ChatRowsKey::raw())
                .growth(GrowthSpec::default())
                .w_full()
                .virtual_rows_version(version)
                // Live room avatars: one fetch per visible row, cancelled when
                // it scrolls away. Paint-only, like the timeline's media window.
                .on_visible_rows(|s: &mut AppState, visible| s.inbox_media_window(visible))
                .virtual_rows(
                    order.len(),
                    ROW_H,
                    move |_: &AppState, i| {
                        Cow::Owned(
                            ChatRowKey::new(
                                order_for_keys.get(i).map(String::as_str).unwrap_or(""),
                            )
                            .into(),
                        )
                    },
                    move |s: &AppState, i| {
                        let id = order_for_rows.get(i).map(String::as_str).unwrap_or("");
                        match s.chat(id) {
                            Some(chat) => chat_row(s, chat, &sk_c),
                            None => el(),
                        }
                    },
                ),
        );

    let body = if chats.is_empty() {
        crate::inbox_chrome::empty(s, sk)
    } else {
        list
    };

    let mut pane = col()
        .key(SidebarKey::raw())
        .h_full()
        .min_h(0.0)
        .fill(sk.sidebar);
    pane = if full {
        // The compact root page: it takes the whole window, instead of the
        // wide shell's fixed 320 pt pane.
        pane.grow(1.0)
            .min_w(0.0)
            .transition(motion::compact_page_back())
    } else {
        pane.w(crate::app::SIDEBAR_W)
            .transition(motion::presence_sidebar())
    };
    pane.child(crate::inbox_chrome::header(s, sk))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(el().h(8.0))
        .child(
            el().w_full()
                .px(12.0)
                .child(crate::inbox_chrome::search_row(s, sk)),
        )
        .child(el().h(7.0))
        .child(crate::inbox_chrome::filter_chips(s, sk))
        .child(el().h(7.0))
        // Favourites sit above the list, under the chips (the GTK app's order).
        // The strip hides itself in the Archive and under a per-network filter,
        // exactly as the GTK app's `rebuild_favorites` did.
        .child(crate::inbox_chrome::favourites(s, sk))
        .child(body)
}
