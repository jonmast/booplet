//! One message bubble: the reply quote, the body (with inline links), the media
//! variant, the link-preview card, the reactions and the time/edited/tick meta.
//!
//! The meta *nests*: a short last line leaves room at the bubble's trailing edge,
//! so the clock, an "edited" mark and the delivery ticks sit on that line instead
//! of taking a row of their own (WhatsApp, Telegram and Signal all do this). When
//! the last line is too long the meta falls back to a right-aligned row, and on a
//! picture with no caption it overlays the picture's corner behind a scrim. That
//! keeps one line of text to one line of bubble.
//!
//! Bubble *variants* live here so the view shell stays about rows and scrolling:
//! text, image, gallery, video, voice, file, sticker, an edited body, a
//! redacted placeholder, an undecryptable placeholder and a failed send.
//!
//! `body.rs` draws the text, quote and link card, `meta.rs` the clock/edited/
//! tick line and the upload ring, `action.rs` the action bar, and `rows.rs` the
//! non-bubble rows (redacted, notice, day divider, sticker); `mod.rs` keeps
//! [`message_row`] (booplet-8zm).

use booplet_ui_model::model::{Media, Msg};
use rune::{Color, El, Link, PillStyle, Span, TextStyle, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    LinkCardKey, MessageBodyKey, MetaTimeKey, MsgActionKey, MsgActionsKey, ReplyQuoteKey, TicksKey,
    UploadRingDotKey, UploadRingKey,
};
use crate::theme::{Skin, avatar_color, sender_color};
use crate::timeline_media;
use crate::timeline_reactions;
use crate::timeline_rows::{RowKind, RowPlan};
use crate::tooltip::Tip;

/// The bubble's radius; a run's tail corner is pulled in to 5.
const RADIUS: f32 = 15.0;
/// The radius a continuation row and a tail corner use, as iMessage's stack.
const TIGHT: f32 = 5.0;
/// The bubble's horizontal padding. `text_w` and the inline meta's fit test both
/// subtract two of these, so a change here keeps them in step.
const PAD_X: f32 = 12.0;
/// The bubble's vertical padding (`px`/`py`); the meta's inset starts from it.
const PAD_Y: f32 = 8.0;
/// Room between the body's last glyph and the nested meta (WhatsApp's ~7 points
/// reads as a breath, not a collision), and between the meta's own items.
const INLINE_GAP: f32 = 7.0;
const META_GAP: f32 = 4.0;
/// Extra room the fit test keeps beyond the meta's own width: shaping and device
/// rounding can differ from the measured advance by a fraction of a point.
const META_CLEARANCE: f32 = 2.0;
/// Where the hover action bar floats: on the bubble's top-right corner, inset
/// `BAR_INSET` from its right edge and raised `BAR_RISE` so its bottom edge
/// stops at the top padding. It is out of flow so a hover never moves a row,
/// and it covers only the bubble's padding and the gap above, never the body's
/// text: hovering must not cost a selection drag its target. It hangs off the
/// right edge for both sides: your own bubble's right edge is the row's, and a
/// bar anchored there grows into the free space instead of past the window.
const BAR_INSET: f32 = 10.0;
/// The bar's height (a 23-point control in 2 points of padding).
const BAR_H: f32 = 27.0;
const BAR_RISE: f32 = BAR_H - PAD_Y;

/// The body's text style. The nested meta's fit is measured with exactly this,
/// so the bubble and the measurement cannot drift apart.
mod action;
mod body;
mod meta;
mod rows;

use self::action::*;
use self::body::*;
use self::meta::*;

pub use body::links_in;
pub use rows::{day_divider, deleted_row, notice_row, row_for};

