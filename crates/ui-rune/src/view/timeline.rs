//! The open chat: header, the virtualised timeline, the scrollbar and the
//! overlays pinned to it ("loading older", "jump to latest", the empty state).
//!
//! Rows are built by `virtual_rows` (only mounted rows have elements) and the
//! bubble variants live in `timeline_bubble`/`timeline_media`; this file owns
//! the shell: the viewport's scroll state, the day boundaries between rows and
//! the scrollbar beside them. Heights are measured per row, so a four-line
//! paragraph, a gallery and a voice note can coexist, and the viewport carries
//! `scroll_anchor()` so a prepended page of history keeps the reader's row.

use std::borrow::Cow;

use rune::{Color, El, GrowthSpec, ScrollSpec, TextStyle, Tx, col, el, row, text};

use crate::app::AppState;
use crate::keys::{LatestKey, MessageRowKey, OlderKey, TimelineKey, TimelineRowsKey};
use crate::motion;
use crate::theme::Skin;
use crate::timeline_bubble;
use crate::timeline_scroll;
use crate::tooltip::Tip;
use crate::view::widgets::{chat_avatar_for_keyed, icon_back, icon_search};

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
        // Compact: the inbox is the page underneath, so the leading control is
        // the way back to it (Escape and Alt+Left do the same). The switcher is
        // still the trailing search button and Ctrl+K.
        h = h.child(
            el().key(crate::keys::CompactBackKey::raw().as_str())
                .size(30.0, 30.0)
                .radius(15.0)
                .center()
                .hover(sk.hover)
                .press_scale(0.92)
                .tip("Back to chats")
                .button()
                .child(icon_back(sk.dim))
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(crate::app::AppMsg::CompactBack, tx)
                }),
        );
    }
    h = h
        .child(chat_avatar_for_keyed(
            s,
            chat,
            34.0,
            sk,
            crate::keys::ChatHeaderAvatarKey::new(&chat.id).as_str(),
        ))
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
                    // What the client knows: the network, and the member count for
                    // a group. Presence is not part of the bridge state, so the
                    // header never claims "online".
                    text(if chat.is_dm {
                        chat.network.label().to_string()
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
                el().h(20.0)
                    .px(7.0)
                    .radius(10.0)
                    .fill(sk.card)
                    .border(1.0, sk.border)
                    .center()
                    .label(format!("{unread} chats unread elsewhere"))
                    .child(
                        text(unread.to_string())
                            .font(TextStyle::new(10.0, 600.0))
                            .color(sk.dim),
                    ),
            );
        }
    }
    h.child(
        el().key(crate::keys::ChatSearchKey::raw().as_str())
            .size(30.0, 30.0)
            .radius(15.0)
            .center()
            .hover(sk.hover)
            .press_scale(0.92)
            .tip("Search chats")
            .button()
            .child(icon_search(sk.dim))
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(crate::app::AppMsg::OpenSwitcher, tx)
            }),
    )
}

/// One virtual row: the day divider, the bubble (or notice/placeholder) and its
/// reactions. `max_w` is the bubble width budget from the shell.
fn message_row(s: &AppState, index: usize, sk: &Skin, max_w: f32) -> El {
    timeline_bubble::row_for(s, index, sk, max_w)
}

/// The identity of the timeline's rows for the virtual list: the chat and every
/// row's id, hashed.
///
/// Rune's `virtual_rows_version` skips comparing every key when the version is
/// unchanged, so it must change whenever a row's key changes in place. The row
/// count alone is not that: a repaired page can replace every row while keeping
/// the count, and the "New messages" divider is removed and inserted at a new
/// index without changing it. A stale version makes Rune mount the new content
/// under the old keys, with the old rows' measured heights. Hashing ~250 ids is
/// far cheaper than the string comparisons it saves.
fn rows_version(s: &AppState) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.selected.hash(&mut hasher);
    s.timeline.len().hash(&mut hasher);
    for msg in &s.timeline {
        msg.id.hash(&mut hasher);
    }
    hasher.finish()
}

