//! The composer: genuinely multi-line, with Rune's own editor underneath.
//!
//! Plain Return submits (`on_submit`), Shift+Return and Option+Return insert a
//! line break, auto-grow shows one to five lines, and Ctrl+Z / Ctrl+Shift+Z,
//! Ctrl+A, Ctrl+C/V are Rune's `TextEdit` history and clipboard. These are not
//! screenshot claims: `tests/composer.rs` drives the real `Runtime` with key
//! events and asserts the text after each one.
//!
//! ## The emoji surfaces are part of the composer, not popovers over the window
//!
//! The GTK picker "worked" but opened in the middle of the message pane. Here the panel is
//! `El::anchored` to the composer's top edge, exactly as wide as the composer, and it scales
//! out of the emoji button (`El::origin` at the button's corner, `motion::picker_growth()`),
//! reversing on close. The composer never loses focus: while the picker is open, keystrokes
//! are read by [`input_key`] and filter the grid instead of reaching the draft, so the caret
//! keeps blinking in the input the panel belongs to.
//!
//! The `:shortcode:` popup is the same idea at a smaller scale: it hugs the caret
//! (`Cx::caret`), lists the core dataset's ranked hits, and takes Up/Down/Enter/Tab/Escape
//! before the editor does — without ever becoming focusable itself.

use rune::{
    Align, Color, Cx, El, Key, KeyEvent, PillStyle, ScrollSpec, Side, SurfaceFit, TextStyle, Tx,
    auto_grow, col, el, row, text,
};

