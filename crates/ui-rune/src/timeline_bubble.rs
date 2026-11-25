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

use booplet_ui_model::model::{Media, Msg, Tick};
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
/// Where the hover action bar floats: inset from the row's leading or trailing
/// edge (`BAR_INSET`) and its top (`BAR_TOP`). It is out of flow so a hover never
/// moves a row, and it sits in the free space beside the bubble, so it never
/// covers the body's text: hovering must not cost a selection drag its target.
const BAR_INSET: f32 = 12.0;
const BAR_TOP: f32 = 0.0;

/// The body's text style. The nested meta's fit is measured with exactly this,
/// so the bubble and the measurement cannot drift apart.
fn body_style() -> TextStyle {
    TextStyle::new(13.5, 400.0)
}

/// The clock's style: tabular figures so a ticking minute does not shift it.
fn clock_style() -> TextStyle {
    TextStyle::new(10.0, 400.0).features("'tnum' 1")
}

fn tick_style() -> TextStyle {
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
fn mention_chips(msg: &Msg) -> Vec<(std::ops::Range<usize>, bool)> {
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

fn body_text(msg: &Msg, sk: &Skin, max_w: f32, mine: bool) -> El {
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

fn reply_quote(msg: &Msg, sk: &Skin, mine: bool, max_w: f32) -> Option<El> {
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

fn link_card(s: &AppState, msg: &Msg, sk: &Skin, mine: bool, max_w: f32) -> Option<El> {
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

fn tick_color(tick: Tick, dim: Color, sk: &Skin, mine: bool) -> Color {
    match tick {
        // QA round 1 (P2-1): accent-on-accent was 1.5:1 on an own bubble. The
        // read state is the one a user looks for, so it goes full white there
        // (4.8:1 on the darkest end of the accent gradient, 3.3:1 at the top)
        // and keeps a distinct step from `Sent`/`Delivered`'s 72% white. Other
        // people's bubbles stay on the palette's ink.
        Tick::Read if mine => Color::WHITE,
        Tick::Read => sk.accent,
        Tick::Failed => sk.danger,
        _ => dim,
    }
}

fn tick_glyph(tick: Tick) -> &'static str {
    match tick {
        Tick::None => "",
        // Pending: a clock, not a check. The send is in flight (the homeserver
        // has not acknowledged it yet).
        Tick::Sending => "◷",
        Tick::Sent => "✓",
        Tick::Delivered => "✓✓",
        Tick::Read => "✓✓",
        Tick::Failed => "!",
    }
}

/// One item in a bubble's trailing meta, in reading order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MetaItem {
    Time,
    Edited,
    /// The delivery ticks, or the upload ring beside them.
    Tick,
    /// The failed send's retry pill. It is taller than a line of meta and always
    /// goes on a row of its own.
    Retry,
}

/// Which meta items this row shows. The clock belongs to the last bubble of a
/// sender run: a run reads as one block, and a time under every line is noise.
/// A failed send keeps its clock so the reader knows when it was attempted, and
/// its retry pill is always actionable.
fn meta_items(msg: &Msg, plan: &RowPlan) -> Vec<MetaItem> {
    let mut items = Vec::new();
    let shown = plan.last || msg.tick == Tick::Failed;
    if shown {
        items.push(MetaItem::Time);
    }
    if msg.edited {
        items.push(MetaItem::Edited);
    }
    if msg.mine && shown {
        if msg.tick == Tick::Failed {
            items.push(MetaItem::Retry);
        } else if !tick_glyph(msg.tick).is_empty() {
            items.push(MetaItem::Tick);
        }
    }
    items
}

/// Whether an upload ring rides beside this row's tick, as [`meta`] draws it.
fn shows_upload_ring(s: &AppState, msg: &Msg) -> bool {
    msg.media != booplet_ui_model::model::Media::None
        && msg.tick == Tick::Sending
        && s.upload_fraction(&msg.id).is_some()
}

/// The advance of `text` in `style` on one line, in points.
fn advance(text: &str, style: TextStyle) -> f32 {
    rune::text::measure(text, &[], style, None).0
}

/// The meta's exact drawn width: the same pieces [`meta`] builds, measured with
/// their own styles and joined by the row's gap. Mirrors the builder, so the fit
/// test and the drawn row agree.
fn meta_width(s: &AppState, msg: &Msg, items: &[MetaItem]) -> f32 {
    let mut width = META_GAP * items.len().saturating_sub(1) as f32;
    for item in items {
        width += match item {
            MetaItem::Time => advance(&crate::util::clock(msg.ts), clock_style()),
            MetaItem::Edited => advance("edited", TextStyle::new(9.5, 500.0)),
            MetaItem::Tick => {
                let glyph = advance(tick_glyph(msg.tick), tick_style());
                if shows_upload_ring(s, msg) {
                    // The ring's 13-point circle and the 3-point gap beside it.
                    13.0 + 3.0 + glyph
                } else {
                    glyph
                }
            }
            MetaItem::Retry => advance("! retry", TextStyle::new(9.5, 700.0)) + 2.0 * 6.0,
        };
    }
    width
}

/// One line of the measured body: where it ends, and how wide the text is.
struct BodyFit {
    /// The body's width as a single line, or the width it wraps at.
    content_w: f32,
    /// The last line fits the meta beside it.
    fits: bool,
}

/// Measure how the body lays out at `text_w` and whether the meta can nest into
/// the end of its last line.
///
/// Rune lays the text out itself, so the guess is made the same way: append a
/// word exactly as wide as the meta, and see whether the paragraph still takes
/// the same height. A wrapped word moves wholly to the next line (line breaks
/// never split an ordinary word), which is precisely "the meta needs its own
/// row"; text that still fits grew inside the last line, where the meta will be
/// drawn. No text is added to the drawn element, so layout, copying and the
/// accessibility text stay byte-for-byte the message.
///
/// This relies on greedy wrapping, Rune's default (`text::set_pretty_wrap` is not
/// enabled): appending a word can then only extend or move the last line, never
/// re-flow the lines above it.
fn body_fit(msg: &Msg, text_w: f32, meta_w: f32) -> BodyFit {
    let style = body_style();
    let (unwrapped, unwrapped_h) = rune::text::measure(&msg.body, &[], style, None);
    let (_, wrapped_h) = rune::text::measure(&msg.body, &[], style, Some(text_w));
    // A forced paragraph break takes the same height unwrapped and wrapped, so
    // it needs the explicit test: only a single paragraph can be "one line".
    let one_line = !msg.body.contains('\n') && (wrapped_h - unwrapped_h).abs() < 0.5;
    let need = meta_w + INLINE_GAP + META_CLEARANCE;
    if one_line {
        return BodyFit {
            content_w: unwrapped,
            fits: unwrapped + need <= text_w,
        };
    }
    // A word as wide as the meta plus its gap. A repeated "l" has no break
    // opportunity inside it, so it lands on the last line whole or not at all.
    let glyph = rune::text::measure("l", &[], style, None).0.max(0.5);
    let probe = "l".repeat((need / glyph).ceil() as usize);
    let (_, with_meta_h) =
        rune::text::measure(&format!("{} {probe}", msg.body), &[], style, Some(text_w));
    BodyFit {
        content_w: text_w,
        fits: with_meta_h <= wrapped_h + 0.5,
    }
}

/// Where a row's meta draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MetaSpot {
    /// Nested at the end of the body's last line, inside the bubble's padding.
    Inline,
    /// Overlaid on a captionless picture, behind a scrim at its trailing corner.
    OnMedia,
    /// A right-aligned row under the content (a long last line, a failure, or a
    /// voice note / file card, which have no text line to nest into).
    OwnRow,
}

/// Build the meta row. `on_media` swaps the palette for legible white ink over a
/// picture; the scrim behind it is added by the caller.
fn meta(s: &AppState, msg: &Msg, sk: &Skin, mine: bool, items: &[MetaItem], on_media: bool) -> El {
    let dim = if on_media {
        Color::WHITE.alpha(0.94)
    } else if mine {
        Color::WHITE.alpha(0.72)
    } else {
        sk.dim
    };
    let mut out = row().items_center().gap(META_GAP);
    for item in items {
        match item {
            MetaItem::Time => {
                out = out.child(
                    text(crate::util::clock(msg.ts))
                        .key(MetaTimeKey::new(&msg.id).as_str())
                        .font(clock_style())
                        .color(dim),
                );
            }
            MetaItem::Edited => {
                out = out.child(
                    // Keyed on "edited" so the label pops in when an edit lands.
                    el().key(format!("edited-{}", msg.id))
                        .transition(crate::motion::pop_in(0.6))
                        .motion(rune::tok::motion::POP)
                        .child(
                            text("edited")
                                .font(TextStyle::new(9.5, 500.0))
                                .color(dim.alpha(0.85)),
                        ),
                );
            }
            MetaItem::Tick => {
                // A sending attachment wears the upload ring beside its clock:
                // the fraction is the app's frame-clock estimate, the ring is
                // the same "working" signal the pending glyph is, and it
                // unmounts the moment the row leaves Sending.
                let ring = shows_upload_ring(s, msg)
                    .then(|| s.upload_fraction(&msg.id))
                    .flatten()
                    .map(|fraction| upload_ring(fraction, sk));
                let tick = el()
                    .key(format!("tick-{}-{}", msg.id, msg.tick.stage()))
                    .transition(crate::motion::pop_in(0.5))
                    .motion(rune::tok::motion::POP)
                    .child(
                        text(tick_glyph(msg.tick))
                            .font(tick_style())
                            .color(tick_color(msg.tick, dim, sk, mine)),
                    );
                let tick = match ring {
                    Some(ring) => row().gap(3.0).items_center().child(ring).child(tick),
                    None => row().items_center().child(tick),
                };
                out = out.child(el().key(TicksKey::new(&msg.id)).child(tick));
            }
            MetaItem::Retry => {
                let id = msg.id.clone();
                out = out.child(
                    el().key(TicksKey::new(&msg.id))
                        .h(18.0)
                        .px(6.0)
                        .radius(9.0)
                        .fill(sk.danger)
                        .center()
                        .press_scale(0.92)
                        .label("Not delivered — press to retry")
                        .on_press_tx(move |s: &mut AppState, tx: &mut rune::Tx| {
                            s.update(AppMsg::Retry(id.clone()), tx)
                        })
                        .child(
                            text("! retry")
                                .font(TextStyle::new(9.5, 700.0))
                                .color(Color::WHITE),
                        ),
                );
            }
        }
    }
    out
}

/// How many dots of the ring are lit for `fraction`, always 1..=dots (a pending
/// upload shows motion even before its first byte estimate).
fn ring_active(fraction: f32, dots: usize) -> usize {
    if dots == 0 {
        return 0;
    }
    let fraction = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((fraction * dots as f32).ceil() as usize).clamp(1, dots)
}

/// The upload ring: eight dots around a small circle, the first
/// `fraction × 8` in the accent. A determinate 13 pt indicator that fits beside
/// the clock without moving the bubble.
fn upload_ring(fraction: f32, sk: &Skin) -> El {
    const DOTS: usize = 8;
    const SIZE: f32 = 13.0;
    let active = ring_active(fraction, DOTS);
    let mut ring = el().key(UploadRingKey::raw().as_str()).size(SIZE, SIZE);
    for i in 0..DOTS {
        let angle = i as f32 / DOTS as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let x = SIZE * 0.5 + angle.cos() * 4.4 - 1.1;
        let y = SIZE * 0.5 + angle.sin() * 4.4 - 1.1;
        ring = ring.child(
            el().key(UploadRingDotKey::new(&i.to_string()).as_str())
                .absolute(x, y)
                .size(2.2, 2.2)
                .radius(1.1)
                .fill(if i < active {
                    sk.accent
                } else {
                    sk.faint.alpha(0.45)
                }),
        );
    }
    ring
}

/// The bubble's own corner radii: a run reads as one stack, so the side facing
/// the other messages is pulled in (top for a continuation, bottom for the
/// run's last row) and the open ends stay round.
fn corners(mine: bool, plan: &RowPlan) -> [f32; 4] {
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
fn action(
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
/// account only on a `live-write` build), reply, and — on your own — edit and
/// delete. It is mounted always, one per row, and revealed by the row's hover
/// group (or pinned by a press); it never takes layout space, so revealing it
/// moves nothing.
fn action_bar(s: &AppState, msg: &Msg, sk: &Skin, reachable: bool) -> El {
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
                "❤",
                "React with ❤️",
                None,
                sk,
                move |s, tx| {
                    s.update(
                        AppMsg::React {
                            chat_id: s.selected.clone(),
                            msg_id: react_id.clone(),
                            emoji: "❤️".into(),
                        },
                        tx,
                    )
                },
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
                "❤",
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
    if msg.mine {
        let edit_id = msg.id.clone();
        let del_id = msg.id.clone();
        bar = bar
            .child(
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
            )
            .child(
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

/// One drawn message row: sender name, bubble (reply, content, link, meta) and
/// reactions. `plan` is the row plan (`autoplay` grouping and gallery tiles).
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
    // The action bar is mounted always and floats out of flow, pinned to the
    // row's trailing edge (the leading one for your own messages, whose bubble
    // sits on the right). Hover is Rune's paint-only `hover_group` reveal, so
    // crossing messages commits no view and re-flows nothing. It used to mount
    // in flow on `on_hover_change`, and a bar appearing under the pointer moved
    // every row below it: the press or selection drag that followed resolved
    // against geometry that had already shifted (docs/architecture.md §10).
    let bar = s.can_compose().then(|| {
        let bar = action_bar(s, msg, sk, showing).pin(
            if mine { Some(BAR_INSET) } else { None },
            Some(BAR_TOP),
            if mine { None } else { Some(BAR_INSET) },
            None,
        );
        // A bar opened by a press (`AppMsg::ShowActions`: the click and, later,
        // the keyboard path) rests shown. Otherwise it rests at zero opacity and
        // the row's hover group paints it in, with no state and no handler: a
        // hidden bar also takes no press, so a click never lands on an unseen
        // action.
        if showing {
            bar
        } else {
            bar.group_opacity(0.0, 1.0)
        }
    });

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

    // The bar is the row's out-of-flow child, so hovering the row (or the bar
    // itself, which is inside the row's box) lights the group and paints it in.
    if let Some(bar) = bar {
        row_el = row_el.hover_group().child(bar);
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

/// A redacted message: it keeps its slot and its meta, and loses everything else.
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

fn short_name(name: &str, seed: u64) -> String {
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
fn sticker_row(s: &AppState, msg: &Msg, plan: &RowPlan, sk: &Skin) -> El {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_without_their_sentence_punctuation() {
        let hits = links_in("see https://example.com/a?b=1, and (http://x.dev).");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].1, "https://example.com/a?b=1");
        assert_eq!(hits[1].1, "http://x.dev");
        assert_eq!(
            &"see https://example.com/a?b=1"[hits[0].0.clone()],
            &hits[0].1
        );
    }

    #[test]
    fn plain_text_has_no_links() {
        assert!(links_in("no links here, just https and http").is_empty());
        assert!(links_in("").is_empty());
        // A bare scheme is not a link.
        assert!(links_in("http://").is_empty());
    }

    #[test]
    fn a_run_pulls_its_shared_corners_in_on_its_own_side() {
        let mut plan = RowPlan {
            kind: RowKind::Message,
            day: false,
            first: true,
            last: true,
            gallery: None,
        };
        // A one-message run: the tail corner is tight, the rest are round.
        assert_eq!(corners(true, &plan), [RADIUS, RADIUS, TIGHT, RADIUS]);
        assert_eq!(corners(false, &plan), [RADIUS, RADIUS, RADIUS, TIGHT]);
        // A middle row of a run: the whole side facing the conversation is tight.
        plan.first = false;
        plan.last = false;
        assert_eq!(corners(true, &plan), [RADIUS, TIGHT, TIGHT, RADIUS]);
        assert_eq!(corners(false, &plan), [TIGHT, RADIUS, RADIUS, TIGHT]);
        // The run's first row: its outer top corner stays round.
        plan.first = true;
        assert_eq!(corners(true, &plan), [RADIUS, RADIUS, TIGHT, RADIUS]);
        assert_eq!(corners(false, &plan), [RADIUS, RADIUS, RADIUS, TIGHT]);
    }

    #[test]
    fn the_upload_ring_never_reads_empty_or_full_while_sending() {
        assert_eq!(
            ring_active(0.0, 8),
            1,
            "at least one dot lights immediately"
        );
        assert_eq!(ring_active(0.5, 8), 4);
        assert_eq!(ring_active(1.0, 8), 8);
        assert_eq!(
            ring_active(f32::NAN, 8),
            1,
            "a broken clock cannot light everything"
        );
    }

    #[test]
    fn mention_chips_keep_the_mine_flag_and_drop_broken_ranges() {
        let mut msg = Msg::new("m", "Alice", "Hi Bob, and Bob", false, 0);
        msg.mentions = vec![
            booplet_ui_model::model::Mention {
                start: 3,
                end: 6,
                user_id: "@bob:example.org".into(),
                mine: true,
            },
            booplet_ui_model::model::Mention {
                start: 12,
                end: 15,
                user_id: "@bob:example.org".into(),
                mine: false,
            },
            booplet_ui_model::model::Mention {
                start: 14,
                end: 99,
                user_id: "@bob:example.org".into(),
                mine: false,
            },
        ];
        let chips = mention_chips(&msg);
        assert_eq!(chips.len(), 2, "the out-of-range chip is dropped");
        assert_eq!(chips[0], (3..6, true));
        assert_eq!(chips[1], (12..15, false));
    }

    #[test]
    fn tick_glyphs_walk_sent_delivered_read_and_flag_failure() {
        assert_eq!(tick_glyph(Tick::None), "");
        assert_eq!(tick_glyph(Tick::Sent), "✓");
        assert_eq!(tick_glyph(Tick::Delivered), "✓✓");
        assert_eq!(tick_glyph(Tick::Read), "✓✓");
        assert_eq!(tick_glyph(Tick::Failed), "!");
    }

    #[test]
    fn read_ticks_clear_non_text_contrast_on_own_bubbles_in_both_palettes() {
        // QA round 1, P2-1: `Read` was accent-on-accent (1.5:1 dark, ~1.0:1
        // light). WCAG's non-text minimum is 3:1; the bubble's own gradient runs
        // from `accent_top` to `accent_bottom`, so both ends must pass.
        for dark in [true, false] {
            let sk = Skin::new(dark);
            let dim = Color::WHITE.alpha(0.72);
            let read = tick_color(Tick::Read, dim, &sk, true);
            for (end, fill) in [("top", sk.accent_top), ("bottom", sk.accent_bottom)] {
                let ratio = crate::theme::contrast(read, fill);
                assert!(
                    ratio >= 3.0,
                    "read tick on the {end} of an own bubble is {ratio:.2}:1 in the {} palette",
                    if dark { "dark" } else { "light" }
                );
            }
            // Sent/Delivered keep their translucent ink, and Read is visibly
            // brighter, so the three states stay distinguishable.
            assert_ne!(read.hex(), dim.hex());
            assert!(read.a > dim.a, "read is more opaque than sent/delivered");
        }
    }
}
