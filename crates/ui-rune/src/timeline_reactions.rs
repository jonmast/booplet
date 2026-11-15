//! Reaction pills under a bubble: counts, a "mine" ring, an overflow chip and
//! the spring every number change gets.
//!
//! The pill is keyed by emoji so it keeps its slot; the *count* inside it is
//! keyed by `(count, mine)`, so a toggle mounts a new glyph that pops in while
//! the pill's width eases on the layout spring. That is the same trick the
//! inbox's unread pill uses, and it is what makes a reaction feel alive.

use beeper_lite_ui_model::model::Msg;
use rune::{El, TextStyle, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{ReactionMoreKey, ReactionPillKey};
use crate::motion;
use crate::theme::Skin;

/// Beeper's timeline shows four pills and folds the rest into `+N`.
pub const VISIBLE: usize = 4;

fn pill(label: String, mine: bool, sk: &Skin) -> El {
    let fill = if mine {
        sk.accent.alpha(0.24)
    } else {
        sk.card
    };
    let border = if mine { sk.accent.alpha(0.7) } else { sk.border };
    row()
        .h(24.0)
        .px(7.0)
        .radius(12.0)
        .fill(fill)
        .border(1.0, border)
        .items_center()
        .gap(4.0)
        .center()
        .hover(if mine {
            sk.accent.alpha(0.3)
        } else {
            sk.hover
        })
        .press_scale(0.9)
        .child(
            text(label)
                .font(TextStyle::new(11.0, 550.0))
                .color(if mine { sk.accent } else { sk.dim }),
        )
}

/// The reaction row for one message: up to `VISIBLE` pills, the overflow chip,
/// and the quick-react `＋` that adds the first reaction.
pub fn row_for(s: &AppState, msg: &Msg, sk: &Skin, _mine: bool) -> El {
    let expanded = s.expanded_reactions.contains(&msg.id);
    let shown = if expanded {
        msg.reactions.len()
    } else {
        msg.reactions.len().min(VISIBLE)
    };
    let mut out = row().gap(4.0).px(2.0).flex_wrap().items_center();
    for reaction in msg.reactions.iter().take(shown) {
        let msg_id = msg.id.clone();
        let emoji = reaction.emoji.clone();
        let count = reaction.count;
        let mine = reaction.mine;
        let pill_el = pill(
            String::new(),
            mine,
            sk,
        )
        .key(ReactionPillKey::new(format!("{}-{}", msg.id, reaction.emoji)).as_str())
        .label(if mine {
            format!("{} reaction, yours — press to remove", reaction.emoji)
        } else {
            format!("{} reaction — press to add yours", reaction.emoji)
        })
        .on_press_tx({
            let msg_id = msg_id.clone();
            let emoji = emoji.clone();
            move |s: &mut AppState, tx: &mut rune::Tx| {
                s.update(
                    AppMsg::React {
                        chat_id: s.selected.clone(),
                        msg_id: msg_id.clone(),
                        emoji: emoji.clone(),
                    },
                    tx,
                )
            }
        })
        .child(
            text(reaction.emoji.clone())
                .font(TextStyle::new(12.0, 500.0))
                .a11y_hidden(),
        )
        .child(
            // Keyed by the count and mine, so a new number pops in.
            el()
                .key(format!("c{count}-{mine}"))
                .transition(motion::pop_in(0.55))
                .motion(rune::tok::motion::POP)
                .child(
                    text(count.to_string())
                        .font(TextStyle::new(11.0, 600.0).features("'tnum' 1"))
                        .color(if mine { sk.accent } else { sk.dim })
                        .a11y_hidden(),
                ),
        );
        out = out.child(pill_el.transition(motion::pop_in(0.7)));
    }
    if msg.reactions.len() > shown {
        let hidden: u32 = msg.reactions.iter().skip(shown).map(|r| r.count).sum();
        let id = msg.id.clone();
        out = out.child(
            pill(format!("+{hidden}"), false, sk)
                .key(ReactionMoreKey::new(&msg.id).as_str())
                .label(format!("{hidden} more reactions — press to show"))
                .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.update(AppMsg::ExpandReactions(id.clone()), tx);
                }),
        );
    } else if expanded && msg.reactions.len() > VISIBLE {
        let id = msg.id.clone();
        out = out.child(
            pill("Show less".into(), false, sk)
                .key(ReactionMoreKey::new(&msg.id).as_str())
                .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.update(AppMsg::ExpandReactions(id.clone()), tx);
                }),
        );
    }
    out.transition(motion::enter_smooth())
}
