//! The open chat: header, virtualised timeline and the messages themselves.
//!
//! Rows are built by `virtual_rows` (only mounted rows have elements), heights
//! are measured per row so a 4-line paragraph and a 3:2 photo can coexist, and
//! the viewport carries `scroll_anchor()` so a prepended page of history keeps
//! the reader's row in place.

use std::borrow::Cow;

use beeper_lite_ui_model::mock;
use beeper_lite_ui_model::model::{Media, Msg, Tick};
use rune::{Color, El, GrowthSpec, ScrollSpec, SurfaceFit, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{
    LatestKey, MessageBodyKey, MessageRowKey, OlderKey, TimelineKey, TimelineRowsKey,
};
use crate::motion;
use crate::theme::Skin;
use crate::util::{clock, day_label};
use crate::view::widgets::{chat_avatar, icon_back, icon_search};

fn photo_box(ratio: f32, max_w: f32) -> (f32, f32) {
    let w = (max_w * 0.92).min(360.0);
    let (mut pw, mut ph) = (w, w / ratio);
    if ph > 300.0 {
        ph = 300.0;
        pw = ph * ratio;
    }
    (pw.round(), ph.round())
}

fn tick_label(msg: &Msg, dim: Color) -> El {
    let (glyph, color) = match msg.tick {
        Tick::None => ("", dim),
        Tick::Sent => ("✓", dim),
        Tick::Delivered => ("✓✓", dim),
        Tick::Read => ("✓✓", Color::WHITE),
        Tick::Failed => ("!", Color::WHITE),
    };
    if msg.tick == Tick::None {
        return text("").font(TextStyle::new(10.0, 500.0)).color(dim);
    }
    // Keyed by stage: each step mounts a new glyph that springs in, so the walk
    // is a motion, not a text swap.
    el()
        .key(format!("tick-{}-{}", msg.id, msg.tick.stage()))
        .transition(motion::pop_in(0.5))
        .motion(rune::tok::motion::POP)
        .child(text(glyph).font(TextStyle::new(10.0, 500.0)).color(color))
}

fn reaction_pill(msg: &Msg, index: usize, sk: &Skin) -> El {
    let Some(reaction) = msg.reactions.get(index) else {
        return el();
    };
    let msg_id = msg.id.clone();
    let emoji = reaction.emoji.clone();
    let fill = if reaction.mine {
        sk.accent.alpha(0.22)
    } else {
        sk.card
    };
    el()
        .key(format!("re-{}-{index}", msg.id))
        .h(22.0)
        .px(6.0)
        .radius(11.0)
        .fill(fill)
        .border(1.0, sk.border)
        .center()
        .press_scale(0.9)
        .hover(sk.hover)
        .label(format!("{} {}", reaction.emoji, reaction.count))
        .on_press_tx({
            let msg_id = msg_id.clone();
            let emoji = emoji.clone();
            move |s: &mut AppState, tx: &mut Tx| {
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
            row()
                .gap(3.0)
                .items_center()
                .child(
                    text(reaction.emoji.clone())
                        .font(TextStyle::new(11.0, 500.0))
                        .color(sk.dim),
                )
                .child(
                    // Keyed by the count so a new number springs in.
                    el()
                        .key(format!("c{}", reaction.count))
                        .transition(motion::pop_in(0.5))
                        .motion(rune::tok::motion::POP)
                        .child(
                            text(reaction.count.to_string())
                                .font(TextStyle::new(11.0, 550.0))
                                .color(sk.dim),
                        ),
                ),
        )
}

fn bubble(s: &AppState, msg: &Msg, index: usize, sk: &Skin, max_w: f32) -> El {
    let mine = msg.mine;
    let text_w = (max_w - 26.0).max(120.0);
    let fill = if mine { sk.accent_bottom } else { sk.card };
    let fg = if mine { Color::WHITE } else { sk.text };
    let dim = if mine { Color::WHITE.alpha(0.72) } else { sk.dim };

    let mut inner = col().gap(5.0);

    if let Some(reply) = &msg.reply {
        inner = inner.child(
            row()
                .w_full()
                .gap(7.0)
                .items_stretch()
                .child(el().w(2.0).radius(1.0).fill(if mine {
                    Color::WHITE.alpha(0.55)
                } else {
                    sk.accent
                }))
                .child(
                    col()
                        .gap(1.0)
                        .min_w(0.0)
                        .grow(1.0)
                        .child(
                            text(reply.sender.clone())
                                .font(TextStyle::new(10.5, 600.0))
                                .color(dim),
                        )
                        .child(
                            text(reply.excerpt.clone())
                                .font(TextStyle::new(11.0, 400.0))
                                .color(dim)
                                .truncate(),
                        ),
                ),
        );
    }

    match msg.media {
        Media::None => {
            inner = inner.child(
                text(msg.body.clone())
                    .key(MessageBodyKey::new(&msg.id))
                    .font(TextStyle::new(13.5, 400.0))
                    .color(fg)
                    .wrap()
                    .max_w(text_w)
                    .selectable(true)
                    .selection_color(sk.accent.alpha(0.35)),
            );
        }
        Media::Image => {
            let p = msg.photo.unwrap_or(0).min(s.photos.len().saturating_sub(1));
            let (pw, ph) = photo_box(mock::PHOTO_RATIO[p], max_w);
            let mid = msg.id.clone();
            let open = s.lightbox.as_deref() == Some(msg.id.as_str());
            let picture = if open {
                // The picture has flown to the lightbox (`El::matched`); keep
                // its slot so the bubble does not reflow underneath.
                el().w(pw).h(ph)
            } else {
                el()
                    .key(crate::keys::MatchedPhotoKey::new(&msg.id))
                    .matched(crate::keys::MatchedPhotoKey::new(&msg.id))
                    .w(pw)
                    .h(ph)
                    .radius(10.0)
                    .clip_rounded(10.0)
                    .pixels_fit(&s.photos[p], SurfaceFit::Fill)
                    .press_scale(0.985)
                    .label("Photo, open")
                    .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::OpenLightbox(mid.clone()), tx)
                    })
            };
            inner = inner.child(picture);
            if !msg.body.is_empty() {
                inner = inner.child(
                    text(msg.body.clone())
                        .key(MessageBodyKey::new(&msg.id))
                        .font(TextStyle::new(13.0, 400.0))
                        .color(fg)
                        .wrap()
                        .max_w(text_w)
                        .selectable(true)
                        .selection_color(sk.accent.alpha(0.35)),
                );
            }
        }
        Media::Video => {
            inner = inner.child(
                el()
                    .w((max_w * 0.92).min(340.0))
                    .h(((max_w * 0.92).min(340.0)) * 0.5625)
                    .radius(10.0)
                    .clip_rounded(10.0)
                    .fill(if mine {
                        Color::BLACK.alpha(0.22)
                    } else {
                        sk.accent.alpha(0.14)
                    })
                    .center()
                    .child(
                        row()
                            .gap(8.0)
                            .items_center()
                            .child(
                                el()
                                    .size(30.0, 30.0)
                                    .radius(15.0)
                                    .fill(Color::WHITE.alpha(0.22))
                                    .center()
                                    .child(
                                        text("▶")
                                            .font(TextStyle::new(11.0, 600.0))
                                            .color(fg),
                                    ),
                            )
                            .child(
                                text("0:42")
                                    .font(TextStyle::new(11.5, 500.0))
                                    .color(dim),
                            ),
                    ),
            );
        }
        Media::Voice => {
            inner = inner.child(
                row()
                    .w(200.0)
                    .h(32.0)
                    .items_center()
                    .gap(6.0)
                    .child(
                        el()
                            .size(20.0, 20.0)
                            .radius(10.0)
                            .fill(if mine {
                                Color::WHITE.alpha(0.28)
                            } else {
                                sk.accent.alpha(0.2)
                            })
                            .center()
                            .child(
                                text("▶")
                                    .font(TextStyle::new(8.0, 600.0))
                                    .color(fg),
                            ),
                    )
                    .child(row().gap(2.0).items_center().children((0..26).map(|k| {
                        let h = 4.0 + ((k * 37 + 11) % 15) as f32;
                        el().w(2.0).h(h).radius(1.0).fill(if mine {
                            Color::WHITE.alpha(0.75)
                        } else {
                            sk.accent
                        })
                    })))
                    .child(text("0:12").font(TextStyle::new(10.5, 400.0)).color(dim)),
            );
        }
        Media::Sticker => {
            inner = inner.child(
                el()
                    .w(140.0)
                    .h(140.0)
                    .radius(12.0)
                    .fill(sk.accent.alpha(0.14))
                    .center()
                    .child(
                        text("sticker")
                            .font(TextStyle::new(11.0, 500.0))
                            .color(dim),
                    ),
            );
        }
        Media::File => {
            inner = inner.child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        el()
                            .size(28.0, 32.0)
                            .radius(5.0)
                            .fill(sk.card)
                            .border(1.0, sk.border),
                    )
                    .child(
                        text(msg.body.clone())
                            .font(TextStyle::new(12.0, 500.0))
                            .color(fg)
                            .truncate(),
                    ),
            );
        }
    }

    let mut meta = row()
        .w_full()
        .justify_end()
        .items_center()
        .gap(4.0)
        .child(
            text(clock(msg.ts))
                .font(TextStyle::new(10.0, 400.0))
                .color(dim),
        );
    if msg.edited {
        meta = meta.child(
            text("edited")
                .font(TextStyle::new(9.5, 400.0))
                .color(dim.alpha(0.8)),
        );
    }
    meta = meta.child(tick_label(msg, dim));
    inner = inner.child(meta);

    let mut stack = col().gap(3.0).child(
        el()
            .max_w(max_w)
            .px(12.0)
            .py(8.0)
            .radius(13.0)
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
            )
            .child(inner),
    );
    if !msg.reactions.is_empty() {
        let mut rr = row().gap(4.0).px(2.0).flex_wrap();
        for k in 0..msg.reactions.len() {
            rr = rr.child(reaction_pill(msg, k, sk));
        }
        stack = stack.child(rr);
    }

    let first_of_run = index == 0
        || s.timeline
            .get(index.saturating_sub(1))
            .map(|p| p.sender != msg.sender || p.mine != msg.mine)
            .unwrap_or(true);

    let row_el = if mine {
        row()
            .key(MessageRowKey::new(&msg.id))
            .w_full()
            .justify_end()
            .px(12.0)
            .py(1.0)
            .child(stack)
    } else {
        let mut body = col().gap(2.0).max_w(max_w);
        if first_of_run && !msg.sender.is_empty() && !msg.notice {
            body = body.child(
                text(msg.sender.clone())
                    .font(TextStyle::new(11.0, 600.0))
                    .color(sk.dim)
                    .px(4.0),
            );
        }
        body = body.child(stack);
        row()
            .key(MessageRowKey::new(&msg.id))
            .w_full()
            .items_end()
            .gap(8.0)
            .px(12.0)
            .py(1.0)
            .child(el().w(26.0).child(if first_of_run {
                crate::view::widgets::avatar(
                    mock::hash64(&msg.sender),
                    &msg.sender,
                    26.0,
                    s.selected_chat()
                        .map(|c| c.network)
                        .unwrap_or(beeper_lite_ui_model::model::Network::Other),
                    sk,
                )
            } else {
                el()
            }))
            .child(body)
    };
    // A message that arrived while the window was open slides and fades in;
    // history that was already there mounts without motion.
    row_el.transition(if msg.fresh {
        motion::enter_pop()
    } else {
        motion::history()
    })
}

