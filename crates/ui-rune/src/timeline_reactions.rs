//! Reaction pills under a bubble: counts, a "mine" ring, an overflow chip and
//! the spring every number change gets.
//!
//! The pill is keyed by emoji so it keeps its slot; the *count* inside it is
//! keyed by `(count, mine)`, so a toggle mounts a new glyph that pops in while
//! the pill's width eases on the layout spring. That is the same trick the
//! inbox's unread pill uses, and it is what makes a reaction feel alive.

use booplet_ui_model::model::Msg;
use rune::{El, TextStyle, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{ReactionMoreKey, ReactionPillKey};
use crate::motion;
use crate::theme::Skin;
use crate::tooltip::Tip;

/// Beeper's timeline shows four pills and folds the rest into `+N`.
pub const VISIBLE: usize = 4;

/// The pill's frame: a fill, a border, hover and press. The caller adds the emoji
/// and the count as children, so the count can be keyed separately.
fn pill(mine: bool, sk: &Skin) -> El {
    let fill = if mine { sk.accent.alpha(0.24) } else { sk.card };
    let border = if mine {
        sk.accent.alpha(0.7)
    } else {
        sk.border
    };
    row()
        .h(24.0)
        .px(7.0)
        .radius(12.0)
        .fill(fill)
        .border(1.0, border)
        .items_center()
        .gap(4.0)
        .center()
        .hover(if mine { sk.accent.alpha(0.3) } else { sk.hover })
        .press_scale(0.9)
        // Reactions are toggled from the selected message's menu, not as one
        // Tab stop per pill (booplet-x0u).
        .focusable(false)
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
        let mut pill_el = pill(mine, sk)
            .key(ReactionPillKey::new(format!("{}-{}", msg.id, reaction.emoji)).as_str())
            .label(if !s.can_react() {
                format!("{} reaction (read-only)", reaction.emoji)
            } else if mine {
                format!("{} reaction, yours — press to remove", reaction.emoji)
            } else {
                format!("{} reaction — press to add yours", reaction.emoji)
            });
        // A live account without `live-write` cannot react, so the pill is a
        // read-only tally: no toggle callback at all. Hovering and the
        // secondary press still open "who reacted". With `live-write` the pill
        // toggles the account's own reaction through the gated hand-off.
        if s.can_react() {
            pill_el = pill_el.on_press_tx({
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
            });
        }
        let pill_el = pill_el
            .on_hover_change({
                let msg_id = msg_id.clone();
                let emoji = emoji.clone();
                move |s: &mut AppState, over: bool, tx: &mut rune::Tx| {
                    crate::view::timeline_menu::hover_reactors(s, &msg_id, &emoji, over, tx)
                }
            })
            .on_secondary_press({
                let msg_id = msg_id.clone();
                let emoji = emoji.clone();
                move |s: &mut AppState, _p, tx: &mut rune::Tx| {
                    crate::view::timeline_menu::pin_reactors(s, &msg_id, &emoji, tx)
                }
            })
            .child(
                text(reaction.emoji.clone())
                    .font(TextStyle::new(12.0, 500.0))
                    .a11y_hidden(),
            )
            .child(
                // Keyed by the count and mine, so a new number pops in.
                el().key(format!("c{count}-{mine}"))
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
            pill(false, sk)
                .key(ReactionMoreKey::new(&msg.id).as_str())
                .tip(format!("{hidden} more reactions — press to show"))
                .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.update(AppMsg::ExpandReactions(id.clone()), tx);
                })
                .child(
                    text(format!("+{hidden}"))
                        .font(TextStyle::new(11.0, 550.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                ),
        );
    } else if expanded && msg.reactions.len() > VISIBLE {
        let id = msg.id.clone();
        out = out.child(
            pill(false, sk)
                .key(ReactionMoreKey::new(&msg.id).as_str())
                .tip("Show fewer reactions")
                .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                    s.update(AppMsg::ExpandReactions(id.clone()), tx);
                })
                .child(
                    text("–")
                        .font(TextStyle::new(12.0, 600.0))
                        .color(sk.dim)
                        .a11y_hidden(),
                ),
        );
    }
    out.transition(motion::enter_smooth())
}
