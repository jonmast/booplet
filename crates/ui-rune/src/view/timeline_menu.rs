//! The message popovers: context menu, reaction picker, "who reacted" and the
//! source sheet.
//!
//! Every one is anchored to a keyed piece of the timeline (`MessageBubbleKey`,
//! `ReactionPillKey`) and mounted at the root, because an overlay inside a
//! scroll viewport would be clipped and could not cover the message list. Their
//! state lives in [`crate::timeline_menu`]; Escape's layer stack is
//! [`crate::shortcuts::layers`].

use booplet_ui_model::model::Msg;
use rune::{Align, Color, El, Side, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    MessageMenuItemKey, MessageMenuKey, MessageMenuScrimKey, ReactionPickerCellKey,
    ReactionPickerKey, ReactionPickerScrimKey, ReactionPillKey, ReactorRowKey, ReactorsKey,
    SourceCloseKey, SourceSheetKey, SourceTextKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::timeline_menu::{self, Menus};
use crate::tooltip::Tip;

const MENU_W: f32 = 238.0;
const PICKER_W: f32 = 272.0;
const LIST_W: f32 = 210.0;

/// Every message popover, in paint order. The caller adds these to the root
/// after the shell, before the find bar and the modal surfaces.
pub fn overlays(s: &AppState, sk: &Skin) -> Vec<El> {
    let mut out = Vec::new();
    if let Some(id) = s.menus.message.as_deref()
        && let Some(msg) = s.timeline.iter().find(|m| m.id == id)
    {
        out.push(
            el().key(MessageMenuScrimKey::raw())
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::MessageMenu(None), tx)
                }),
        );
        out.push(context_menu(s, msg, sk));
    }
    if s.can_react()
        && let Some(id) = s.menus.picker.as_deref()
        && let Some(msg) = s.timeline.iter().find(|m| m.id == id)
    {
        out.push(
            el().key(ReactionPickerScrimKey::raw())
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::ReactionPicker(None), tx)
                }),
        );
        out.push(reaction_picker(s, msg, sk));
    }
    if let Some(reactors) = s.menus.reactors.as_ref()
        && let Some(msg) = s.timeline.iter().find(|m| m.id == reactors.msg_id)
    {
        out.push(reactors_list(s, msg, &reactors.emoji, sk));
    }
    out
}

/// The source sheet is a modal surface, mounted with the other modal layers.
pub fn source_sheet(s: &AppState, sk: &Skin, w: f32, h: f32) -> El {
    let Some(id) = s.menus.source.as_deref() else {
        return el();
    };
    let Some(msg) = s.timeline.iter().find(|m| m.id == id) else {
        return el();
    };
    let cw = (w - 48.0).clamp(288.0, 560.0);
    let ch = (h - 96.0).clamp(260.0, 560.0);
    let body = col()
        .w_full()
        .min_h(0.0)
        .grow(1.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .scroll_edge_fade(12.0)
        .child(
            text(timeline_menu::source_json(msg))
                .key(SourceTextKey::raw())
                .font(TextStyle::new(11.0, 400.0).mono())
                .color(sk.text)
                .selectable(true)
                .selection_color(sk.accent.alpha(0.35))
                .wrap(),
        );
    let card = col()
        .key(SourceSheetKey::raw())
        .w(cw)
        .max_w(cw)
        .h(ch)
        .max_h(ch)
        .min_h(0.0)
        .radius(16.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(24.0, 64.0, Color::BLACK.alpha(0.5))
        .transition(motion::sheet_rise())
        .px(16.0)
        .py(14.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    text("Message source")
                        .font(TextStyle::new(14.5, 650.0))
                        .color(sk.text)
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    el().key(SourceCloseKey::raw())
                        .size(24.0, 24.0)
                        .radius(7.0)
                        .center()
                        .hover(sk.hover)
                        .press_scale(0.9)
                        .tip("Close message source")
                        .child(
                            text("✕")
                                .font(TextStyle::new(11.0, 600.0))
                                .color(sk.dim)
                                .a11y_hidden(),
                        )
                        .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                            s.update(AppMsg::ShowSource(None), tx)
                        }),
                ),
        )
        .child(
            text(format!("{} · {}", msg.sender, msg.id))
                .font(TextStyle::new(10.5, 500.0))
                .color(sk.faint)
                .truncate(),
        )
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(body);
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(if sk.dark { 0.46 } else { 0.22 }))
        .backdrop_blur(8.0)
        .center()
        .transition(motion::overlay_fade())
        .modal_tx(true, |s: &mut AppState, tx: &mut Tx| {
            s.update(AppMsg::ShowSource(None), tx)
        })
        .child(card)
}

// ---------------------------------------------------------------------------
// Context menu
// ---------------------------------------------------------------------------

