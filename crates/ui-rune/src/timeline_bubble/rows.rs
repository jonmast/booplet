//! The non-bubble timeline rows (booplet-8zm).
//!
//! Redacted and undecryptable placeholders, membership notices, day dividers,
//! the sticker bubble and the per-index row dispatcher.

use booplet_ui_model::model::Msg;

use super::*;

pub fn deleted_row(msg: &Msg, sk: &Skin) -> El {
    let seed = crate::util::hash64(&msg.sender);
    let line = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .px(12.0)
        .py(2.0)
        .child(el().w(26.0))
        .child(
            row()
                .h(26.0)
                .px(10.0)
                .radius(13.0)
                .fill(sk.card.alpha(0.5))
                .border(1.0, sk.border.alpha(0.7))
                .items_center()
                .gap(6.0)
                .child(el().w(9.0).h(1.5).radius(0.75).fill(sk.faint))
                .child(
                    text(if msg.mine {
                        "You deleted a message".to_string()
                    } else {
                        format!("{} deleted a message", short_name(&msg.sender, seed))
                    })
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint),
                ),
        );
    line.transition(crate::motion::history())
}

pub(super) fn short_name(name: &str, seed: u64) -> String {
    let _ = seed;
    name.split_whitespace().next().unwrap_or(name).to_string()
}

/// A notice (someone joined, changed the subject): centred and quiet.
pub fn notice_row(msg: &Msg, sk: &Skin) -> El {
    row()
        .w_full()
        .py(5.0)
        .px(24.0)
        .center()
        .child(
            text(msg.body.clone())
                .font(TextStyle::new(10.5, 500.0))
                .color(sk.faint)
                .max_lines(2),
        )
        .transition(crate::motion::enter_smooth())
}

/// The day divider: two rules and a centred label pill.
pub fn day_divider(label: &str, sk: &Skin) -> El {
    row()
        .w_full()
        .py(11.0)
        .px(14.0)
        .items_center()
        .gap(9.0)
        .child(el().grow(1.0).h(1.0).fill(sk.border))
        .child(
            el().h(21.0)
                .px(9.0)
                .radius(10.5)
                .fill(sk.card)
                .border(1.0, sk.border)
                .center()
                .child(
                    text(label.to_string())
                        .font(TextStyle::new(10.5, 600.0))
                        .color(sk.faint),
                ),
        )
        .child(el().grow(1.0).h(1.0).fill(sk.border))
        .transition(crate::motion::enter_smooth())
}

/// Draw one timeline index, dispatching on its plan.
pub fn row_for(s: &AppState, index: usize, sk: &Skin, max_w: f32) -> El {
    let Some(msg) = s.timeline.get(index) else {
        return el();
    };
    let plan = crate::timeline_rows::plan(&s.timeline, index);
    let mut content = col().w_full().gap(2.0);
    if plan.day {
        content = content.child(day_divider(&crate::util::day_label(msg.day, s.now), sk));
    }
    match plan.kind {
        RowKind::Hidden => return el(),
        RowKind::Notice => content = content.child(notice_row(msg, sk)),
        RowKind::Deleted => content = content.child(deleted_row(msg, sk)),
        RowKind::Message => {
            if msg.media == Media::Sticker && !msg.utd {
                content = content.child(sticker_row(s, msg, &plan, sk));
            } else {
                content = content.child(message_row(s, msg, &plan, sk, max_w));
            }
        }
    }
    content
}

/// A sticker sits alone: no bubble, no meta, no avatar clutter.
pub(super) fn sticker_row(s: &AppState, msg: &Msg, plan: &RowPlan, sk: &Skin) -> El {
    let mut stack = col().gap(3.0).child(
        el().key(crate::keys::MessageBubbleKey::new(&msg.id))
            .child(timeline_media::sticker(s, msg, sk)),
    );
    if !msg.reactions.is_empty() {
        stack = stack.child(timeline_reactions::row_for(s, msg, sk, msg.mine));
    }
    let row_el = if msg.mine {
        row().w_full().justify_end().px(12.0).py(1.0).child(stack)
    } else {
        row()
            .w_full()
            .items_end()
            .gap(8.0)
            .px(12.0)
            .py(1.0)
            .child(el().w(26.0))
            .child(
                col()
                    .gap(2.0)
                    .max_w(200.0)
                    .child(if plan.first {
                        text(msg.sender.clone())
                            .font(TextStyle::new(11.0, 650.0))
                            .color(sender_color(crate::util::hash64(&msg.sender), sk.dark))
                            .px(4.0)
                    } else {
                        el()
                    })
                    .child(stack),
            )
    };
    let menu_id = msg.id.clone();
    row_el
        .on_secondary_press(move |s: &mut AppState, _p, tx: &mut rune::Tx| {
            s.update(AppMsg::MessageMenu(Some(menu_id.clone())), tx)
        })
        .transition(crate::motion::history())
}