use crate::app::{AppMsg, AppState};
use crate::compose_mode::{self, AttachKind, Mode};
use crate::emoji::{self, GROUPS, TONES};
use crate::keys::{
    AttachButtonKey, AttachMenuKey, AttachOptionKey, AttachScrimKey, CompletionKey,
    CompletionRowKey, ComposerBoxKey, ComposerCountKey, ComposerDropHintKey, ComposerKey,
    EmojiButtonKey, MentionKey, MentionRowKey, ModeBarKey, PickerCellKey, PickerKey, PickerRingKey,
    PickerScrimKey, PickerTabKey, PickerToneKey, SendButtonKey, StagedChipKey, StagedSizeKey,
    StagedThumbKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;
use crate::view::widgets;

const PAD: f32 = 10.0;
const CELL_H: f32 = 30.0;
const GAP: f32 = 4.0;
const GRID_ROWS: f32 = 6.0;
/// Home/End step: more cells than the grid ever holds, so the clamp lands on the end.
const JUMP: i32 = 1_000;

/// A mention row's avatar, in points. `AppState::plan_member_avatars` asks the
/// backend for the same size, so the request key and the paint key agree.
pub const MENTION_AVATAR_PT: f32 = 22.0;

/// The composer's width, which the picker matches. The sidebar and its hairline
/// divider are fixed, so the chat column is what is left of the window. (There is
/// no icon rail in this port, so the compact column is the full width.)
const ATTACH_SIZE: f32 = 28.0;
const SEND_SIZE: f32 = 30.0;
const CARD_PY: f32 = 8.0;

pub fn panel_width(w: f32) -> f32 {
    let chat = if w >= crate::app::WIDE_AT {
        w - crate::app::SIDEBAR_W - 1.0
    } else {
        w
    };
    chat.min((w - 16.0).max(240.0)).max(240.0)
}

pub fn composer(s: &AppState, sk: &Skin, wide: bool, w: f32) -> El {
    let can_send = s.can_compose();
    // The picker's grid columns, so arrow keys move by one visual row. The view knows the
    // window width; the key handler does not, so it travels with the message.
    let columns = emoji::columns(panel_width(w));
    let style = TextStyle::new(13.5, 400.0);
    // The card bottom-aligns its children so the buttons stay by the last line as the draft
    // grows; padding the field to the button's height puts a line's centre on the icon's.
    let field_pad = ((ATTACH_SIZE - style.line_px()) / 2.0).max(0.0);
    let field = widgets::text_input(&s.composer, style, sk)
        .key(ComposerKey::raw())
        .w_full()
        .label("Message")
        .role("textbox")
        // No placeholder while focused: the caret is drawn at the text origin,
        // so a placeholder underneath it reads as doubled glyphs (reviewer B
        // caught this in the bake-off).
        .placeholder(
            if s.composer.focused {
                ""
            } else if s.context_hit.is_some() {
                "Viewing an older message — Back to latest to reply"
            } else if can_send {
                "Message…"
            } else {
                "Read-only account"
            },
            sk.faint,
        )
        .caret(sk.accent, sk.accent.alpha(0.22))
        .selection_color(sk.accent.alpha(0.28))
        // A mention is a `Mark::Pill` carrying the user id: the chip marks it
        // as one token, and Rune's editor deletes it whole with one Backspace.
        .pill_style({
            let accent = sk.accent;
            move |id| {
                if id.starts_with('@') {
                    PillStyle::default().bg(accent.alpha(0.20)).fg(accent)
                } else {
                    PillStyle::default()
                }
            }
        })
        .on_edit(|s: &mut AppState| &mut s.composer)
        .on_input_key(move |s: &mut AppState, e: &KeyEvent, tx: &mut Tx| {
            input_key(s, e, tx, columns)
        })
        .on_input_change(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::ComposeChanged, tx))
        // A pasted image or file becomes a staged attachment, not text in the
        // draft. Returning true stops Rune's editor from inserting the PNG's
        // bytes as characters; plain text paste takes the normal path.
        .on_input_paste(|s: &mut AppState, content, tx| {
            if let Some(image) = content.image() {
                let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(image.png());
                s.stage_pasted(bytes, tx);
                true
            } else if let Some(first) = content.files().first() {
                s.stage_dropped(std::slice::from_ref(first), tx);
                true
            } else {
                false
            }
        })
        .on_submit(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Submit, tx));

    let empty = s.composer.text.trim().is_empty();
    let send_fill = if empty || !can_send {
        sk.faint
    } else {
        sk.accent_top
    };
    let send = el()
        .key(SendButtonKey::raw())
        .size(SEND_SIZE, SEND_SIZE)
        .radius(SEND_SIZE / 2.0)
        .gradient(
            send_fill,
            if empty || !can_send {
                sk.faint
            } else {
                sk.accent_bottom
            },
        )
        .center()
        .press_scale(0.9)
        .tip("Send")
        .button()
        .child(
            text("↑")
                .font(TextStyle::new(14.0, 700.0))
                .color(Color::WHITE),
        )
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Submit, tx));

    // The emoji button. The picker is anchored to the composer above this button and scales
    // out of its corner; while it is open the button wears the accent so the panel reads as
    // this button's, not as a detached window.
    let open = s.picker.open;
    let emoji = el()
        .key(EmojiButtonKey::raw())
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .fill(if open {
            sk.accent.alpha(0.22)
        } else {
            Color::TRANSPARENT
        })
        .hover(sk.hover)
        .press_scale(0.9)
        .tip(if open {
            "Close emoji picker"
        } else {
            "Emoji picker"
        })
        .button()
        .child(text("☺").font(TextStyle::new(14.0, 500.0)).color(if open {
            sk.accent
        } else {
            sk.dim
        }))
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::TogglePicker, tx));

    let attach = attach_button(s, sk);
    let count = compose_mode::count(&s.composer.text);
    let over = count > compose_mode::MAX_CHARS;
    let drop = s.drop_hover;
    let mut card = row()
        .grow(1.0)
        .min_w(0.0)
        .px(6.0)
        .py(CARD_PY)
        .gap(4.0)
        .items_end()
        .radius(16.0)
        .fill(if drop { sk.accent.alpha(0.10) } else { sk.card })
        .border(
            1.0,
            if drop {
                sk.accent
            } else if open {
                sk.accent.alpha(0.55)
            } else {
                sk.border
            },
        )
        .shadow(1.0, 6.0, Color::BLACK.alpha(0.12))
        .child(attach)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .py(field_pad)
                .child(auto_grow(field, 1, 5)),
        );
    if drop {
        // The drop target says what it will do while the drag is over it.
        card = card.child(
            el().key(ComposerDropHintKey::raw())
                .pb(2.0)
                .label("Drop to attach")
                .child(
                    text("Drop to attach")
                        .font(TextStyle::new(10.0, 600.0))
                        .color(sk.accent),
                ),
        );
    }
    if count >= compose_mode::COUNT_AT {
        // The counter only appears for a long message, so it never crowds a normal one.
        card = card.child(
            el().key(ComposerCountKey::raw())
                .pb(2.0)
                .label(format!("{count} characters"))
                .child(
                    text(count.to_string())
                        .font(TextStyle::new(10.0, 500.0))
                        .color(if over { sk.danger } else { sk.faint }),
                ),
        );
    }
    // Outside the card, the emoji and send buttons are lifted by the card's inner padding so
    // their centres share the attach button's line (the last line of the draft).
    let input = row()
        .w_full()
        .px(6.0)
        .py(10.0)
        .gap(8.0)
        .items_end()
        .child(card)
        .child(el().pb(CARD_PY).child(emoji))
        .child(
            el().pb(CARD_PY + (ATTACH_SIZE - SEND_SIZE) / 2.0)
                .child(send),
        );

    // The whole composer is one box, so the picker's anchor is above a reply/edit bar too,
    // not just above the input row. It is also the drop target: a file dropped anywhere on
    // the composer stages it, and the border says so while the drag is over it.
    let mut boxed = col()
        .key(ComposerBoxKey::raw())
        .w_full()
        .min_w(0.0)
        .on_drop_files(|s: &mut AppState, files, tx| s.stage_dropped(files, tx))
        .on_drop_hover(|s: &mut AppState, over, tx| s.update(AppMsg::DropHover(over), tx));
    if let Some(mode) = &s.mode {
        boxed = boxed.child(mode_bar(mode, sk));
    }
    if let Some(staged) = &s.staged {
        boxed = boxed.child(staged_chip(s, staged, sk));
    }
    let _ = wide;
    boxed.child(input)
}