fn context_menu(s: &AppState, msg: &Msg, sk: &Skin) -> El {
    let mut menu = col()
        .key(MessageMenuKey::raw())
        .w(MENU_W)
        .px(5.0)
        .py(5.0)
        .gap(1.0)
        .radius(12.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(16.0, 42.0, Color::BLACK.alpha(0.45))
        .anchored(
            crate::keys::MessageBubbleKey::new(&msg.id),
            Side::Bottom,
            if msg.mine { Align::End } else { Align::Start },
            6.0,
        )
        .origin(if msg.mine { 0.86 } else { 0.14 }, 0.0)
        .transition(motion::pop_in(0.9))
        // Arrows rove across the quick reactions and the named items; Return
        // presses the focused one (a menu, not a list that clamps).
        .focus_group();

    // Beeper's six quick reactions first, then the named items. A live account
    // without `live-write` is reaction-read-only, so the menu does not offer
    // reactions there instead of failing after the click.
    if s.can_react() {
        let mut quick = row().w_full().gap(2.0).items_center();
        for emoji in timeline_menu::QUICK {
            let id = msg.id.clone();
            quick = quick.child(
                el().key(MessageMenuItemKey::new(format!("{}-quick-{emoji}", msg.id)))
                    .size(32.0, 30.0)
                    .radius(7.0)
                    .center()
                    .hover(sk.hover)
                    .press_scale(0.86)
                    .tip(format!("React with {emoji}"))
                    .button()
                    .child(
                        text(emoji.to_string())
                            .font(TextStyle::new(16.0, 400.0))
                            .a11y_hidden(),
                    )
                    .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                        s.update(
                            AppMsg::React {
                                chat_id: s.selected.clone(),
                                msg_id: id.clone(),
                                emoji: emoji.to_string(),
                            },
                            tx,
                        );
                        s.update(AppMsg::MessageMenu(None), tx);
                    }),
            );
        }
        menu = menu.child(quick).child(separator(sk));
    }

    let reply = (
        msg.sender.clone(),
        crate::util::one_line(&msg.body, 60),
        msg.id.clone(),
    );
    menu = menu.child(item(
        &msg.id,
        "reply",
        "↩",
        "Reply",
        s.reply_block(),
        false,
        sk,
        move |s, tx| {
            s.update(
                AppMsg::ReplyTo {
                    sender: reply.0.clone(),
                    excerpt: reply.1.clone(),
                    msg_id: Some(reply.2.clone()),
                },
                tx,
            );
            s.update(AppMsg::MessageMenu(None), tx);
        },
    ));
    if s.can_react() {
        let react_id = msg.id.clone();
        menu = menu.child(item(
            &msg.id,
            "react-more",
            "☺",
            "React…",
            None,
            false,
            sk,
            move |s, tx| s.update(AppMsg::ReactionPicker(Some(react_id.clone())), tx),
        ));
    }
    let forward_id = msg.id.clone();
    menu = menu.child(item(
        &msg.id,
        "forward",
        "↪",
        "Forward",
        s.forward_block(msg),
        false,
        sk,
        move |s, tx| {
            s.update(
                AppMsg::Forward(crate::forward::ForwardMsg::Open(forward_id.clone())),
                tx,
            )
        },
    ));
    menu = menu.child(separator(sk));

    let copy_id = msg.id.clone();
    menu = menu.child(item(
        &msg.id,
        "copy-text",
        "⧉",
        "Copy text",
        msg.body.is_empty().then_some("Nothing to copy"),
        false,
        sk,
        move |s, tx| {
            s.update(
                AppMsg::CopyMessage {
                    msg_id: copy_id.clone(),
                    link: false,
                },
                tx,
            )
        },
    ));
    if let Some(url) = timeline_menu::first_link(msg) {
        let copy_id = msg.id.clone();
        menu = menu.child(item(
            &msg.id,
            "copy-link",
            "🔗",
            "Copy link",
            None,
            false,
            sk,
            move |s, tx| {
                s.update(
                    AppMsg::CopyMessage {
                        msg_id: copy_id.clone(),
                        link: true,
                    },
                    tx,
                )
            },
        ));
        menu = menu.child(item(
            &msg.id,
            "open-link",
            "↗",
            "Open link",
            None,
            false,
            sk,
            move |_s, tx| {
                let _ = tx.open_url(&url);
            },
        ));
    }
    // While this attachment's original is streaming the item becomes the
    // cancel control: a second press is what stops it (booplet-nhu).
    let saving = s
        .pending_save
        .as_ref()
        .is_some_and(|p| p.key == crate::file_save::key(&msg.id));
    if msg.media == booplet_ui_model::model::Media::File {
        let save_id = msg.id.clone();
        let label = if saving { "Cancel save" } else { "Save file" };
        menu = menu.child(item(
            &msg.id,
            "save-file",
            "⤓",
            label,
            None,
            false,
            sk,
            move |s, _tx| crate::file_save::save(s, &save_id),
        ));
    }
    if msg.media == booplet_ui_model::model::Media::Voice {
        let save_id = msg.id.clone();
        let label = if saving {
            "Cancel save"
        } else {
            "Save voice message"
        };
        menu = menu.child(item(
            &msg.id,
            "save-voice",
            "⤓",
            label,
            None,
            false,
            sk,
            move |s, _tx| crate::file_save::save(s, &save_id),
        ));
    }
    let source_id = msg.id.clone();
    menu = menu.child(item(
        &msg.id,
        "view-source",
        "{}",
        "View source",
        None,
        false,
        sk,
        move |s, tx| s.update(AppMsg::ShowSource(Some(source_id.clone())), tx),
    ));

    // A network that cannot edit or delete at all drops the item; a
    // message-level limit (too old, nothing to edit) keeps it greyed with the
    // reason.
    let caps = s.caps();
    if msg.mine && (caps.edit || caps.delete) {
        menu = menu.child(separator(sk));
    }
    if msg.mine && caps.edit {
        let edit_id = msg.id.clone();
        menu = menu.child(item(
            &msg.id,
            "edit",
            "✎",
            "Edit message",
            s.edit_block(msg),
            false,
            sk,
            move |s, tx| {
                s.update(AppMsg::EditMessage(edit_id.clone()), tx);
                s.update(AppMsg::MessageMenu(None), tx);
            },
        ));
    }
    if msg.mine && caps.delete {
        let delete_id = msg.id.clone();
        menu = menu.child(item(
            &msg.id,
            "delete",
            "⌫",
            "Delete message",
            s.delete_block(msg),
            true,
            sk,
            move |s, tx| {
                s.update(AppMsg::DeleteLocally(delete_id.clone()), tx);
                s.update(AppMsg::MessageMenu(None), tx);
            },
        ));
    }
    menu
}