fn day_divider(label: &str, sk: &Skin) -> El {
    row()
        .w_full()
        .py(10.0)
        .px(12.0)
        .items_center()
        .gap(8.0)
        .child(el().grow(1.0).h(1.0).fill(sk.border))
        .child(
            el()
                .h(20.0)
                .px(8.0)
                .radius(10.0)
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
}

fn notice(msg: &Msg, sk: &Skin) -> El {
    row().w_full().py(4.0).center().child(
        text(msg.body.clone())
            .font(TextStyle::new(10.5, 500.0))
            .color(sk.faint),
    )
}

fn message_row(s: &AppState, index: usize, sk: &Skin, max_w: f32) -> El {
    let Some(msg) = s.timeline.get(index) else {
        return el();
    };
    let mut content = col().w_full().gap(2.0);
    let new_day = index == 0
        || s.timeline
            .get(index - 1)
            .map(|p| p.day != msg.day)
            .unwrap_or(true);
    if new_day {
        content = content.child(day_divider(&day_label(msg.day, s.now), sk));
    }
    if msg.notice {
        content = content.child(notice(msg, sk));
    } else if msg.redacted {
        content = content.child(notice(
            &Msg::new(
                msg.id.clone(),
                msg.sender.clone(),
                "Message deleted",
                msg.mine,
                msg.ts,
            ),
            sk,
        ));
    } else {
        content = content.child(bubble(s, msg, index, sk, max_w));
    }
    content
}

fn header(s: &AppState, sk: &Skin, wide: bool) -> El {
    let Some(chat) = s.selected_chat() else {
        return el();
    };
    let mut h = row()
        .w_full()
        .h(if wide { 62.0 } else { 58.0 })
        .px(if wide { 12.0 } else { 8.0 })
        .items_center()
        .gap(10.0);
    if !wide {
        // Compact: the only way back to the inbox is the switcher, so the
        // header's leading control opens it (Ctrl+K does the same).
        h = h.child(
            el()
                .size(30.0, 30.0)
                .radius(15.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.92)
                .label("Chats")
                .child(icon_back(sk.dim))
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx)),
        );
    }
    h = h
        .child(chat_avatar(chat, 34.0, sk))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(chat.name.clone())
                        .font(TextStyle::new(13.5, 600.0))
                        .color(sk.text)
                        .truncate(),
                )
                .child(
                    text(if chat.is_dm {
                        format!("{} · online", chat.network.label())
                    } else {
                        format!("{} · {} members", chat.network.label(), chat.members)
                    })
                    .font(TextStyle::new(11.0, 400.0))
                    .color(sk.faint),
                ),
        );
    if !wide {
        let unread = s.unread_elsewhere();
        if unread > 0 {
            h = h.child(
                el()
                    .h(20.0)
                    .px(7.0)
                    .radius(10.0)
                    .fill(sk.card)
                    .border(1.0, sk.border)
                    .center()
                    .child(
                        text(format!("{unread} unread elsewhere"))
                            .font(TextStyle::new(10.0, 500.0))
                            .color(sk.dim),
                    ),
            );
        }
    }
    h.child(
        el()
            .size(30.0, 30.0)
            .radius(15.0)
            .center()
            .hover(sk.hover)
            .press_scale(0.92)
            .label("Search chats")
            .child(icon_search(sk.dim))
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| s.update(AppMsg::OpenSwitcher, tx)),
    )
}