/// The composer's reply/edit bar: an accent spine, who/what, and a dismiss. It sits above the
/// input row (below the picker's anchor) and is the visible half of `compose_mode::Mode`.
fn mode_bar(mode: &Mode, sk: &Skin) -> El {
    let accent = if mode.is_edit() {
        // Amber for an edit, so the two modes never look like the same bar.
        rune::oklch(0.74, 0.13, 62.0)
    } else {
        sk.accent
    };
    row()
        .key(ModeBarKey::raw())
        .w_full()
        .px(14.0)
        .pt(8.0)
        .pb(2.0)
        .gap(10.0)
        .items_center()
        .transition(motion::enter_smooth())
        .child(el().w(3.0).h(30.0).radius(1.5).fill(accent))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .min_w(0.0)
                        .child(
                            text(mode.label())
                                .font(TextStyle::new(10.5, 700.0))
                                .color(accent),
                        )
                        .child(
                            text(mode.headline().to_string())
                                .font(TextStyle::new(11.5, 600.0))
                                .color(sk.text)
                                .truncate()
                                .grow(1.0)
                                .min_w(0.0),
                        ),
                )
                .child(
                    text(mode.detail().to_string())
                        .font(TextStyle::new(11.0, 400.0))
                        .color(sk.faint)
                        .truncate(),
                ),
        )
        .child(
            el().size(22.0, 22.0)
                .radius(11.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.88)
                .tip("Cancel reply or edit")
                .button()
                .child(
                    text("✕")
                        .font(TextStyle::new(11.0, 600.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                )
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::CancelMode, tx)),
        )
}

/// The attach button, at the leading edge of the input card. It opens a menu of mock files;
/// it never opens a file dialog (QA has no portal, and the live account is read-only).
fn attach_button(s: &AppState, sk: &Skin) -> El {
    let open = s.attach_menu;
    let can = s.can_attach_any();
    let blocked = s.attach_button_block();
    el().key(AttachButtonKey::raw())
        .size(ATTACH_SIZE, ATTACH_SIZE)
        .radius(ATTACH_SIZE / 2.0)
        .center()
        .fill(if open {
            sk.accent.alpha(0.22)
        } else {
            Color::TRANSPARENT
        })
        .hover(if can { sk.hover } else { Color::TRANSPARENT })
        .press_scale(if can { 0.9 } else { 1.0 })
        // A greyed button still names why it cannot be used.
        .tip(match (open, blocked) {
            (true, _) => "Close attachments".to_string(),
            (false, Some(reason)) => format!("Attach a file — {reason}"),
            (false, None) => "Attach a file".to_string(),
        })
        .button()
        .child(
            text("📎")
                .font(TextStyle::new(13.0, 400.0))
                .color(if !can {
                    sk.faint
                } else if open {
                    sk.accent
                } else {
                    sk.dim
                })
                .a11y_hidden(),
        )
        .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::ToggleAttach, tx))
}