pub fn message_row(s: &AppState, msg: &Msg, plan: &RowPlan, sk: &Skin, max_w: f32) -> El {
    let mine = msg.mine;
    // The bubble's inner width: its own padding plus the 1-point border column the
    // meta's 2-point clearance accounts for.
    let text_w = (max_w - (PAD_X * 2.0 + 2.0)).max(120.0);
    let fill = if mine { sk.accent_bottom } else { sk.card };
    let flashed = s.flash.as_deref() == Some(msg.id.as_str());

    let mut inner = col().gap(5.0);
    // What the content ends in decides where the meta can go: a text line can
    // nest it, a captionless picture can wear it, everything else gets a row.
    let mut ends_with_body = false;
    let mut ends_with_picture = false;

    if let Some(quote) = reply_quote(msg, sk, mine, text_w) {
        inner = inner.child(quote);
    }

    if msg.utd {
        inner = inner.child(
            row()
                .gap(6.0)
                .items_center()
                .child(text("🔒").font(TextStyle::new(11.0, 400.0)).a11y_hidden())
                .child(
                    text("Waiting for the keys to this message")
                        .font(TextStyle::new(12.0, 400.0))
                        .color(if mine {
                            Color::WHITE.alpha(0.85)
                        } else {
                            sk.faint
                        }),
                ),
        );
    } else {
        match msg.media {
            Media::Image | Media::Video if plan.gallery.is_some() => {
                let tiles = crate::timeline_rows::gallery_tiles(
                    &s.timeline,
                    plan.gallery.unwrap_or((0, 0)),
                )
                .collect::<Vec<_>>();
                inner = inner.child(timeline_media::gallery(s, &tiles, sk, max_w, mine));
                ends_with_picture = true;
            }
            Media::Image | Media::Video => {
                inner = inner.child(timeline_media::single(s, msg, sk, max_w, mine));
                ends_with_picture = true;
            }
            Media::Voice => {
                inner = inner.child(timeline_media::voice(s, msg, sk, mine));
            }
            Media::File => {
                inner = inner.child(timeline_media::file(s, msg, sk, mine));
            }
            Media::Sticker => {
                // A sticker that reached the bubble path (grouped, or with a
                // caption) still has to draw: an empty arm is a blank bubble.
                inner = inner.child(timeline_media::sticker(s, msg, sk));
            }
            Media::None => {}
        }
        // A sticker has no caption line, and a file's body *is* its name, which
        // the card already draws: repeating either as body text is a duplicate.
        if !matches!(msg.media, Media::Sticker | Media::File) && !msg.body.is_empty() {
            inner = inner.child(body_text(msg, sk, text_w, mine));
            ends_with_body = true;
            ends_with_picture = false;
        }
        if let Some(card) = link_card(s, msg, sk, mine, text_w) {
            inner = inner.child(card);
            // The card is the last thing in the bubble: a row under it, never an
            // overlay over it.
            ends_with_body = false;
            ends_with_picture = false;
        }
    }

    let items = meta_items(msg, plan);
    let mut inline_need = None;
    // Meta that draws over the content (nested on the last line, or on a bare
    // picture) is a child of the *bubble*, not of the content column: the bubble
    // is the box the meta aligns to. The column shrinks to its widest in-flow
    // child, which would put the meta at the text's edge instead of the bubble's.
    let mut overlay = None;
    let spot = if items.is_empty() {
        None
    } else if items.contains(&MetaItem::Retry) || msg.utd {
        Some(MetaSpot::OwnRow)
    } else if ends_with_body {
        let meta_w = meta_width(s, msg, &items);
        let fit = body_fit(msg, text_w, meta_w);
        if fit.fits {
            inline_need = Some((fit.content_w, meta_w));
            Some(MetaSpot::Inline)
        } else {
            Some(MetaSpot::OwnRow)
        }
    } else if ends_with_picture {
        Some(MetaSpot::OnMedia)
    } else {
        Some(MetaSpot::OwnRow)
    };
    if let Some(spot) = spot {
        match spot {
            MetaSpot::Inline => {
                overlay = Some(
                    // Inset by the bubble's own padding: the containing block is
                    // the padding box, and the clock belongs on the content edge.
                    meta(s, msg, sk, mine, &items, false).pin(None, None, Some(PAD_X), Some(PAD_Y)),
                );
            }
            MetaSpot::OnMedia => {
                overlay = Some(
                    el()
                        // A scrim, not a flat band: the pill rides the picture's
                        // corner and only the meta's own corner darkens, as
                        // Signal's does.
                        .px(5.0)
                        .py(1.0)
                        .radius(8.0)
                        .fill(Color::BLACK.alpha(0.42))
                        .pin(None, None, Some(PAD_X + 8.0), Some(PAD_Y + 6.0))
                        .child(meta(s, msg, sk, mine, &items, true)),
                );
            }
            MetaSpot::OwnRow => {
                inner = inner.child(
                    row()
                        .w_full()
                        .justify_end()
                        .child(meta(s, msg, sk, mine, &items, false)),
                );
            }
        }
    }

    let actions_id = msg.id.clone();
    let showing = s.actions_msg.as_deref() == Some(msg.id.as_str());
    let mut bubble = el()
        .key(crate::keys::MessageBubbleKey::new(&msg.id))
        .label(if showing {
            "Hide message actions"
        } else {
            "Show message actions"
        })
        .press_scale(0.997)
        // One Tab stop per message would make Tab unusable: only the selected
        // message (its bar is shown) can take focus, so the Menu key resolves
        // against it and Ctrl+Shift+↑/↓ + Tab reaches its actions (booplet-x0u).
        .focusable(showing)
        .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
            let next = if s.actions_msg.as_deref() == Some(actions_id.as_str()) {
                None
            } else {
                Some(actions_id.clone())
            };
            s.update(AppMsg::ShowActions(next), tx)
        })
        .max_w(max_w)
        .px(PAD_X)
        .py(PAD_Y)
        .corners(corners(mine, plan))
        .continuous_corners()
        .fill(fill)
        .gradient(
            if mine { sk.accent_top } else { sk.card },
            if mine { sk.accent_bottom } else { sk.card },
        )
        .border(if mine { 0.0 } else { 1.0 }, sk.border)
        .shadow(
            if mine { 2.0 } else { 1.0 },
            10.0,
            Color::BLACK.alpha(if sk.dark { 0.28 } else { 0.10 }),
        );
    // A nested meta sits in room the bubble makes for it, so a one-line message
    // is wider by exactly the clock (and ticks) beside it, never narrower than its
    // text, and never wider than the bubble's cap.
    if let Some((content_w, meta_w)) = inline_need {
        let needed = content_w + INLINE_GAP + meta_w + PAD_X * 2.0 + 2.0;
        bubble = bubble.min_w(needed.min(max_w));
    }
    // The bubble's padding box is the meta's containing block. It goes after the
    // content column so it paints over the picture, and the min width above keeps
    // its column clear of the text.
    bubble = bubble.child(inner);
    if let Some(overlay) = overlay {
        bubble = bubble.child(overlay);
    }
    if flashed {
        // No key on the bubble itself: a key change would remount it and drop a
        // selection inside it. The border and glow spring to the accent and back.
        bubble = bubble
            .border(1.5, sk.accent.alpha(0.9))
            .shadow(3.0, 16.0, sk.accent.alpha(0.45))
            .motion(rune::tok::motion::POP);
    }
    let reactions =
        (!msg.reactions.is_empty()).then(|| timeline_reactions::row_for(s, msg, sk, mine));
    // The action bar is mounted always and floats out of flow on the bubble's
    // top corner. Hover is Rune's paint-only group reveal, so crossing messages
    // commits no view and re-flows nothing. It used to mount in flow on
    // `on_hover_change`, and a bar appearing under the pointer moved every row
    // below it: the press or selection drag that followed resolved against
    // geometry that had already shifted (docs/architecture.md §10).
    //
    // The bar rises out of the row's box into the gap above, so a plain
    // `hover_group` on the row would drop the hover as the pointer climbs onto
    // it. The row and the bar's wrapper share one group key instead: the pointer
    // over either lights both.
    let hover_key = format!("msg-hover-{}", msg.id);
    let bar = s.can_compose().then(|| {
        let bar = action_bar(s, msg, sk, showing);
        // A bar opened by a press (`AppMsg::ShowActions`: the click and, later,
        // the keyboard path) rests shown. Otherwise it rests at zero opacity and
        // the shared group paints it in, with no state and no handler: a hidden
        // bar also takes no press, so a click never lands on an unseen action.
        let bar = if showing {
            bar
        } else {
            bar.group_opacity(0.0, 1.0)
        };
        el().hover_group_shared(hover_key.as_str())
            .pin(None, Some(-BAR_RISE), Some(BAR_INSET), None)
            .child(bar)
    });
    // The bubble's padding box is the bar's containing block, so the bar tracks
    // the bubble's own corner whatever its width.
    if let Some(bar) = bar {
        bubble = bubble.child(bar);
    }

    // The avatar hangs off the *group's first bubble*, not off the row below it
    // (the reaction chips are a separate layer). The GTK reference keeps the
    // avatar in the message's own row and the chips inside the bubble; drawing
    // the chips under the whole row instead dragged the avatar down beside them.
    // So: avatar + bubble share one row, and the chips sit under the bubble,
    // indented past the avatar column.
    const AVATAR_W: f32 = 26.0;
    const AVATAR_GAP: f32 = 8.0;

    let row_el = if mine {
        let mut stack = col().gap(3.0).child(bubble);
        if let Some(reactions) = reactions {
            stack = stack.child(reactions);
        }
        row().w_full().justify_end().px(12.0).py(1.0).child(stack)
    } else {
        let seed = msg
            .sender_id
            .as_deref()
            .map(crate::util::hash64)
            .unwrap_or_else(|| crate::util::hash64(&msg.sender));
        let mut body = col().gap(2.0).max_w(max_w + AVATAR_W + AVATAR_GAP);
        if plan.first {
            body = body.child(
                el().pl(AVATAR_W + AVATAR_GAP).child(
                    text(msg.sender.clone())
                        .font(TextStyle::new(11.0, 650.0))
                        .color(sender_color(seed, sk.dark))
                        .px(4.0)
                        .truncate(),
                ),
            );
        }
        let net = s
            .selected_chat()
            .map(|c| c.network)
            .unwrap_or(booplet_ui_model::model::Network::Other);
        // The bubble and the chips keep the old 3 pt rhythm; only the avatar
        // moves up to the bubble so a chip row cannot drag it down.
        let mut group = col().gap(3.0).child(
            row()
                .items_end()
                .gap(AVATAR_GAP)
                .child(el().w(AVATAR_W).child(if plan.first {
                    // The live profile's avatar, when its bytes have arrived; the
                    // gradient initials are the placeholder until then (and for
                    // every mock row).
                    match msg
                        .sender_avatar
                        .as_ref()
                        .and_then(|avatar| s.avatar_image(&avatar.mxc, 26.0))
                    {
                        Some(image) => el()
                            .size(26.0, 26.0)
                            .child(
                                el().size(26.0, 26.0)
                                    .radius(13.0)
                                    .clip_rounded(13.0)
                                    .pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                            )
                            .child(
                                el().absolute(11.0, 11.0)
                                    .size(15.0, 15.0)
                                    .child(crate::view::widgets::network_badge_at(net, sk.bg, sk)),
                            ),
                        None => crate::view::widgets::avatar(seed, &msg.sender, 26.0, net, sk),
                    }
                } else {
                    el()
                }))
                .child(bubble),
        );
        if let Some(reactions) = reactions {
            group = group.child(reactions.pl(AVATAR_W + AVATAR_GAP));
        }
        body = body.child(group);
        row()
            .w_full()
            .px(12.0)
            .py(if plan.first { 3.0 } else { 1.0 })
            .child(body)
    };

    // A secondary press (right-click, Ctrl-click, long-press) or the Menu key /
    // Shift+F10 while a bubble has focus opens the message menu. Rune's
    // secondary gesture resolves the innermost `on_secondary_press`, so a
    // reaction chip's own hook wins and a link still opens the app menu.
    let menu_id = msg.id.clone();
    let mut row_el = row_el.on_secondary_press(move |s: &mut AppState, _p, tx: &mut rune::Tx| {
        s.update(AppMsg::MessageMenu(Some(menu_id.clone())), tx)
    });

    if s.can_compose() {
        row_el = row_el.hover_group_shared(hover_key);
    }

    // A message that arrived while the window was open slides and fades in;
    // history that was already there mounts without motion. A flash (a reply
    // jump landing) is drawn by the bubble's own border, so it keeps its key.
    row_el.transition(if msg.fresh && msg.ts > s.fresh_after {
        crate::motion::enter_pop()
    } else {
        crate::motion::history()
    })
}

#[cfg(test)]
mod tests;
