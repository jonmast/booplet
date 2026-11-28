//! The bubble's hover/pinned action bar (booplet-8zm).

use booplet_ui_model::model::Msg;

use super::*;

pub(super) fn corners(mine: bool, plan: &RowPlan) -> [f32; 4] {
    // The side facing the other messages is one continuous edge for the whole
    // run (iMessage's stack): only the run's outer corner stays round.
    let top_side = if plan.first { RADIUS } else { TIGHT };
    if mine {
        // [top-left, top-right, bottom-right, bottom-left].
        [RADIUS, top_side, TIGHT, RADIUS]
    } else {
        [top_side, RADIUS, RADIUS, TIGHT]
    }
}

/// A small icon control in the hover bar: keyed `{message id}-{action}` so a
/// test (and `--tree`) can name it.
pub(super) fn action(
    msg_id: &str,
    name: &str,
    glyph: &str,
    label: &str,
    disabled: Option<&'static str>,
    sk: &Skin,
    f: impl Fn(&mut AppState, &mut rune::Tx) + 'static,
) -> El {
    let enabled = disabled.is_none();
    el().key(MsgActionKey::new(format!("{msg_id}-{name}")).as_str())
        .size(23.0, 23.0)
        .radius(7.0)
        .center()
        .hover(if enabled {
            sk.hover
        } else {
            Color::TRANSPARENT
        })
        .press_scale(if enabled { 0.9 } else { 1.0 })
        // The tooltip and the accessible name carry the reason a greyed
        // control is unavailable, so the disabled state is explained.
        .tip_blocked(label, disabled)
        .button()
        .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
            if enabled {
                f(s, tx);
            }
        })
        .child(
            text(glyph.to_string())
                .font(TextStyle::new(11.5, 500.0))
                .color(if enabled { sk.dim } else { sk.faint.alpha(0.7) })
                .a11y_hidden(),
        )
}

/// The actions a hovered message shows: react (a mock always, and a live
/// account only on a `live-write` build), reply, and — on your own, where the
/// chat's network can — edit and delete. It is mounted always, one per row,
/// and revealed by the row's hover group (or pinned by a press); it never takes
/// layout space, so revealing it moves nothing.
///
/// React opens the picker rather than sending one fixed emoji: no reaction is
/// privileged over the others.
pub(super) fn action_bar(s: &AppState, msg: &Msg, sk: &Skin, reachable: bool) -> El {
    let reply = (
        msg.sender.clone(),
        crate::util::one_line(&msg.body, 60),
        Some(msg.id.clone()),
    );
    let mut bar = row()
        .key(MsgActionsKey::new(&msg.id).as_str())
        .gap(2.0)
        .px(4.0)
        .py(2.0)
        .radius(10.0)
        .fill(sk.card)
        .border(1.0, sk.border)
        .shadow(
            2.0,
            10.0,
            Color::BLACK.alpha(if sk.dark { 0.3 } else { 0.12 }),
        );
    // A live account without `live-write` has no reaction write, so its hover
    // bar omits the control. A network with no reaction capability keeps it,
    // greyed out, so the limitation is visible instead of silent.
    if s.can_react() {
        let react_id = msg.id.clone();
        bar = bar.child(
            action(
                &msg.id,
                "react",
                "☺",
                "React…",
                None,
                sk,
                move |s, tx| s.update(AppMsg::ReactionPicker(Some(react_id.clone())), tx),
            )
            // Only the selected message's bar is a Tab stop: every other bar
            // rests at zero group opacity and must not be reachable by keyboard.
            .focusable(reachable),
        );
    } else if !s.caps().react {
        bar = bar.child(
            action(
                &msg.id,
                "react",
                "☺",
                "React",
                Some("Reactions are not supported in this chat"),
                sk,
                |_s, _tx| {},
            )
            .focusable(reachable),
        );
    }
    bar = bar.child(
        action(
            &msg.id,
            "reply",
            "↩",
            "Reply",
            s.reply_block(),
            sk,
            move |s, tx| {
                s.update(
                    AppMsg::ReplyTo {
                        sender: reply.0.clone(),
                        excerpt: reply.1.clone(),
                        msg_id: reply.2.clone(),
                    },
                    tx,
                )
            },
        )
        .focusable(reachable),
    );
    // A network that cannot edit or delete at all drops the control; a
    // message-level limit (too old, nothing to edit) keeps it greyed with the
    // reason.
    let caps = s.caps();
    if msg.mine && caps.edit {
        let edit_id = msg.id.clone();
        bar = bar.child(
            action(
                &msg.id,
                "edit",
                "✎",
                "Edit message",
                s.edit_block(msg),
                sk,
                move |s, tx| s.update(AppMsg::EditMessage(edit_id.clone()), tx),
            )
            .focusable(reachable),
        );
    }
    if msg.mine && caps.delete {
        let del_id = msg.id.clone();
        bar = bar.child(
            action(
                &msg.id,
                "delete",
                "⌫",
                "Delete message",
                s.delete_block(msg),
                sk,
                move |s, tx| s.update(AppMsg::DeleteLocally(del_id.clone()), tx),
            )
            .focusable(reachable),
        );
    }
    bar
}