/// The attachments menu: three mock kinds, no portal. Anchored above the composer's top edge
/// like the picker (it clears the whole composer box, reply bar included), so it belongs to the
/// input rather than floating over the message pane.
fn attach_menu(s: &AppState, sk: &Skin) -> El {
    let mut list = col().w_full().gap(2.0);
    for (i, kind) in AttachKind::ALL.iter().enumerate() {
        let index = i;
        let kind = *kind;
        // `com.beeper.room_features` greys out a media type this network does
        // not accept (SMS has no voice entry, a text-only bridge has none at
        // all); the item stays visible so the limitation is explained.
        let blocked = s.attach_block(kind);
        list = list.child(
            row()
                .key(AttachOptionKey::new(i.to_string()))
                .w_full()
                .h(40.0)
                .px(8.0)
                .gap(10.0)
                .items_center()
                .radius(8.0)
                .hover(if blocked.is_none() {
                    sk.hover
                } else {
                    Color::TRANSPARENT
                })
                .press_scale(if blocked.is_none() { 0.98 } else { 1.0 })
                .tip_blocked(kind.label(), blocked)
                .button()
                .child(
                    el().size(26.0, 26.0)
                        .radius(7.0)
                        .fill(sk.hover)
                        .center()
                        .child(
                            text(kind.glyph())
                                .font(TextStyle::new(13.0, 400.0))
                                .color(if blocked.is_some() {
                                    sk.faint.alpha(0.7)
                                } else {
                                    sk.text
                                })
                                .a11y_hidden(),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(text(kind.label()).font(TextStyle::new(12.0, 600.0)).color(
                            if blocked.is_some() {
                                sk.faint.alpha(0.7)
                            } else {
                                sk.text
                            },
                        ))
                        .child(
                            text(if blocked.is_some() {
                                "Not supported in this chat".to_string()
                            } else {
                                kind.hint().to_string()
                            })
                            .font(TextStyle::new(10.0, 400.0))
                            .color(sk.faint)
                            .truncate(),
                        ),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    if blocked.is_none() {
                        s.update(AppMsg::StageAttach(AttachKind::ALL[index]), tx);
                    }
                }),
        );
    }
    col()
        .key(AttachMenuKey::raw())
        .w(300.0)
        .px(8.0)
        .py(8.0)
        .gap(4.0)
        .radius(14.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(14.0, 32.0, Color::BLACK.alpha(0.45))
        .anchored(ComposerBoxKey::raw(), Side::Top, Align::Start, 8.0)
        // The same 8 pt window-margin correction as the picker: the menu starts on the
        // composer's leading edge, above the attach button.
        .offset(8.0, 0.0)
        .transition(motion::pop_in(0.94))
        // Arrows rove the kinds, Space/Return stage the focused one (a menu,
        // not a list); `ToggleAttach` focuses the first item on open.
        .focus_group()
        .child(
            row()
                .w_full()
                .px(8.0)
                .pb(4.0)
                .items_center()
                .child(
                    text("Attach")
                        .font(TextStyle::new(11.0, 700.0))
                        .color(sk.dim),
                )
                .child(el().grow(1.0))
                .child(
                    text(format!(
                        "max {} · or drop a file",
                        crate::attachment::format_size(s.max_upload_size())
                    ))
                    .font(TextStyle::new(9.5, 500.0))
                    .color(sk.faint),
                ),
        )
        .child(list)
}

/// The staged attachment, above the input row: a thumbnail (the picked image's
/// own pixels when the window has a decoder, the mock photo in scenes, a glyph
/// otherwise), its name, kind and size, and a dismiss.
fn staged_chip(s: &AppState, staged: &compose_mode::Staged, sk: &Skin) -> El {
    let preview = if let Some(image) = &staged.preview {
        el().key(StagedThumbKey::raw())
            .size(44.0, 32.0)
            .radius(7.0)
            .clip_rounded(7.0)
            .pixels_fit(image.pixels(), SurfaceFit::Fill)
    } else {
        match (staged.kind, staged.photo) {
            #[cfg(not(feature = "live"))]
            (AttachKind::Photo, Some(index)) => match s.photos.get(index) {
                Some(pixels) => el()
                    .key(StagedThumbKey::raw())
                    .size(44.0, 32.0)
                    .radius(7.0)
                    .clip_rounded(7.0)
                    .pixels_fit(pixels, SurfaceFit::Fill),
                None => staged_glyph(staged, sk),
            },
            _ => staged_glyph(staged, sk),
        }
    };
    row()
        .key(StagedChipKey::raw())
        .w_full()
        .px(14.0)
        .pt(8.0)
        .pb(2.0)
        .gap(10.0)
        .items_center()
        .transition(motion::enter_smooth())
        .child(preview)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(staged.name.clone())
                        .font(TextStyle::new(11.5, 600.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(if s.composer.text.trim().is_empty() {
                        format!("{} · add a caption below", staged.detail())
                    } else if !s.caption_supported(staged.kind) {
                        // The bridge rejects or drops MSC2530 captions on this
                        // media type, so the write path sends the caption as a
                        // following text message (booplet-doi).
                        format!("{} · caption follows as its own message", staged.detail())
                    } else {
                        staged.detail()
                    })
                    .key(StagedSizeKey::raw())
                    .font(TextStyle::new(10.0, 400.0))
                    .color(sk.faint)
                    .truncate(),
                )
                .child(
                    text(if s.staged_more.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "+ {} more attachment{} in this send",
                            s.staged_more.len(),
                            if s.staged_more.len() == 1 { "" } else { "s" }
                        )
                    })
                    .font(TextStyle::new(10.0, 500.0))
                    .color(sk.accent),
                ),
        )
        .child(
            el().size(22.0, 22.0)
                .radius(11.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.88)
                .tip("Remove attachment")
                .child(
                    text("✕")
                        .font(TextStyle::new(11.0, 600.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                )
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::RemoveAttach, tx)),
        )
}

/// The non-image thumbnail: the kind's glyph in a tinted tile.
fn staged_glyph(staged: &compose_mode::Staged, sk: &Skin) -> El {
    el().key(StagedThumbKey::raw())
        .size(44.0, 32.0)
        .radius(7.0)
        .fill(sk.hover)
        .center()
        .child(
            text(staged.kind.glyph())
                .font(TextStyle::new(14.0, 400.0))
                .a11y_hidden(),
        )
}

