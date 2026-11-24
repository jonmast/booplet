//! The forward picker's view (booplet-njt): a modal over the shell.
//!
//! Recent chats first, filtered by name, with the target room's reason in the
//! row when it cannot accept the content. A target that cannot receive the
//! message stays visible and greyed (Beeper's rule: explain, never hide), and a
//! press toasts the same sentence the row carries.

use rune::{Color, El, Key, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::forward::{ForwardMsg, Target};
use crate::keys::{
    ForwardCheckKey, ForwardInputKey, ForwardPickerCardKey, ForwardPickerKey, ForwardRowKey,
    ForwardSendKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::view::widgets::{self, chat_avatar, icon_search};

/// The card's widest form, matching the switcher and the new-chat dialog.
pub const CARD_MAX_W: f32 = 480.0;
/// The gap the card keeps from the window's edges on a narrow window.
pub const CARD_MARGIN: f32 = 16.0;

pub fn dialog(s: &AppState, sk: &Skin, window_w: f32) -> El {
    let rows = s.forward_rows();
    let mut list = col().w_full().gap(2.0);
    for (index, target) in rows.iter().enumerate() {
        list = list.child(target_row(s, target, index, sk));
    }
    if rows.is_empty() {
        list = list.child(
            row().h(46.0).w_full().center().child(
                text("No chats match")
                    .font(TextStyle::new(13.0, 400.0))
                    .color(sk.faint),
            ),
        );
    }

    let field = widgets::text_input(&s.forward.query, TextStyle::new(14.0, 400.0), sk)
        .key(ForwardInputKey::raw())
        .w_full()
        .single_line()
        .label("Search chats to forward to")
        .placeholder("Search chats", sk.faint)
        .caret(sk.accent, sk.accent.alpha(0.25))
        .on_edit(|s: &mut AppState| &mut s.forward.query)
        .on_input_change(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Forward(ForwardMsg::Changed), tx)
        })
        .on_input_key(|s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx| {
            crate::shortcuts::on_input_key(s, e, tx)
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Forward(ForwardMsg::Accept), tx)
        });

    let card_w = (window_w - CARD_MARGIN * 2.0).clamp(240.0, CARD_MAX_W);
    let card = col()
        .key(ForwardPickerCardKey::raw())
        .w(card_w)
        .max_w(card_w)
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
                .w_full()
                .px(8.0)
                .items_center()
                .gap(8.0)
                .child(
                    text("Forward message")
                        .font(TextStyle::new(13.5, 650.0))
                        .color(sk.text)
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text(message_label(s))
                        .font(TextStyle::new(10.5, 500.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(
            row()
                .w_full()
                .px(8.0)
                .h(34.0)
                .items_center()
                .gap(8.0)
                .child(icon_search(sk.dim))
                .child(field),
        )
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(list)
        .child(footer(s, sk));

    el().key(ForwardPickerKey::raw().as_str())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.42 } else { 0.20 }))
        .backdrop_blur(10.0)
        .center()
        .transition(motion::overlay_fade())
        .modal(true, |s: &mut AppState| {
            s.quiet(AppMsg::Forward(ForwardMsg::Close))
        })
        .child(card)
}

/// The card's footer: the key hints, and the batch send once at least one chat
/// is checked. The button is the pointer path for Ctrl+Enter.
fn footer(s: &AppState, sk: &Skin) -> El {
    let hint = |text: &str| {
        rune::text(text)
            .font(TextStyle::new(10.0, 500.0))
            .color(sk.faint)
    };
    let checked = s.forward.checked.len();
    let mut row_el = row()
        .w_full()
        .pt(4.0)
        .px(8.0)
        .gap(10.0)
        .items_center()
        .child(hint("↑↓ choose"))
        .child(hint("space select"))
        .child(hint("↵ forward"))
        .child(hint("ctrl+↵ send"))
        .child(hint("esc close"));
    if checked > 0 {
        row_el = row_el.child(el().grow(1.0)).child(
            el().key(ForwardSendKey::raw().as_str())
                .h(26.0)
                .px(12.0)
                .radius(13.0)
                .fill(sk.accent)
                .hover(sk.accent.mix(Color::WHITE, 0.12))
                .center()
                .press_scale(0.96)
                .tip(format!("Send to {checked} chats"))
                .button()
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Forward(ForwardMsg::AcceptAll), tx)
                })
                .child(
                    text(format!("Send to {checked}"))
                        .font(TextStyle::new(11.0, 650.0))
                        .color(Color::WHITE),
                ),
        );
    }
    row_el
}

