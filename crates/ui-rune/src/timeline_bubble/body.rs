//! The bubble's text body, reply quote and link card (booplet-8zm).

use booplet_ui_model::model::Msg;

use super::*;

pub(super) fn body_style() -> TextStyle {
    TextStyle::new(13.5, 400.0)
}

/// The clock's style: tabular figures so a ticking minute does not shift it.
pub(super) fn clock_style() -> TextStyle {
    TextStyle::new(10.0, 400.0).features("'tnum' 1")
}

pub(super) fn tick_style() -> TextStyle {
    TextStyle::new(10.0, 550.0)
}

/// URLs in a body, as `(byte range, url)` pairs for inline link styling.
pub fn links_in(body: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &body[i..];
        let start = if rest.starts_with("https://") || rest.starts_with("http://") {
            Some(0)
        } else {
            None
        };
        let Some(_) = start else {
            i += rest.chars().next().map(char::len_utf8).unwrap_or(1);
            continue;
        };
        let len = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        let raw = &rest[..len];
        // Trailing punctuation belongs to the sentence, not the link.
        let url = raw.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'']);
        if url.len() > 8 {
            out.push((i..i + url.len(), url.to_string()));
            i += url.len();
        } else {
            i += 1;
        }
    }
    out
}

/// Mention chips a body can draw: `(byte range, names this account)`. Ranges
/// outside the body (a mapper bug, or a body rewritten after mapping) are
/// dropped so a chip can never cover the wrong text.
pub(super) fn mention_chips(msg: &Msg) -> Vec<(std::ops::Range<usize>, bool)> {
    msg.mentions
        .iter()
        .filter(|mention| {
            mention.start < mention.end
                && mention.end <= msg.body.len()
                && msg.body.is_char_boundary(mention.start)
                && msg.body.is_char_boundary(mention.end)
        })
        .map(|mention| (mention.start..mention.end, mention.mine))
        .collect()
}

pub(super) fn body_text(msg: &Msg, sk: &Skin, max_w: f32, mine: bool) -> El {
    let fg = if mine { Color::WHITE } else { sk.text };
    let link = if mine {
        Color::WHITE.alpha(0.96)
    } else {
        sk.accent
    };
    let hits = links_in(&msg.body);
    let spans: Vec<Span> = hits
        .iter()
        .map(|(range, _)| {
            Span::new(range.start, range.end)
                .color(link)
                .underline(link.alpha(0.55))
        })
        .collect();
    // A mention is a chip around the display name. The range is the bridge's
    // pill label placed by `live_map`; `mine` makes a mention of this account
    // stand out, which is the one thing a reader scans a group for.
    let pills: Vec<(std::ops::Range<usize>, PillStyle)> = mention_chips(msg)
        .into_iter()
        .map(|(range, mentioned_me)| {
            let bg = if mine {
                Color::WHITE.alpha(if mentioned_me { 0.34 } else { 0.18 })
            } else {
                sk.accent.alpha(if mentioned_me { 0.30 } else { 0.16 })
            };
            let ink = if mine { Color::WHITE } else { sk.accent };
            (range, PillStyle::new().bg(bg).fg(ink))
        })
        .collect();
    let mut t = text(msg.body.clone())
        .key(MessageBodyKey::new(&msg.id))
        .font(body_style())
        .color(fg)
        .wrap()
        .max_w(max_w)
        .selectable(true)
        .selection_color(sk.accent.alpha(0.35));
    if !pills.is_empty() {
        t = t.pills(pills);
    }
    if !spans.is_empty() {
        t = t.spans(spans);
        for (range, url) in hits {
            t = t.link(Link::new(range, url));
        }
        t = t.on_link(|_s: &mut AppState, url: &str, tx: &mut rune::Tx| {
            let _ = tx.open_url(url);
        });
    }
    t
}