// ---------------------------------------------------------------------------
// Key routing while an emoji surface is open
// ---------------------------------------------------------------------------

/// The composer field's key handler, before the editor.
///
/// This is what makes the picker feel attached: focus never moves, so the same keys that
/// would type into the draft filter the grid, and Enter inserts instead of sending. It runs
/// only while the field is focused; Command/Ctrl chords are left to the editor and the app
/// (Ctrl+Z, Ctrl+A, Ctrl+K all still work).
pub fn input_key(s: &mut AppState, e: &KeyEvent, tx: &mut Tx, columns: usize) -> bool {
    // The app's chords that would otherwise land in the editor (⌘↑/⌘↓ cycle the
    // inbox, ⌥↑/⌥↓ the unread ones) come from the one shortcut table (P7). It claims
    // nothing the field owns: `When::Field` rows resolve to "not mine", so
    // ⌘Z/⌘A/⌘C/⌘V, Shift+Enter and typing still fall through to the editor below.
    if crate::shortcuts::on_input_key(s, e, tx) {
        return true;
    }
    if e.mods.cmd || e.mods.ctrl {
        return false;
    }
    if s.picker.open {
        return match &e.key {
            Key::Text(t) => {
                s.update(AppMsg::PickerText(t.clone()), tx);
                true
            }
            Key::Backspace => {
                s.update(AppMsg::PickerBackspace, tx);
                true
            }
            Key::Left => {
                s.update(
                    AppMsg::PickerMove {
                        dx: -1,
                        dy: 0,
                        columns,
                    },
                    tx,
                );
                true
            }
            Key::Right => {
                s.update(
                    AppMsg::PickerMove {
                        dx: 1,
                        dy: 0,
                        columns,
                    },
                    tx,
                );
                true
            }
            Key::Up => {
                s.update(
                    AppMsg::PickerMove {
                        dx: 0,
                        dy: -1,
                        columns,
                    },
                    tx,
                );
                true
            }
            Key::Down => {
                s.update(
                    AppMsg::PickerMove {
                        dx: 0,
                        dy: 1,
                        columns,
                    },
                    tx,
                );
                true
            }
            Key::Home => {
                s.update(
                    AppMsg::PickerMove {
                        dx: -JUMP,
                        dy: 0,
                        columns,
                    },
                    tx,
                );
                true
            }
            Key::End => {
                s.update(
                    AppMsg::PickerMove {
                        dx: JUMP,
                        dy: 0,
                        columns,
                    },
                    tx,
                );
                true
            }
            Key::Enter if !e.mods.shift => {
                s.update(AppMsg::PickerAccept, tx);
                true
            }
            Key::Tab => {
                s.update(AppMsg::PickerAccept, tx);
                true
            }
            Key::Escape => {
                s.update(AppMsg::PickerClose, tx);
                true
            }
            _ => false,
        };
    }
    if s.mention.open {
        return match e.key {
            Key::Up => {
                s.update(AppMsg::MentionMove(-1), tx);
                true
            }
            Key::Down => {
                s.update(AppMsg::MentionMove(1), tx);
                true
            }
            Key::Enter if !e.mods.shift => {
                s.update(AppMsg::MentionAccept, tx);
                true
            }
            Key::Tab => {
                s.update(AppMsg::MentionAccept, tx);
                true
            }
            Key::Escape => {
                s.update(AppMsg::MentionClose, tx);
                true
            }
            _ => false,
        };
    }
    if s.completion.open {
        return match e.key {
            Key::Up => {
                s.update(AppMsg::CompletionMove(-1), tx);
                true
            }
            Key::Down => {
                s.update(AppMsg::CompletionMove(1), tx);
                true
            }
            Key::Enter if !e.mods.shift => {
                s.update(AppMsg::CompletionAccept, tx);
                true
            }
            Key::Tab => {
                s.update(AppMsg::CompletionAccept, tx);
                true
            }
            Key::Escape => {
                s.update(AppMsg::CompletionClose, tx);
                true
            }
            _ => false,
        };
    }
    if s.attach_menu {
        if e.key == Key::Escape {
            s.update(AppMsg::ToggleAttach, tx);
            return true;
        }
        return false;
    }
    if e.key == Key::Escape && s.mode.is_some() {
        s.update(AppMsg::CancelMode, tx);
        return true;
    }
    // The attached file's own layer: one Escape drops it, before Escape falls
    // through to the window (help, search, compact back…). The draft stays.
    if e.key == Key::Escape && (s.staged.is_some() || !s.staged_more.is_empty()) {
        s.update(AppMsg::RemoveAttach, tx);
        return true;
    }
    false
}

// ---------------------------------------------------------------------------
// Overlays, mounted at the root (after the composer they are anchored to)
// ---------------------------------------------------------------------------

