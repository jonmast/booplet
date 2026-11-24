//! The new-chat dialog (booplet-k6o): a modal over the inbox that asks which
//! network, searches the bridge's contacts, and opens the DM.
//!
//! It is one layer (Escape pops it, its field owns the arrows through the
//! shortcut table), and the composer keeps its draft underneath. The buttons
//! follow Beeper's rule for a read-only build: the action is shown but greyed,
//! with the reason in the element's label and a line under the list — never
//! hidden, so the reader knows the capability exists.

use rune::{Color, El, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    NewChatAvatarKey, NewChatCardKey, NewChatInputKey, NewChatKey, NewChatNetworkKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::view::widgets::{self, avatar, icon_plus, icon_search};

/// The card's width, matching the switcher so the two modals feel like one
/// surface.
pub const CARD_MAX_W: f32 = 480.0;
pub const CARD_MARGIN: f32 = 16.0;
/// The contact row's avatar size in points. The dialog's avatar planner asks
/// the backend for this size, so the request and the paint share one texture
/// key.
pub const ROW_AVATAR_PT: f32 = 28.0;

pub fn dialog(s: &AppState, sk: &Skin, window_w: f32) -> El {
    let nc = &s.new_chat;
    let rows = nc.rows();
    let can_create = s.can_start_chat();

    let mut chips = row().w_full().gap(6.0).items_center().flex_wrap();
    for network in crate::new_chat::NewChat::networks(&s.accounts) {
        let active = nc.network == Some(network);
        let accent = tok_accent(network, sk);
        chips = chips.child(
            row()
                .key(NewChatNetworkKey::new(network.id()).as_str())
                .h(26.0)
                .px(8.0)
                .gap(5.0)
                .radius(13.0)
                .items_center()
                .fill(if active {
                    accent.alpha(0.16)
                } else {
                    Color::TRANSPARENT
                })
                .border(
                    1.0,
                    if active {
                        accent.alpha(0.55)
                    } else {
                        sk.border
                    },
                )
                .hover(sk.hover)
                .press_scale(0.95)
                .label(format!(
                    "{}: {}",
                    network.label(),
                    if active { "selected" } else { "start a chat" }
                ))
                .child(match crate::network_marks::tile(16.0, network) {
                    Some(tile) => tile,
                    None => text(network.badge())
                        .font(TextStyle::new(10.0, 700.0))
                        .color(accent),
                })
                .child(
                    text(network.label())
                        .font(TextStyle::new(12.0, if active { 600.0 } else { 500.0 }))
                        .color(sk.text),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(
                        AppMsg::NewChat(crate::new_chat::NewChatMsg::PickNetwork(network)),
                        tx,
                    )
                }),
        );
    }

    let field = widgets::text_input(&nc.query, TextStyle::new(14.0, 400.0), sk)
        .key(NewChatInputKey::raw())
        .w_full()
        .single_line()
        .label("Search contacts or type a phone number or username")
        .placeholder(
            if nc.book.as_ref().is_some_and(|b| b.caps.any_phone) {
                "Phone number"
            } else {
                "Search contacts, or type a phone number or @username"
            },
            sk.faint,
        )
        .caret(sk.accent, sk.accent.alpha(0.25))
        .on_edit(|s: &mut AppState| &mut s.new_chat.query)
        .on_input_change(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Changed), tx)
        })
        .on_input_key(|s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx| {
            crate::shortcuts::on_input_key(s, e, tx)
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Accept), tx)
        });

    let mut list = col().w_full().gap(2.0);
    if rows.is_empty() {
        list = list.child(
            row().h(44.0).w_full().center().child(
                text(if nc.loading {
                    "Loading contacts…".to_string()
                } else if nc.book.is_some() {
                    "No contacts match".to_string()
                } else {
                    "Choose a network".to_string()
                })
                .font(TextStyle::new(12.5, 400.0))
                .color(sk.faint),
            ),
        );
    }
    for (i, item) in rows.iter().enumerate() {
        let active = i == nc.active;
        let key = AppState::new_chat_row_key(item);
        let base = row()
            .key(key.as_str())
            .h(44.0)
            .w_full()
            .px(8.0)
            .gap(10.0)
            .items_center()
            .radius(8.0)
            .fill(if active { sk.hover } else { Color::TRANSPARENT })
            .hover(sk.hover);
        let base = match item {
            crate::new_chat::Row::Contact(contact) => {
                let contact = contact.clone();
                let subtitle = if contact.existing_dm().is_some() {
                    "Existing chat".to_string()
                } else if nc.looking {
                    "Looking up…".to_string()
                } else if contact.identifiers.is_empty()
                    || (contact.identifiers.len() == 1
                        && contact.identifiers[0].trim() == contact.name.trim())
                {
                    // A resolved number is its own identifier; the network is
                    // the useful second line there.
                    contact.network.label().to_string()
                } else {
                    contact.identifiers.join(" · ")
                };
                let action = if contact.existing_dm().is_some() {
                    "Open chat"
                } else if can_create {
                    "Start chat"
                } else {
                    "Start chat (read-only build)"
                };
                let id = contact.id.clone();
                let avatar_el = contact
                    .avatar
                    .as_ref()
                    .and_then(|avatar| {
                        widgets::contact_photo(
                            s,
                            avatar,
                            ROW_AVATAR_PT,
                            contact.network,
                            sk.card,
                            sk,
                        )
                    })
                    .map(|photo| photo.key(NewChatAvatarKey::new(&contact.id).as_str()))
                    .unwrap_or_else(|| {
                        avatar(
                            contact.seed,
                            &contact.name,
                            ROW_AVATAR_PT,
                            contact.network,
                            sk,
                        )
                    });
                base.label(format!(
                    "{}, {}, {subtitle}",
                    contact.name,
                    contact.network.label()
                ))
                .child(avatar_el)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(contact.name.clone())
                                .font(TextStyle::new(13.0, 500.0))
                                .color(sk.text)
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .font(TextStyle::new(11.0, 400.0))
                                .color(sk.faint)
                                .truncate(),
                        ),
                )
                .child(text(action).font(TextStyle::new(10.5, 500.0)).color(
                    if contact.existing_dm().is_some() || can_create {
                        sk.dim
                    } else {
                        sk.faint
                    },
                ))
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    // A click picks that row, then applies it: the same path as
                    // Enter, so the pointer and the keyboard cannot drift.
                    if let Some(at) = s
                        .new_chat
                        .rows()
                        .iter()
                        .position(|r| r.contact().is_some_and(|c| c.id == id))
                    {
                        s.new_chat.active = at;
                    }
                    s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Accept), tx)
                })
            }
            crate::new_chat::Row::Lookup(query) => {
                let query = query.clone();
                base.label(format!(
                    "Find {query} on {}",
                    nc.network.map(|n| n.label()).unwrap_or("this network")
                ))
                .child(
                    el().size(28.0, 28.0)
                        .radius(14.0)
                        .fill(sk.card)
                        .center()
                        .child(icon_search(sk.dim)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(format!("Find “{query}”"))
                                .font(TextStyle::new(13.0, 500.0))
                                .color(sk.text)
                                .truncate(),
                        )
                        .child(
                            text(if nc.looking {
                                "Looking up…".to_string()
                            } else {
                                "Look this up on the network".to_string()
                            })
                            .font(TextStyle::new(11.0, 400.0))
                            .color(sk.faint),
                        ),
                )
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    // The lookup row is last; make it the highlighted one so the
                    // click runs the resolve and not the contact above it.
                    s.new_chat.active = s.new_chat.rows().len().saturating_sub(1);
                    s.update(AppMsg::NewChat(crate::new_chat::NewChatMsg::Accept), tx)
                })
            }
        };
        list = list.child(base);
    }

    let reason = nc.note();

    let card_w = (window_w - CARD_MARGIN * 2.0).clamp(240.0, CARD_MAX_W);
    let mut card = col()
        .key(NewChatCardKey::raw().as_str())
        .w(card_w)
        .max_w(card_w)
        .gap(8.0)
        .px(12.0)
        .py(12.0)
        .radius(14.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(18.0, 50.0, Color::BLACK.alpha(0.55))
        .transition(motion::switcher_card())
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(icon_plus(sk.dim))
                .child(
                    text("New chat")
                        .font(TextStyle::new(14.0, 600.0))
                        .color(sk.text),
                )
                .child(el().grow(1.0))
                .child(
                    text(nc.network.map(|n| n.label()).unwrap_or(""))
                        .font(TextStyle::new(11.0, 500.0))
                        .color(sk.faint),
                ),
        )
        .child(chips)
        .child(
            row()
                .px(4.0)
                .h(34.0)
                .items_center()
                .gap(8.0)
                .child(icon_search(sk.dim))
                .child(field),
        )
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(list);
    if let Some(reason) = reason {
        card = card.child(
            row().w_full().px(4.0).child(
                text(reason)
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint),
            ),
        );
    }
    card = card.child(
        row()
            .w_full()
            .pt(2.0)
            .px(4.0)
            .gap(10.0)
            .child(
                text("↑↓ choose")
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint),
            )
            .child(
                text("↵ open")
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint),
            )
            .child(
                text("esc close")
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.faint),
            )
            .child(el().grow(1.0))
            .child(
                text(match (nc.loading, nc.book.as_ref()) {
                    (true, _) => "loading…".to_string(),
                    (_, Some(book)) => format!("{} contacts", book.contacts.len()),
                    _ => String::new(),
                })
                .font(TextStyle::new(10.0, 500.0))
                .color(sk.faint),
            ),
    );

    el().key(NewChatKey::raw().as_str())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.42 } else { 0.20 }))
        .backdrop_blur(10.0)
        .center()
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| {
            s.quiet(AppMsg::NewChat(crate::new_chat::NewChatMsg::Close))
        })
        .child(card)
}

fn tok_accent(network: booplet_ui_model::model::Network, sk: &Skin) -> Color {
    rune::tok::accent(network.accent_slot(), sk.dark)
}