pub(super) fn reply_quote(msg: &Msg, sk: &Skin, mine: bool, max_w: f32) -> Option<El> {
    let reply = msg.reply.as_ref()?;
    let dim = if mine {
        Color::WHITE.alpha(0.78)
    } else {
        sk.dim
    };
    let bar = if mine {
        Color::WHITE.alpha(0.6)
    } else {
        sk.accent
    };
    let msg_id = msg.id.clone();
    Some(
        el().key(ReplyQuoteKey::new(&msg.id))
            .w_full()
            .max_w(max_w)
            .px(1.0)
            .py(1.0)
            .radius(8.0)
            .hover(crate::theme::quote_hover(mine, sk))
            .press_scale(0.995)
            .label(format!("Jump to {}'s message", reply.sender))
            .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                s.update(AppMsg::JumpTo(msg_id.clone()), tx)
            })
            .child(
                row()
                    .w_full()
                    .gap(7.0)
                    .items_stretch()
                    .child(el().w(2.5).radius(1.25).fill(bar))
                    .child(
                        col()
                            .gap(1.0)
                            .min_w(0.0)
                            .grow(1.0)
                            .child(
                                text(reply.sender.clone())
                                    .font(TextStyle::new(10.5, 650.0))
                                    .color(if mine {
                                        Color::WHITE.alpha(0.92)
                                    } else {
                                        sender_color(crate::util::hash64(&reply.sender), sk.dark)
                                    })
                                    .truncate(),
                            )
                            .child(
                                text(reply.excerpt.clone())
                                    .font(TextStyle::new(11.0, 400.0))
                                    .color(dim)
                                    .truncate(),
                            ),
                    ),
            ),
    )
}

pub(super) fn link_card(s: &AppState, msg: &Msg, sk: &Skin, mine: bool, max_w: f32) -> Option<El> {
    let preview = msg.link_preview.as_ref()?;
    let fg = if mine { Color::WHITE } else { sk.text };
    let dim = if mine {
        Color::WHITE.alpha(0.78)
    } else {
        sk.dim
    };
    let faint = if mine {
        Color::WHITE.alpha(0.62)
    } else {
        sk.faint
    };
    let url = if preview.url.is_empty() {
        format!("https://{}", preview.domain)
    } else {
        preview.url.clone()
    };
    let seed = preview.seed;
    let dark = sk.dark;
    let mut card = row().w_full().max_w(max_w).gap(9.0).items_stretch();
    if preview.has_image() {
        // The bridge's `og:image` is fetched through the homeserver like any
        // other attachment (read-only GET); the gradient and star are only the
        // placeholder while it is on its way.
        let mut tile = el().w(54.0).h(54.0).radius(10.0).clip_rounded(10.0);
        tile = match s.preview_image(preview) {
            Some(image) => tile.pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
            None => tile
                .gradient(
                    avatar_color(seed, dark),
                    avatar_color(seed, dark).alpha(0.55),
                )
                .center()
                .child(
                    text("✦")
                        .font(TextStyle::new(18.0, 500.0))
                        .color(Color::WHITE.alpha(0.95))
                        .a11y_hidden(),
                ),
        };
        card = card.child(tile);
    }
    let details = col()
        .gap(2.0)
        .min_w(0.0)
        .grow(1.0)
        .child(
            text(preview.title.clone())
                .font(TextStyle::new(12.0, 600.0))
                .color(fg)
                .max_lines(2),
        )
        .child(
            text(preview.description.clone())
                .font(TextStyle::new(10.5, 400.0))
                .color(dim)
                .max_lines(2),
        )
        .child(
            text(if preview.domain.is_empty() {
                url.clone()
            } else {
                preview.domain.clone()
            })
            .font(TextStyle::new(9.5, 600.0))
            .color(faint)
            .truncate(),
        );
    Some(
        el().key(LinkCardKey::new(&msg.id))
            .w_full()
            .max_w(max_w)
            .radius(10.0)
            .hover(crate::theme::quote_hover(mine, sk))
            .press_scale(0.99)
            .label(format!("Open {url}"))
            .on_press_tx(move |_s: &mut AppState, tx: &mut rune::Tx| {
                let _ = tx.open_url(&url);
            })
            .child(card.child(details)),
    )
}