/// The emoji layers, in paint order: the dismiss scrim, then the picker or the completion
/// popup. The caller adds these to the root after the shell so they escape the composer's
/// clipping ancestors and cover the message list, never the anchor.
pub fn overlays(s: &AppState, sk: &Skin, cx: &mut Cx<AppState>, w: f32, h: f32) -> Vec<El> {
    let mut out = Vec::new();
    if s.picker.open {
        // Any press outside the panel closes it — a popover's outside click, without a modal
        // (the composer keeps focus and typing).
        out.push(
            el().fill(Color::TRANSPARENT)
                .key(PickerScrimKey::raw())
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::PickerClose, tx)),
        );
        out.push(picker(s, sk, cx, w));
    } else if s.attach_menu {
        out.push(
            el().fill(Color::TRANSPARENT)
                .key(AttachScrimKey::raw())
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::ToggleAttach, tx)),
        );
        out.push(attach_menu(s, sk));
    } else if s.completion.open {
        if let Some(popup) = completion(s, sk, cx, w, h) {
            out.push(popup);
        }
    } else if s.mention.open
        && let Some(popup) = mention_popup(s, sk, cx, w, h)
    {
        out.push(popup);
    }
    out
}

/// The picker panel: the composer's width, anchored 8 pt above the composer box, scaled and
/// faded out of the emoji button's bottom corner.
fn picker(s: &AppState, sk: &Skin, cx: &mut Cx<AppState>, w: f32) -> El {
    let panel_w = panel_width(w);
    let origin = emoji_origin(cx, panel_w);
    let cols = emoji::columns(panel_w);
    let rows = s.picker.rows();
    let cell_w = ((panel_w - PAD * 2.0 - GAP * (cols as f32 - 1.0)) / cols as f32).max(22.0);

    let mut grid = col().w_full().equal_columns(cols).gaps(GAP, GAP);
    if rows.is_empty() {
        grid = grid.child(
            row().w_full().h(60.0).center().child(
                text(format!("No emoji match “{}”", s.picker.query))
                    .font(TextStyle::new(12.0, 400.0))
                    .color(sk.faint),
            ),
        );
    }
    for (i, e) in rows.iter().enumerate() {
        let active = i == s.picker.active;
        let index = i;
        let mut cell = el()
            .key(PickerCellKey::new(i.to_string()))
            .size(cell_w, CELL_H)
            .radius(8.0)
            .center()
            .fill(if active {
                sk.accent.alpha(0.20)
            } else {
                Color::TRANSPARENT
            })
            .hover(sk.hover)
            .press_scale(0.86)
            .tip(e.name())
            .button()
            .child(
                text(s.picker.glyph(e).to_string())
                    .font(TextStyle::new(17.0, 400.0))
                    .color(sk.text)
                    .a11y_hidden(),
            )
            .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::PickerPick(index), tx)
            });
        if active {
            // One ring, keyed: arrow keys pop it to its new cell instead of fading 60 cells.
            cell = cell.child(
                el().key(PickerRingKey::raw())
                    .absolute(0.0, 0.0)
                    .size(cell_w, CELL_H)
                    .radius(8.0)
                    .border(2.0, sk.accent)
                    .transition(motion::pop_in(0.7)),
            );
        }
        grid = grid.child(cell);
    }

    let body = col()
        .w_full()
        .max_h(CELL_H * GRID_ROWS + GAP * (GRID_ROWS - 1.0))
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(10.0)
        .child(grid);

    let header = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(
            text(if s.picker.query.trim().is_empty() {
                "Emoji".to_string()
            } else {
                format!("“{}”", s.picker.query)
            })
            .font(TextStyle::new(12.5, 600.0))
            .color(sk.text)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
        )
        .child(
            text("type to filter")
                .font(TextStyle::new(10.0, 500.0))
                .color(sk.faint),
        );

    let mut tabs = row().w_full().gap(2.0).items_center();
    tabs = tabs.child(
        el().size(28.0, 24.0)
            .radius(6.0)
            .center()
            .fill(if s.picker.group.is_none() {
                sk.hover
            } else {
                Color::TRANSPARENT
            })
            .hover(sk.hover)
            .press_scale(0.9)
            .tip("Recent and popular")
            .button()
            .child(text("🕘").font(TextStyle::new(12.0, 400.0)).a11y_hidden())
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::PickerCategory(None), tx)
            }),
    );
    for (i, group) in GROUPS.iter().enumerate() {
        let selected = s.picker.group == Some(i);
        tabs = tabs.child(
            el().key(PickerTabKey::new(i.to_string()))
                .size(28.0, 24.0)
                .radius(6.0)
                .center()
                .fill(if selected {
                    sk.accent.alpha(0.24)
                } else {
                    Color::TRANSPARENT
                })
                .hover(sk.hover)
                .press_scale(0.9)
                .tip(booplet_core::emoji::group_label(*group))
                .button()
                .child(
                    text(booplet_core::emoji::group_glyph(*group).to_string())
                        .font(TextStyle::new(12.0, 400.0))
                        .a11y_hidden(),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    // Clicking the active tab goes back to recents, so no dead tab.
                    let next = if s.picker.group == Some(i) {
                        None
                    } else {
                        Some(i)
                    };
                    s.update(AppMsg::PickerCategory(next), tx)
                }),
        );
    }

    let mut tones = row().gap(3.0).items_center();
    if let Some(wave) = booplet_core::emoji::lookup("wave") {
        for (i, tone) in TONES.iter().enumerate() {
            let selected = s.picker.tone == *tone;
            let swatch = emoji::toned(wave, *tone);
            tones = tones.child(
                el().key(PickerToneKey::new(i.to_string()))
                    .size(20.0, 20.0)
                    .radius(10.0)
                    .center()
                    .fill(if selected {
                        sk.accent.alpha(0.24)
                    } else {
                        Color::TRANSPARENT
                    })
                    .hover(sk.hover)
                    .press_scale(0.85)
                    .tip("Skin tone")
                    .button()
                    .child(
                        text(swatch.as_str().to_string())
                            .font(TextStyle::new(11.0, 400.0))
                            .a11y_hidden(),
                    )
                    .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::PickerTone(i), tx)
                    }),
            );
        }
    }

    let footer = row()
        .w_full()
        .items_center()
        .gap(8.0)
        .child(tones)
        .child(el().grow(1.0))
        .child(
            text("↑↓←→ · ⏎ insert · esc close")
                .font(TextStyle::new(9.5, 500.0))
                .color(sk.faint),
        );

    col()
        .key(PickerKey::raw())
        .w(panel_w)
        .px(PAD)
        .py(PAD)
        .gap(6.0)
        .radius(16.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(18.0, 40.0, Color::BLACK.alpha(0.45))
        // Anchor above the whole composer; pivot on the emoji button's corner so the panel
        // grows out of the button and shrinks back into it.
        .anchored(ComposerBoxKey::raw(), Side::Top, Align::Start, 8.0)
        // `El::anchored` keeps overlays 8 pt inside the window. The composer is flush with the
        // window's right edge, so a full-composer-width panel would sit 8 pt left of it; this
        // puts the drawn panel back on the composer (hit testing and the trace follow the
        // offset). `tests/composer_emoji.rs` asserts the drawn edges.
        .offset(8.0, 0.0)
        .origin(origin, 1.0)
        .transition(motion::picker_growth())
        .child(header)
        .child(tabs)
        .child(body)
        .child(footer)
}