fn separator(sk: &Skin) -> El {
    el().w_full().my(3.0).h(1.0).fill(sk.border)
}

#[allow(clippy::too_many_arguments)]
fn item(
    msg_id: &str,
    name: &str,
    glyph: &str,
    label: &str,
    disabled: Option<&'static str>,
    danger: bool,
    sk: &Skin,
    f: impl Fn(&mut AppState, &mut Tx) + 'static,
) -> El {
    let enabled = disabled.is_none();
    let fg = if !enabled {
        sk.faint.alpha(0.7)
    } else if danger {
        sk.danger
    } else {
        sk.text
    };
    row()
        .key(MessageMenuItemKey::new(format!("{msg_id}-{name}")))
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(9.0)
        .items_center()
        .radius(7.0)
        .hover(if enabled {
            sk.hover
        } else {
            Color::TRANSPARENT
        })
        .press_scale(if enabled { 0.985 } else { 1.0 })
        // The label is the item's accessible name and its tooltip; a disabled
        // item carries the reason so hovering explains why it is grey.
        .tip_blocked(label, disabled)
        .button()
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            if enabled {
                f(s, tx);
            }
        })
        .child(
            text(glyph.to_string())
                .font(TextStyle::new(11.0, 500.0))
                .color(fg.alpha(0.8))
                .w(16.0)
                .a11y_hidden(),
        )
        .child(
            text(label.to_string())
                .font(TextStyle::new(12.0, 500.0))
                .color(fg),
        )
}

// ---------------------------------------------------------------------------
// Reaction picker
// ---------------------------------------------------------------------------

