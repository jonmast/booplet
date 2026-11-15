//! The inbox: the icon rail and the chat sidebar.
//!
//! The sidebar is a presence element: it mounts at `width >= WIDE_AT` and
//! leaves through `motion::presence_sidebar()`. There is deliberately **no
//! persisted compact flag** — the layout is a function of the current width, so
//! the GTK bug where a stale preview-written "compact" pin forced the narrow
//! layout on a wide window (8fcbd17) cannot come back.

use std::borrow::Cow;
use std::rc::Rc;

use beeper_lite_ui_model::model::{Chat, InboxFilter, Network, inbox_order};
use rune::{El, GrowthSpec, ScrollSpec, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{ChatListKey, ChatRowKey, ChatRowsKey, SidebarKey};
use crate::motion;
use crate::theme::Skin;
use crate::util::short_time;
use crate::view::widgets::{
    chat_avatar, filter_chip, icon_chat, icon_plus, icon_search, network_dot, rail_button,
    unread_pill,
};

pub fn rail(s: &AppState, sk: &Skin) -> El {
    let logo = el()
        .size(26.0, 26.0)
        .radius(8.0)
        .gradient(sk.accent_top, sk.accent_bottom)
        .center()
        .child(text("b").font(TextStyle::new(15.0, 750.0)).color(rune::Color::WHITE));
    let mut c = col()
        .key(crate::keys::RailKey::raw())
        .w(crate::app::RAIL_W)
        .h_full()
        .min_h(0.0)
        .py(10.0)
        .gap(6.0)
        .items_center()
        .fill(sk.rail)
        .child(logo)
        .child(el().h(6.0))
        .child(
            rail_button(icon_chat(sk.text), true, sk)
                .key("rail-chats")
                .label("Chats")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::OpenSwitcher, tx)
                }),
        )
        .child(
            rail_button(icon_search(sk.dim), false, sk)
                .key("rail-search")
                .label("Search chats")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::OpenSwitcher, tx)
                }),
        )
        .child(
            rail_button(icon_plus(sk.dim), false, sk)
                .key("rail-new")
                .label("New chat")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::OpenSwitcher, tx)
                }),
        );
    let mut nets = col().gap(8.0).items_center().py(10.0);
    for net in [
        Network::WhatsApp,
        Network::IMessage,
        Network::Telegram,
        Network::Signal,
        Network::Discord,
    ] {
        let unread = s
            .chats
            .iter()
            .filter(|c| c.network == net && c.unread > 0 && !c.archived)
            .count();
        let dot = if unread > 0 {
            network_dot(net, sk).border(1.0, sk.accent)
        } else {
            network_dot(net, sk)
        };
        nets = nets.child(dot);
    }
    c = c
        .child(el().grow(1.0))
        .child(nets)
        .child(el().h(6.0))
        .child(
            rail_button(crate::view::widgets::icon_gear(sk.dim), false, sk)
                .key("rail-settings")
                .label("Settings")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Toast("Settings — package P7".into()), tx)
                }),
        )
        .child(
            crate::view::widgets::avatar(
                beeper_lite_ui_model::mock::hash64("Jon"),
                "Jon",
                26.0,
                Network::IMessage,
                sk,
            )
            .help("Jon · all networks"),
        );
    c
}

fn chat_row(s: &AppState, index: usize, sk: &Skin) -> El {
    let Some(chat) = s.chats.get(index) else {
        return el();
    };
    let selected = chat.id == s.selected;
    let unread = chat.unread > 0;
    let id = chat.id.clone();
    let time = short_time(chat.ts, s.now);
    let preview_color = if unread {
        if chat.muted { sk.faint } else { sk.text }
    } else {
        sk.dim
    };

    let mut second = row().w_full().gap(8.0).items_center().child(
        text(chat.preview.clone())
            .font(TextStyle::new(12.0, 400.0))
            .color(preview_color)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if unread {
        second = second.child(unread_pill(chat.unread, chat.muted, chat.mention, sk));
    } else if chat.draft {
        second = second.child(
            el().h(16.0).px(5.0).radius(5.0).center().child(
                text("DRAFT").font(TextStyle::new(8.5, 700.0)).color(sk.faint),
            ),
        );
    }

    let body = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(3.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    text(chat.name.clone())
                        .font(TextStyle::new(
                            13.5,
                            if unread { 600.0 } else { 500.0 },
                        ))
                        .color(if chat.muted { sk.dim } else { sk.text })
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text(time)
                        .font(TextStyle::new(11.0, if unread { 500.0 } else { 400.0 }))
                        .color(if unread { sk.dim } else { sk.faint }),
                ),
        )
        .child(second);

    let mut r = row()
        .h(62.0)
        .w_full()
        .px(10.0)
        .gap(11.0)
        .items_center()
        .radius(10.0)
        .fill(if selected {
            sk.hover
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(if selected {
            rune::Color::TRANSPARENT
        } else {
            sk.hover.alpha(0.6)
        })
        .child(chat_avatar(chat, 40.0, sk))
        .child(body);
    if selected {
        r = r.child(
            el()
                .absolute(-10.0, 16.0)
                .w(2.0)
                .h(30.0)
                .radius(1.0)
                .fill(sk.accent),
        );
    }
    r.label(format!(
            "{}, {} — {}{}",
            chat.name,
            chat.network.label(),
            if unread {
                format!("{} unread, ", chat.unread)
            } else {
                String::new()
            },
            chat.preview
        ))
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Select(id.clone()), tx)
        })
}