/// The panel's x pivot in its own units: the emoji button's centre, read from the last
/// layout with the button's known offset as the first-frame fallback (so frame one already
/// grows from the right place instead of snapping).
fn emoji_origin(cx: &mut Cx<AppState>, panel_w: f32) -> f32 {
    let fallback = ((panel_w - 64.0) / panel_w.max(1.0)).clamp(0.05, 0.95);
    let boxed = cx.layout_with(ComposerBoxKey::raw().as_str(), |r| [r[0], r[2]]);
    let button = cx.layout_with(EmojiButtonKey::raw().as_str(), |r| [r[0], r[2]]);
    match (boxed, button) {
        (Some([x, w]), Some([bx, bw])) if w > 1.0 => (((bx + bw * 0.5) - x) / w).clamp(0.02, 0.98),
        _ => fallback,
    }
}

/// The `:shortcode:` list, placed just above the caret (or the composer's top edge on the
/// first frame, before a caret has been drawn).
fn completion(s: &AppState, sk: &Skin, cx: &mut Cx<AppState>, w: f32, h: f32) -> Option<El> {
    if s.completion.results.is_empty() {
        return None;
    }
    const ROW_H: f32 = 26.0;
    const VPAD: f32 = 4.0;
    let (x, y, popup_w) = caret_popup(cx, w, h, s.completion.results.len(), ROW_H, VPAD);

    let mut list = col().w_full().gap(1.0);
    for (i, e) in s.completion.results.iter().enumerate() {
        let active = i == s.completion.active;
        let index = i;
        let code = booplet_core::emoji::display_shortcode(e, &s.completion.query);
        list = list.child(
            row()
                .key(CompletionRowKey::new(i.to_string()))
                .w_full()
                .h(ROW_H)
                .px(6.0)
                .gap(8.0)
                .items_center()
                .radius(6.0)
                .fill(if active {
                    sk.accent.alpha(0.22)
                } else {
                    Color::TRANSPARENT
                })
                .child(
                    text(s.picker.glyph(e).to_string())
                        .font(TextStyle::new(14.0, 400.0))
                        .color(sk.text)
                        .a11y_hidden(),
                )
                .child(
                    text(format!(":{code}:"))
                        .font(TextStyle::new(11.5, 600.0))
                        .color(sk.text)
                        .truncate()
                        .max_w(popup_w * 0.52),
                )
                .child(
                    text(e.name().to_string())
                        .font(TextStyle::new(10.5, 400.0))
                        .color(sk.faint)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.completion.active = index;
                    s.update(AppMsg::CompletionAccept, tx)
                }),
        );
    }

    Some(
        col()
            .key(CompletionKey::raw())
            .absolute(x, y)
            .w(popup_w)
            .py(VPAD)
            .px(VPAD)
            .radius(12.0)
            .fill(sk.card)
            .border(1.0, sk.border)
            .shadow(12.0, 30.0, Color::BLACK.alpha(0.45))
            .transition(motion::pop_in(0.96))
            .child(list),
    )
}

