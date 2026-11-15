//! The composer: genuinely multi-line, with Rune's own editor underneath.
//!
//! Plain Return submits (`on_submit`), Shift+Return and Option+Return insert a
//! line break, auto-grow shows one to five lines, and Ctrl+Z / Ctrl+Shift+Z,
//! Ctrl+A, Ctrl+C/V are Rune's `TextEdit` history and clipboard. These are not
//! screenshot claims: `tests/composer.rs` drives the real `Runtime` with key
//! events and asserts the text after each one.

use rune::{Color, El, TextStyle, Tx, auto_grow, col, el, row, text, text_input};

use crate::app::{AppMsg, AppState};
use crate::keys::ComposerKey;
use crate::theme::Skin;

pub fn composer(s: &AppState, sk: &Skin, wide: bool) -> El {
    let can_send = s.can_compose();
    let field = text_input(&s.composer, TextStyle::new(13.5, 400.0))
        .key(ComposerKey::raw())
        .w_full()
        .label("Message")
        .role("textbox")
        .placeholder(
            if can_send {
                "Message…"
            } else {
                "Read-only account"
            },
            sk.faint,
        )
        .caret(sk.accent, sk.accent.alpha(0.22))
        .selection_color(sk.accent.alpha(0.28))
        .on_edit(|s: &mut AppState| &mut s.composer)
        .on_input_change(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::DraftChanged, tx))
        .on_submit(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Send, tx));

    let empty = s.composer.text.trim().is_empty();
    let send_fill = if empty || !can_send {
        sk.faint
    } else {
        sk.accent_top
    };
    let send = el()
        .size(30.0, 30.0)
        .radius(15.0)
        .gradient(send_fill, if empty || !can_send { sk.faint } else { sk.accent_bottom })
        .center()
        .press_scale(0.9)
        .label("Send")
        .child(text("↑").font(TextStyle::new(14.0, 700.0)).color(Color::WHITE))
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Send, tx));

    // The emoji button. The picker itself is package P3; it will be an in-window
    // anchored overlay growing out of this button (`El::above` + `El::origin`),
    // never a centred popover.
    let emoji = el()
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .hover(sk.hover)
        .press_scale(0.9)
        .label("Emoji")
        .child(text("☺").font(TextStyle::new(14.0, 500.0)).color(sk.dim))
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::Toast("Emoji picker — package P3".into()), tx)
        });

    let mut bar = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .items_end()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .px(12.0)
                .py(8.0)
                .radius(16.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .shadow(1.0, 6.0, Color::BLACK.alpha(0.12))
                .child(auto_grow(field, 1, 5)),
        )
        .child(emoji)
        .child(send);

    if wide {
        // A quiet hint; compact mode has no room for it.
        bar = bar.child(
            el()
                .absolute(14.0, -16.0)
                .child(
                    text("Enter to send · Shift+Enter for a new line")
                        .font(TextStyle::new(9.5, 400.0))
                        .color(sk.faint),
                ),
        );
    }
    bar
}