/// A short description of what is being forwarded, for the title bar.
fn message_label(s: &AppState) -> String {
    let Some(content) = s.forward.content.as_ref() else {
        return String::new();
    };
    let body = content.body().trim();
    match (content.is_media(), body.is_empty()) {
        (true, true) => "an attachment".to_owned(),
        (true, false) => format!("“{}”", crate::util::one_line(body, 26)),
        (false, _) => format!("“{}”", crate::util::one_line(body, 32)),
    }
}

fn target_row(s: &AppState, target: &Target, index: usize, sk: &Skin) -> El {
    let active = index == s.forward.active;
    let enabled = target.enabled();
    let checked = s.forward.is_checked(&target.chat_id);
    let reason = target.reason;
    let label = if !enabled {
        format!(
            "Forward to {} — {}",
            target.name,
            reason.unwrap_or("This chat cannot accept it")
        )
    } else if checked {
        format!("Forward to {}, selected", target.name)
    } else {
        format!("Forward to {}", target.name)
    };
    let row_el = row()
        .key(ForwardRowKey::new(&target.chat_id))
        .h(44.0)
        .w_full()
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .fill(if active { sk.hover } else { Color::TRANSPARENT })
        .hover(if enabled {
            sk.hover
        } else {
            Color::TRANSPARENT
        })
        .press_scale(if enabled { 1.0 } else { 0.985 })
        // The reason is the accessible label, so a greyed row explains itself
        // to a pointer and to a screen reader alike. A checked row says so too.
        .tip_blocked(&label, reason)
        // Space is the check box's activation key (the pointer has its own
        // check control below); Return still forwards to this row alone.
        .on_key(move |s: &mut AppState, e: &rune::KeyEvent, tx: &mut Tx| {
            if matches!(&e.key, Key::Text(t) if t == " ")
                && !e.mods.cmd
                && !e.mods.ctrl
                && !e.mods.alt
                && !e.mods.shift
            {
                s.update(AppMsg::Forward(ForwardMsg::Toggle(index)), tx);
                true
            } else {
                false
            }
        })
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Forward(ForwardMsg::Pick(index)), tx)
        });
    let avatar = s
        .chat(&target.chat_id)
        .map(|chat| chat_avatar(chat, 26.0, sk))
        .unwrap_or_else(|| el().size(26.0, 26.0));
    let fg = if enabled {
        sk.text
    } else {
        sk.faint.alpha(0.75)
    };
    let mut meta = row().gap(6.0).items_center().child(
        text(target.network.label())
            .font(TextStyle::new(11.0, 400.0))
            .color(sk.dim),
    );
    if let Some(reason) = reason {
        meta = meta
            .child(text("·").font(TextStyle::new(11.0, 400.0)).color(sk.faint))
            .child(
                text(reason.to_owned())
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.danger),
            );
    }
    row_el
        .child(check_box(target, index, checked, enabled, sk))
        .child(avatar)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(target.name.clone())
                        .font(TextStyle::new(13.0, 500.0))
                        .color(fg)
                        .truncate(),
                )
                .child(meta),
        )
        .child(
            el().h(18.0)
                .px(6.0)
                .radius(5.0)
                .fill(sk.card)
                .center()
                .child(
                    text(if checked {
                        "✓"
                    } else if enabled {
                        "↵"
                    } else {
                        "—"
                    })
                    .font(TextStyle::new(9.5, 500.0))
                    .color(if checked { sk.accent } else { sk.faint }),
                ),
        )
}

/// The row's check control. It is a pointer target of its own (a press here
/// toggles without forwarding); the row's Space press is the keyboard twin.
fn check_box(target: &Target, index: usize, checked: bool, enabled: bool, sk: &Skin) -> El {
    let mut check = el()
        .key(ForwardCheckKey::new(&target.chat_id).as_str())
        .size(16.0, 16.0)
        .radius(4.0)
        .border(
            1.5,
            if checked {
                sk.accent
            } else if enabled {
                sk.dim
            } else {
                sk.faint.alpha(0.5)
            },
        )
        .fill(if checked {
            sk.accent
        } else {
            Color::TRANSPARENT
        })
        .center()
        .focusable(false);
    if enabled {
        check = check.on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Forward(ForwardMsg::Toggle(index)), tx)
        });
    }
    if checked {
        check.child(
            text("✓")
                .font(TextStyle::new(10.0, 700.0))
                .color(Color::WHITE)
                .a11y_hidden(),
        )
    } else {
        check
    }
}