/// Where a caret popup goes: one edge on the caret, fitted to the composer,
/// hugging the caret from above.
///
/// QA round 1 (P3-2): a fixed 300 pt popup clamped to the window opened far to
/// the left of a caret near the right edge at 400-500 pt. Size it to the
/// composer instead and keep one edge on the caret: to its right normally,
/// flipping to its left when that side has more room, so the popup hugs the
/// caret and never leaves the composer (or the window). The bottom edge stops
/// at the composer's top edge, so a first-line caret never gets a popup over
/// the field.
fn caret_popup(
    cx: &mut Cx<AppState>,
    w: f32,
    h: f32,
    rows: usize,
    row_h: f32,
    vpad: f32,
) -> (f32, f32, f32) {
    const HUG_MIN: f32 = 120.0;
    let composer = cx.layout_with(ComposerBoxKey::raw().as_str(), |r| [r[0], r[2]]);
    let [left, cw] = composer.unwrap_or([8.0, (w - 16.0).max(200.0)]);
    let right = left + cw;
    let caret = cx.caret(ComposerKey::raw().as_str());
    let caret_x = caret.map_or(left + 8.0, |c| c[0]);
    let inset = 6.0;
    let room_right = (right - inset - caret_x).max(0.0);
    let room_left = (caret_x - left - inset).max(0.0);
    let cap = 300.0_f32.min((cw - inset * 2.0).max(80.0));
    let (popup_w, x) = if room_right >= HUG_MIN || room_right >= room_left {
        (cap.min(room_right).max(80.0), caret_x)
    } else {
        let pw = cap.min(room_left).max(80.0);
        (pw, caret_x - pw)
    };
    let x = x.clamp(left, (right - popup_w).max(left));
    let popup_h = rows as f32 * row_h + vpad * 2.0;
    let composer_top = cx
        .layout_with(ComposerBoxKey::raw().as_str(), |r| r[1])
        .unwrap_or(h - 60.0);
    let ceiling = (composer_top - 6.0 - popup_h).max(8.0);
    let y = match caret {
        Some([_, cy, _, _]) => (cy - popup_h - 6.0).max(8.0).min(ceiling),
        None => ceiling,
    };
    (x, y, popup_w)
}

/// The `@` mention list, above the caret: avatar, display name and localpart.
/// A click picks the row, like the emoji completion's rows.
fn mention_popup(s: &AppState, sk: &Skin, cx: &mut Cx<AppState>, w: f32, h: f32) -> Option<El> {
    if s.mention.results.is_empty() {
        return None;
    }
    const ROW_H: f32 = 34.0;
    const VPAD: f32 = 4.0;
    let (x, y, popup_w) = caret_popup(cx, w, h, s.mention.results.len(), ROW_H, VPAD);

    let mut list = col().w_full().gap(1.0);
    for (i, member) in s.mention.results.iter().enumerate() {
        let active = i == s.mention.active;
        let index = i;
        list = list.child(
            row()
                .key(MentionRowKey::new(i.to_string()))
                .w_full()
                .h(ROW_H)
                .px(6.0)
                .gap(8.0)
                .items_center()
                .radius(6.0)
                .fill(if active {
                    sk.accent.alpha(0.22)
                } else {
                    Color::TRANSPARENT
                })
                .child(widgets::member_avatar(s, member, MENTION_AVATAR_PT, sk))
                .child(
                    col().gap(0.0).grow(1.0).min_w(0.0).child(
                        text(member.name.clone())
                            .font(TextStyle::new(12.0, 550.0))
                            .color(sk.text)
                            .truncate(),
                    ),
                )
                .child(
                    text(format!("@{}", member.localpart()))
                        .font(TextStyle::new(10.0, 400.0))
                        .color(sk.faint)
                        .truncate()
                        .max_w(popup_w * 0.36),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    s.mention.active = index;
                    s.update(AppMsg::MentionAccept, tx)
                }),
        );
    }

    Some(
        col()
            .key(MentionKey::raw())
            .absolute(x, y)
            .w(popup_w)
            .py(VPAD)
            .px(VPAD)
            .radius(12.0)
            .fill(sk.card)
            .border(1.0, sk.border)
            .shadow(12.0, 30.0, Color::BLACK.alpha(0.45))
            .transition(motion::pop_in(0.96))
            .child(list),
    )
}