/// The received typing indicator: a small pill under the timeline (above the
/// composer), left-aligned like an incoming message. The three dots shimmer once
/// on mount, then hold still; the row itself enters with the conversation's
/// settle transition and leaves the same way when the list empties.
fn typing_row(s: &AppState, sk: &Skin) -> El {
    let mut dots = row().gap(3.0).items_center();
    for (i, delay) in [0.0, 0.12, 0.24].into_iter().enumerate() {
        dots = dots.child(
            el().key(format!("typing-dot-{i}"))
                .size(4.0, 4.0)
                .radius(2.0)
                .fill(if i == 1 { sk.dim } else { sk.faint })
                .looping(motion::typing_dot(delay)),
        );
    }
    row()
        .key(crate::keys::TypingKey::raw())
        .w_full()
        .h(26.0)
        .px(14.0)
        .items_center()
        .transition(motion::enter_smooth())
        .child(
            row()
                .h(22.0)
                .px(9.0)
                .gap(7.0)
                .items_center()
                .radius(11.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .label(s.typing.label())
                .child(
                    text(s.typing.label())
                        .font(TextStyle::new(10.5, 450.0))
                        .color(sk.faint)
                        .max_lines(1),
                )
                .child(dots),
        )
}

/// The banner over a live context window: the conversation is showing a search
/// hit's surroundings, not the newest messages. "Newer" pages toward the live
/// tail (booplet-38b) and retires once the window holds the room's newest event;
/// "Back to latest" leaves the window entirely.
fn context_banner(s: &AppState, sk: &Skin) -> El {
    let mut bar = row()
        .key(crate::keys::ContextBannerKey::raw().as_str())
        .w_full()
        .h(32.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .fill(sk.hover)
        .child(
            text("Viewing an older message")
                .font(TextStyle::new(11.0, 500.0))
                .color(sk.dim)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if !s.context_at_end {
        bar = bar.child(
            row()
                .key(crate::keys::ContextNewerKey::raw().as_str())
                .h(22.0)
                .px(8.0)
                .radius(8.0)
                .center()
                .fill(sk.card)
                .border(1.0, sk.border)
                .hover(sk.border)
                .press_scale(0.94)
                .role("button")
                .label("Show newer messages")
                .child(
                    text(if s.loading_newer {
                        "Loading…"
                    } else {
                        "Newer ↓"
                    })
                    .font(TextStyle::new(10.5, 600.0))
                    .color(sk.text)
                    .a11y_hidden(),
                )
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(crate::app::AppMsg::LoadNewer, tx)
                }),
        );
    }
    bar.child(
        row()
            .key(crate::keys::BackToLatestKey::raw().as_str())
            .h(22.0)
            .px(8.0)
            .radius(8.0)
            .center()
            .fill(sk.card)
            .border(1.0, sk.border)
            .hover(sk.border)
            .press_scale(0.94)
            .role("button")
            .label("Back to the latest messages")
            .child(
                text("Back to latest")
                    .font(TextStyle::new(10.5, 600.0))
                    .color(sk.text)
                    .a11y_hidden(),
            )
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(crate::app::AppMsg::BackToLatest, tx)
            }),
    )
}

/// The floating pill's visible text. The live tail says "Latest"; a context
/// window (a search hit's surroundings) names its own newest message instead, so
/// it cannot be mistaken for the room's live tail (booplet-us9).
pub fn latest_pill_text(in_context: bool) -> &'static str {
    if in_context { "Newest here" } else { "Latest" }
}

