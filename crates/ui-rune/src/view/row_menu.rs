//! The inbox row's context menu (booplet-x0u).
//!
//! One overlay, mounted at the root like the message menu: a scrim that closes
//! it and a short menu anchored to the row. The Menu key and Shift+F10 open it
//! on the focused row (Rune's own secondary gesture) or the keyboard cursor, so
//! every hover action has a keyboard path that is not four hidden Tab stops.
//!
//! Focus: [`AppMsg::RowMenu`](crate::app::AppMsg::RowMenu) asks for the first
//! item when the menu opens, the container is a Rune focus group (arrows and
//! Home/End rove, Return presses), and closing hands focus back to the row.

use booplet_ui_model::model::Chat;
use rune::{Align, Color, El, Side, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::inbox_row::RowAction;
use crate::keys::{ChatListKey, ChatRowKey, RowMenuItemKey, RowMenuKey};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;

const MENU_W: f32 = 216.0;

/// Every row menu in paint order (the scrim, then the menu), or nothing.
pub fn overlays(s: &AppState, sk: &Skin) -> Vec<El> {
    let Some(id) = s.row_menu.as_deref() else {
        return Vec::new();
    };
    let Some(chat) = s.chat(id) else {
        return Vec::new();
    };
    vec![
        el().key(RowMenuKey::raw().as_str().to_string() + "-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(Color::TRANSPARENT)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::RowMenu(None), tx)),
        menu(chat, sk),
    ]
}

fn menu(chat: &Chat, sk: &Skin) -> El {
    let id = chat.id.clone();
    let mut items = col()
        .key(RowMenuKey::raw())
        .w(MENU_W)
        .px(5.0)
        .py(5.0)
        .gap(1.0)
        .radius(12.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(16.0, 42.0, Color::BLACK.alpha(0.45))
        .anchored(ChatRowKey::new(&id), Side::Bottom, Align::Start, 4.0)
        .origin(0.1, 0.0)
        .transition(motion::pop_in(0.9))
        // Arrows rove, Return presses the focused item (a menu, not a list).
        .focus_group();

    items = items.child(item(
        &id,
        "open",
        "↗",
        "Open chat",
        sk,
        // Opening hands focus to the composer, as a row press does.
        false,
        |s, tx, id| s.update(AppMsg::Select(id.to_string()), tx),
    ));
    items = items.child(separator(sk));
    let archive = RowAction::Archive.label(chat);
    items = items.child(item(
        &id,
        "archive",
        "🗄",
        archive,
        sk,
        true,
        |s, tx, id| s.update(AppMsg::Archive(id.to_string()), tx),
    ));
    let pin = RowAction::Pin.label(chat);
    items = items.child(item(&id, "pin", "📌", pin, sk, true, |s, tx, id| {
        s.update(AppMsg::Pin(id.to_string()), tx)
    }));
    let mute = RowAction::Mute.label(chat);
    items = items.child(item(&id, "mute", "🔕", mute, sk, true, |s, tx, id| {
        s.update(AppMsg::Mute(id.to_string()), tx)
    }));
    items = items.child(separator(sk));
    items = items.child(item(
        &id,
        "unread",
        "●",
        RowAction::MarkUnread.label(chat),
        sk,
        true,
        |s, tx, id| s.update(AppMsg::MarkUnread(id.to_string()), tx),
    ));
    items
}

fn separator(sk: &Skin) -> El {
    el().w_full().my(3.0).h(1.0).fill(sk.border)
}

fn item(
    chat_id: &str,
    name: &str,
    glyph: &str,
    label: &str,
    sk: &Skin,
    list_focus: bool,
    f: impl Fn(&mut AppState, &mut Tx, &str) + 'static,
) -> El {
    let id = chat_id.to_string();
    row()
        .key(RowMenuItemKey::new(format!("{chat_id}-{name}")).as_str())
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(9.0)
        .items_center()
        .radius(7.0)
        // A menu row shows focus with the platform highlight, as `focus_highlight`
        // documents; the focus ring would draw a second box around it.
        .focus_highlight(sk.hover)
        .button()
        .label(label)
        .child(
            text(glyph.to_string())
                .font(TextStyle::new(11.0, 500.0))
                .color(sk.dim)
                .w(16.0)
                .a11y_hidden(),
        )
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.0, 500.0))
                .color(sk.text),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            // The action runs first (a selection clears the menu itself); then
            // the menu closes, which restores focus to the row or the list.
            f(s, tx, &id);
            if list_focus {
                // The action ran in the list, so the list keeps the keyboard even
                // when the row it removed is gone and a chat switch focused the
                // composer's model. `RowMenu(None)` alone cannot: a selection
                // clears the menu first.
                s.composer.focused = false;
                let key = s.cursor.clone().map_or_else(
                    || crate::keys::ChatListKey::raw().to_string(),
                    |cursor| ChatRowKey::new(&cursor).to_string(),
                );
                tx.focus_when_shown(key, true);
            }
            s.update(AppMsg::RowMenu(None), tx);
        })
}
