//! The Ctrl+K switcher: fuzzy chat search over a blurred backdrop.
//!
//! It is a modal layer, so `Escape` closes only the topmost layer (the app's
//! `on_key` checks the lightbox first, then the switcher), and the composer
//! keeps its draft while it is open.

use rune::{Color, El, TextStyle, Tx, col, el, row, text, text_input};

use crate::app::{AppMsg, AppState};
use crate::keys::{SwitcherInputKey, SwitcherKey, SwitcherRowKey};
use crate::motion;
use crate::theme::Skin;
use crate::view::widgets::{chat_avatar, icon_search};

pub fn switcher(s: &AppState, sk: &Skin) -> El {
    let matches = s.matches();
    let mut list = col().w_full().gap(2.0);
    for (row_i, &chat_index) in matches.iter().enumerate() {
        let Some(chat) = s.chats.get(chat_index) else {
            continue;
        };
        let active = row_i == s.switcher_active;
        let id = chat.id.clone();
        list = list.child(
            row()
                .key(SwitcherRowKey::new(&chat.id))
                .h(46.0)
                .w_full()
                .px(10.0)
                .gap(10.0)
                .items_center()
                .radius(8.0)
                .fill(if active {
                    sk.hover
                } else {
                    Color::TRANSPARENT
                })
                .child(chat_avatar(chat, 26.0, sk))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(chat.name.clone())
                                .font(TextStyle::new(13.0, 500.0))
                                .color(sk.text)
                                .truncate(),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .items_center()
                                .child(
                                    text(chat.network.label())
                                        .font(TextStyle::new(11.0, 400.0))
                                        .color(sk.dim),
                                )
                                .child(
                                    text("·")
                                        .font(TextStyle::new(11.0, 400.0))
                                        .color(sk.faint),
                                )
                                .child(
                                    text(chat.preview.clone())
                                        .font(TextStyle::new(11.0, 400.0))
                                        .color(sk.faint)
                                        .truncate()
                                        .grow(1.0)
                                        .min_w(0.0),
                                ),
                        ),
                )
                .child(
                    el()
                        .h(18.0)
                        .px(6.0)
                        .radius(5.0)
                        .fill(sk.card)
                        .center()
                        .child(text("↵").font(TextStyle::new(9.5, 500.0)).color(sk.faint)),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Select(id.clone()), tx)
                }),
        );
    }
    if matches.is_empty() {
        list = list.child(
            row().h(46.0).w_full().center().child(
                text("No chats match")
                    .font(TextStyle::new(13.0, 400.0))
                    .color(sk.faint),
            ),
        );
    }

    let field = text_input(&s.switcher, TextStyle::new(15.0, 400.0))
        .key(SwitcherInputKey::raw())
        .w_full()
        .single_line()
        .label("Search chats")
        .placeholder("Search chats, people, networks…", sk.faint)
        .caret(sk.accent, sk.accent.alpha(0.25))
        .on_edit(|s: &mut AppState| &mut s.switcher)
        .on_input_change(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::SwitcherChanged, tx)
        })
        // The switcher owns ↑/↓/Return while it is open. Rune hands a focused field
        // its arrows before `on_key`, so the field delegates to the shortcut table
        // rather than duplicating the matching (P7).
        .on_input_key(|s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx| {
            crate::shortcuts::on_input_key(s, e, tx)
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::SwitcherAccept, tx));

    let card = col()
        .w(480.0)
        .max_w(480.0)
        .gap(6.0)
        .px(10.0)
        .py(10.0)
        .radius(14.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(18.0, 50.0, Color::BLACK.alpha(0.55))
        .transition(motion::switcher_card())
        .child(
            row()
                .px(8.0)
                .h(36.0)
                .items_center()
                .gap(8.0)
                .child(icon_search(sk.dim))
                .child(field),
        )
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(list)
        .child(
            row()
                .w_full()
                .pt(4.0)
                .px(8.0)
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
                    text(format!("{} chats", s.chats.len()))
                        .font(TextStyle::new(10.0, 500.0))
                        .color(sk.faint),
                ),
        );

    el()
        .key(SwitcherKey::raw())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.42 } else { 0.20 }))
        .backdrop_blur(10.0)
        .center()
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| s.quiet(AppMsg::CloseSwitcher))
        .child(card)
}