pub fn conversation(s: &AppState, sk: &Skin, wide: bool, max_w: f32) -> El {
    let viewport_key = TimelineKey::new(&s.selected);

    // The viewport publishes its numbers twice: `scroll_at` for the app's own
    // bookkeeping (the "latest" pill, back-pagination) and the three live
    // values the scrollbar draws from. None of them re-runs the view.
    let live = s.scroll_at.clone();
    let thumb = s.scroll_thumb.clone();
    let geo = s.scroll_geo.clone();
    let alpha = s.scroll_thumb_alpha.clone();
    let timeline = col()
        .key(viewport_key.as_str())
        .scroll(ScrollSpec { stick_bottom: true })
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll_anchor()
        .scroll_edge_fade(16.0)
        .on_scroll_offset(move |p| {
            let (offset, max, viewport) = (p.offset[1], p.max[1], p.viewport[1]);
            live.set([offset, max]);
            let bar = timeline_scroll::layout(offset, max, viewport);
            thumb.set(bar.thumb);
            geo.set(bar.geo);
            alpha.set(bar.alpha);
        })
        .child(
            col()
                .key(TimelineRowsKey::raw())
                .growth(GrowthSpec::default())
                .w_full()
                .selection_group(true)
                .virtual_rows_version(rows_version(s))
                .on_visible_rows(move |s: &mut AppState, visible| s.media_window(visible, max_w))
                .virtual_rows(
                    s.timeline.len(),
                    64.0,
                    |s: &AppState, i| {
                        let id = s.timeline.get(i).map(|m| m.id.as_str()).unwrap_or("");
                        Cow::Owned(MessageRowKey::new(id).into())
                    },
                    {
                        let sk = sk.clone();
                        move |s: &AppState, i| message_row(s, i, &sk, max_w)
                    },
                ),
        );

    // The scrollbar is a sibling of the viewport, so a drag on it never fights
    // the list's own hit testing, and it can run the full height of the list.
    let rows = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(timeline)
        .child(timeline_scroll::scrollbar(s, sk, viewport_key.clone()));

    let mut body = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .fill(sk.bg)
        .motion(rune::tok::motion::REFLOW)
        .child(header(s, sk, wide))
        .child(el().h(1.0).w_full().fill(sk.border));
    // A context window is not the live tail: say so, and offer the way back
    // before the rows, where a header banner belongs.
    if s.context_hit.is_some() {
        body = body.child(context_banner(s, sk));
    }
    body = body.child(rows);

    if !s.typing.is_empty() {
        body = body.child(typing_row(s, sk));
    }

    // "Older messages" chip: it is a state readout, not a button; the page
    // loads automatically when the reader reaches the top.
    if s.loading_older {
        body = body.child(
            el().key(OlderKey::raw())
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
            el().pin(None, None, None, None)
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

    // A context window keeps the pill at its bottom while a newer page exists:
    // the pill is how a keyboard or pointer reader asks for the next page once
    // the loaded window is on screen (booplet-us9). A normal timeline shows it
    // only when the reader has scrolled away from the newest message.
    let in_context = s.context_hit.is_some();
    let show_pill = s.show_latest || (in_context && !s.context_at_end);
    if show_pill {
        let viewport_key_for_latest = viewport_key.clone();
        body = body.child(
            el().key(LatestKey::raw())
                .pin(
                    None,
                    None,
                    Some(18.0 + timeline_scroll::TRACK_W),
                    Some(70.0),
                )
                .h(30.0)
                .px(11.0)
                .radius(15.0)
                .fill(sk.card)
                .border(1.0, sk.border)
                .shadow(3.0, 14.0, Color::BLACK.alpha(0.35))
                .center()
                .press_scale(0.95)
                .hover(sk.hover)
                .label(if in_context {
                    "Newest in this window"
                } else {
                    "Jump to latest"
                })
                .transition(motion::latest_pill())
                .child(
                    row()
                        .gap(5.0)
                        .items_center()
                        .child(text("↓").font(TextStyle::new(12.0, 600.0)).color(sk.dim))
                        .child(
                            text(latest_pill_text(in_context))
                                .font(TextStyle::new(11.5, 550.0))
                                .color(sk.dim),
                        ),
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    // At the bottom of a context window there is nothing to
                    // scroll to: ask for the next forward page instead. Scrolled
                    // up, the first press still jumps to the window's bottom.
                    if s.context_hit.is_some() && !s.show_latest {
                        s.update(crate::app::AppMsg::LoadNewer, tx);
                    } else {
                        tx.scroll_to_bottom(viewport_key_for_latest.as_str());
                    }
                }),
        );
    }

    body
}
