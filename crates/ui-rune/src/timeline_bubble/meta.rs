//! The bubble's meta line, delivery ticks and upload ring (booplet-8zm).

use booplet_ui_model::model::{Msg, Tick};
use rune::{Color, El, TextStyle, el, row, text};

use super::*;

pub(super) fn tick_color(tick: Tick, dim: Color, sk: &Skin, mine: bool) -> Color {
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

pub(super) fn tick_glyph(tick: Tick) -> &'static str {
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
pub(super) enum MetaItem {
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
pub(super) fn meta_items(msg: &Msg, plan: &RowPlan) -> Vec<MetaItem> {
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
pub(super) fn shows_upload_ring(s: &AppState, msg: &Msg) -> bool {
    msg.media != booplet_ui_model::model::Media::None
        && msg.tick == Tick::Sending
        && s.upload_fraction(&msg.id).is_some()
}

/// The advance of `text` in `style` on one line, in points.
pub(super) fn advance(text: &str, style: TextStyle) -> f32 {
    rune::text::measure(text, &[], style, None).0
}

/// The meta's exact drawn width: the same pieces [`meta`] builds, measured with
/// their own styles and joined by the row's gap. Mirrors the builder, so the fit
/// test and the drawn row agree.
pub(super) fn meta_width(s: &AppState, msg: &Msg, items: &[MetaItem]) -> f32 {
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
pub(super) struct BodyFit {
    /// The body's width as a single line, or the width it wraps at.
    pub(super) content_w: f32,
    /// The last line fits the meta beside it.
    pub(super) fits: bool,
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
pub(super) fn body_fit(msg: &Msg, text_w: f32, meta_w: f32) -> BodyFit {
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
pub(super) enum MetaSpot {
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
pub(super) fn meta(
    s: &AppState,
    msg: &Msg,
    sk: &Skin,
    mine: bool,
    items: &[MetaItem],
    on_media: bool,
) -> El {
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
pub(super) fn ring_active(fraction: f32, dots: usize) -> usize {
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
pub(super) fn upload_ring(fraction: f32, sk: &Skin) -> El {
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