/// The row's identity is its chat id, never an index: a filtered list changes
/// indices when a message arrives.
fn sorted_chats(s: &AppState) -> Vec<&Chat> {
    let mut rows: Vec<&Chat> = s.chats.iter().filter(|c| s.filter.matches(c)).collect();
    rows.sort_by(|a, b| inbox_order(a, b));
    rows
}

pub fn sidebar(s: &AppState, sk: &Skin) -> El {
    let rows = sorted_chats(s);
    // `virtual_rows` builds by index; the closure maps the visible index back
    // to the chat's position in `s.chats` so a handler can never act on a stale
    // index after a reorder.
    let order: Vec<String> = rows.iter().map(|c| c.id.clone()).collect();
    let order_for_rows = Rc::new(order.clone());
    let order_for_keys = order_for_rows.clone();

    let header = row()
        .w_full()
        .h(54.0)
        .px(14.0)
        .items_center()
        .gap(10.0)
        .child(crate::view::widgets::avatar(
            beeper_lite_ui_model::mock::hash64("Jon"),
            "Jon",
            28.0,
            Network::IMessage,
            sk,
        ))
        .child(
            col()
                .gap(0.0)
                .grow(1.0)
                .child(
                    text("Beeper")
                        .font(TextStyle::new(14.0, 650.0))
                        .color(sk.text),
                )
                .child(
                    text(format!(
                        "{} · {} chats · {} networks",
                        s.account_name,
                        s.chats.len(),
                        s.accounts.len()
                    ))
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint),
                ),
        )
        .child(
            el()
                .h(26.0)
                .px(9.0)
                .radius(13.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .center()
                .child(text("⌘K").font(TextStyle::new(10.5, 500.0)).color(sk.dim))
                .press_scale(0.94)
                .label("Search chats")
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::OpenSwitcher, tx)
                }),
        );

    let search = row()
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .radius(9.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .items_center()
        .hover(sk.hover)
        .child(icon_search(sk.faint))
        .child(
            text("Search or jump to…")
                .font(TextStyle::new(12.0, 400.0))
                .color(sk.faint)
                .grow(1.0),
        )
        .child(
            el()
                .h(18.0)
                .px(5.0)
                .radius(5.0)
                .fill(sk.hover)
                .center()
                .child(text("⌘K").font(TextStyle::new(9.5, 500.0)).color(sk.dim)),
        )
        .label("Search or jump to")
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx));

    let mut chips = row().w_full().px(12.0).gap(5.0).flex_wrap();
    for filter in InboxFilter::BAR {
        let active = s.filter == filter;
        chips = chips.child(
            filter_chip(&filter.label(), active, sk).on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Filter(filter), tx)
            }),
        );
    }

    let sk_c = sk.clone();
    let list = col()
        .key(ChatListKey::raw())
        .scroll(ScrollSpec { stick_bottom: false })
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll_edge_fade(18.0)
        .child(
            col()
                .key(ChatRowsKey::raw())
                .growth(GrowthSpec::default())
                .w_full()
                .virtual_rows_version((order.len(), s.filter.label()))
                .virtual_rows(
                    order.len(),
                    62.0,
                    move |_: &AppState, i| {
                        Cow::Owned(
                            ChatRowKey::new(order_for_keys.get(i).map(String::as_str).unwrap_or("")).into(),
                        )
                    },
                    move |s: &AppState, i| {
                        let id = order_for_rows.get(i).map(String::as_str).unwrap_or("");
                        match s.chats.iter().position(|c| c.id == id) {
                            Some(index) => chat_row(s, index, &sk_c),
                            None => el(),
                        }
                    },
                ),
        );

    col()
        .key(SidebarKey::raw())
        .w(crate::app::SIDEBAR_MIN)
        .h_full()
        .min_h(0.0)
        .fill(sk.sidebar)
        .transition(motion::presence_sidebar())
        .child(header)
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(el().h(8.0))
        .child(search)
        .child(el().h(8.0))
        .child(chips)
        .child(el().h(6.0))
        .child(list)
}