pub fn conversation(s: &AppState, sk: &Skin, wide: bool, max_w: f32) -> El {
    let live = s.scroll_at.clone();
    let viewport_key = TimelineKey::new(&s.selected);
    let viewport_key_for_latest = viewport_key.clone();
    // One viewport per chat: a switch mounts a fresh scroll state that starts at
    // its end, so the old chat's offset cannot leave the new one blank — and no
    // programmatic scroll is needed, which would cancel a press held across the
    // switch.
    let timeline = col()
        .key(viewport_key)
        .scroll(ScrollSpec {
            stick_bottom: true,
        })
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll_anchor()
        .scroll_edge_fade(16.0)
        .on_scroll_offset(move |p| {
            live.set([p.offset[1], p.max[1]]);
        })
        .child(
            col()
                .key(TimelineRowsKey::raw())
                .growth(GrowthSpec::default())
                .w_full()
                .selection_group(true)
                .virtual_rows_version(s.timeline.len())
                .virtual_rows(
                    s.timeline.len(),
                    64.0,
                    |s: &AppState, i| {
                        Cow::Owned(
                            s.timeline
                                .get(i)
                                .map(|m| m.id.clone())
                                .unwrap_or_default(),
                        )
                    },
                    {
                        let sk = sk.clone();
                        move |s: &AppState, i| message_row(s, i, &sk, max_w)
                    },
                ),
        );

    let mut body = col()
        .key(crate::keys::ConversationKey::raw())
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(sk.bg)
        .motion(rune::tok::motion::REFLOW)
        .child(header(s, sk, wide))
        .child(el().h(1.0).w_full().fill(sk.border))
        .child(timeline);

    // "Older messages" chip: it is a state readout, not a button; the page
    // loads automatically when the reader reaches the top.
    if s.loading_older {
        body = body.child(
            el()
                .key(OlderKey::raw())
                .pin(None, Some(72.0), None, None)
                .h(26.0)
                .px(10.0)
                .radius(13.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .shadow(2.0, 10.0, Color::BLACK.alpha(0.3))
                .center()
                .transition(motion::latest_pill())
                .child(
                    text("Loading older messages…")
                        .font(TextStyle::new(10.5, 500.0))
                        .color(sk.faint),
                ),
        );
    }

    if s.timeline.is_empty() {
        body = body.child(
            el()
                .pin(None, None, None, None)
                .w_full()
                .h_full()
                .center()
                .child(
                    col().gap(6.0).center().child(
                        text(if s.backend.is_live() {
                            "Opening conversation…"
                        } else {
                            "No messages yet"
                        })
                        .font(TextStyle::new(12.5, 400.0))
                        .color(sk.faint),
                    ),
                ),
        );
    }

    if s.show_latest {
        body = body.child(
            el()
                .key(LatestKey::raw())
                .pin(None, None, Some(18.0), Some(70.0))
                .h(30.0)
                .px(11.0)
                .radius(15.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .shadow(3.0, 14.0, Color::BLACK.alpha(0.35))
                .center()
                .press_scale(0.95)
                .hover(sk.hover)
                .label("Jump to latest")
                .transition(motion::latest_pill())
                .child(
                    row()
                        .gap(5.0)
                        .items_center()
                        .child(
                            text("↓")
                                .font(TextStyle::new(12.0, 600.0))
                                .color(sk.dim),
                        )
                        .child(
                            text("Latest")
                                .font(TextStyle::new(11.5, 550.0))
                                .color(sk.dim),
                        ),
                )
                .on_press_tx(move |_s: &mut AppState, tx: &mut Tx| {
                    tx.scroll_to_bottom(viewport_key_for_latest.as_str());
                }),
        );
    }

    body
}