fn reaction_picker(s: &AppState, msg: &Msg, sk: &Skin) -> El {
    if !s.can_react() {
        return el();
    }
    let mut quick = row().w_full().gap(3.0).items_center();
    for emoji in timeline_menu::QUICK {
        quick = quick.child(picker_cell(s, msg, emoji, 36.0, 34.0, 18.0, sk));
    }
    let mut grid = col().w_full().equal_columns(8).gaps(3.0, 3.0);
    let mut seen: Vec<&'static str> = Vec::new();
    for emoji in booplet_core::emoji::popular() {
        if seen.len() >= 24 {
            break;
        }
        let glyph = emoji.as_str();
        if seen.contains(&glyph) {
            continue;
        }
        seen.push(glyph);
        grid = grid.child(picker_cell(s, msg, glyph, 29.0, 29.0, 15.0, sk));
    }
    col()
        .key(ReactionPickerKey::raw())
        .w(PICKER_W)
        .px(9.0)
        .py(9.0)
        .gap(7.0)
        .radius(14.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(18.0, 46.0, Color::BLACK.alpha(0.46))
        .anchored(
            crate::keys::MessageBubbleKey::new(&msg.id),
            Side::Top,
            if msg.mine { Align::End } else { Align::Start },
            6.0,
        )
        .origin(if msg.mine { 0.86 } else { 0.14 }, 1.0)
        .transition(motion::picker_growth())
        .focus_group()
        .child(
            row()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(
                    text("React")
                        .font(TextStyle::new(11.5, 600.0))
                        .color(sk.dim)
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text("esc to close")
                        .font(TextStyle::new(9.5, 500.0))
                        .color(sk.faint),
                ),
        )
        .child(quick)
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(grid)
}

fn picker_cell(_s: &AppState, msg: &Msg, emoji: &str, w: f32, h: f32, font: f32, sk: &Skin) -> El {
    let id = msg.id.clone();
    let key_emoji = emoji.to_string();
    el().key(ReactionPickerCellKey::new(format!("{}-{emoji}", msg.id)))
        .size(w, h)
        .radius(7.0)
        .center()
        .hover(sk.hover)
        .press_scale(0.84)
        .tip(format!("React with {emoji}"))
        .button()
        .child(
            text(emoji.to_string())
                .font(TextStyle::new(font, 400.0))
                .a11y_hidden(),
        )
        .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
            s.update(
                AppMsg::React {
                    chat_id: s.selected.clone(),
                    msg_id: id.clone(),
                    emoji: key_emoji.clone(),
                },
                tx,
            );
            s.update(AppMsg::ReactionPicker(None), tx);
        })
}

// ---------------------------------------------------------------------------
// Who reacted
// ---------------------------------------------------------------------------

fn reactors_list(s: &AppState, msg: &Msg, emoji: &str, sk: &Skin) -> El {
    let Some(reaction) = msg.reactions.iter().find(|r| r.emoji == emoji) else {
        return el();
    };
    let names = timeline_menu::reactor_names(s, s.selected_chat(), msg, reaction);
    let mut list = col().w_full().gap(1.0);
    for (i, (name, mine)) in names.iter().enumerate() {
        list = list.child(
            row()
                .key(ReactorRowKey::new(format!("{}-{emoji}-{i}", msg.id)))
                .w_full()
                .h(24.0)
                .px(6.0)
                .gap(7.0)
                .items_center()
                .radius(6.0)
                .child(
                    text(emoji.to_string())
                        .font(TextStyle::new(12.0, 400.0))
                        .a11y_hidden(),
                )
                .child(
                    text(name.clone())
                        .font(TextStyle::new(11.5, if *mine { 600.0 } else { 450.0 }))
                        .color(if *mine { sk.accent } else { sk.text })
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }
    col()
        .key(ReactorsKey::raw())
        .w(LIST_W)
        .px(6.0)
        .py(6.0)
        .gap(3.0)
        .radius(11.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(12.0, 34.0, Color::BLACK.alpha(0.4))
        .anchored(
            ReactionPillKey::new(format!("{}-{emoji}", msg.id)),
            Side::Top,
            Align::Start,
            4.0,
        )
        .origin(0.2, 1.0)
        .transition(motion::pop_in(0.94))
        .child(
            text(if names.len() == 1 {
                "1 reaction".to_string()
            } else {
                format!("{} reactions", names.len())
            })
            .font(TextStyle::new(9.5, 600.0))
            .color(sk.faint)
            .px(6.0)
            .py(2.0),
        )
        .child(list)
}

/// The reaction chip's hover hook: a non-pinned list opens on entry and closes
/// on leave; a pinned one (secondary press or the Menu key) ignores the pointer.
pub fn hover_reactors(s: &mut AppState, msg_id: &str, emoji: &str, over: bool, tx: &mut Tx) {
    if over {
        s.update(
            AppMsg::OpenReactors {
                msg_id: msg_id.to_string(),
                emoji: emoji.to_string(),
                pinned: false,
            },
            tx,
        );
        return;
    }
    let close = s
        .menus
        .reactors
        .as_ref()
        .is_some_and(|r| !r.pinned && r.msg_id == msg_id && r.emoji == emoji);
    if close {
        s.update(AppMsg::CloseReactors, tx);
    }
}

/// The reaction chip's secondary-press hook: pin the list at the pointer's chip.
pub fn pin_reactors(s: &mut AppState, msg_id: &str, emoji: &str, tx: &mut Tx) {
    s.update(
        AppMsg::OpenReactors {
            msg_id: msg_id.to_string(),
            emoji: emoji.to_string(),
            pinned: true,
        },
        tx,
    );
}

/// The menu's own state, exposed for tests and the view's `overlays` call.
pub fn is_open(menus: &Menus) -> bool {
    menus.any()
}
