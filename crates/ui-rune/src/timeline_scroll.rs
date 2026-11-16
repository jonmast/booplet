//! The timeline's scrollbar. Rune has no scrollbar widget, so this is one:
//! a gutter beside the viewport, a thumb whose rect is published by the
//! viewport's `on_scroll_offset`, and a drag that maps pointer travel to an
//! offset.
//!
//! The viewport reports `ScrollPos` through a plain closure (a *live-only*
//! event: the view does not re-run), so the thumb is bound with `live_rect` and
//! `live_opacity`. That keeps a 60 fps fling at zero view rebuilds — the same
//! reason the "jump to latest" pill reads a `Live` value in `poll`.

use rune::{Color, Drag, El, Live, Phase, Tx, el};

use crate::app::AppState;
use crate::keys::{ScrollThumbKey, ScrollTrackKey, TimelineKey};
use crate::motion;
use crate::theme::Skin;

/// The gutter's width. Wide enough to grab, narrow enough to ignore.
pub const TRACK_W: f32 = 11.0;
/// The thumb's width; it sits centred in the gutter.
pub const THUMB_W: f32 = 6.0;
/// A thumb never shrinks past this, or a 1,000-row history is unusable.
pub const MIN_THUMB: f32 = 26.0;

/// Where the thumb goes and how present it is, from the viewport's numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    /// `[x, y, w, h]` in the track's points.
    pub thumb: [f32; 4],
    /// 1 while the content overflows, 0 otherwise (fades through `live_opacity`).
    pub alpha: f32,
    /// `[offset, max, viewport, thumb_h]`, the numbers a drag needs.
    pub geo: [f32; 4],
}

/// The bar for a viewport at `offset` of `max`, `viewport` points tall.
pub fn layout(offset: f32, max: f32, viewport: f32) -> Bar {
    let viewport = viewport.max(1.0);
    let max = max.max(0.0);
    if max <= 0.5 {
        return Bar {
            thumb: [2.5, 0.0, THUMB_W, 0.0],
            alpha: 0.0,
            geo: [offset, max, viewport, 0.0],
        };
    }
    let content = max + viewport;
    let thumb_h = (viewport / content * viewport).clamp(MIN_THUMB.min(viewport), viewport);
    let span = (viewport - thumb_h).max(1.0);
    let y = ((offset / max).clamp(0.0, 1.0) * span).round();
    Bar {
        thumb: [
            ((TRACK_W - THUMB_W) / 2.0).round(),
            y,
            THUMB_W,
            thumb_h.round(),
        ],
        alpha: 1.0,
        geo: [offset, max, viewport, thumb_h],
    }
}

/// The offset a drag to `pointer_y` (track points) asks for, given the grab
/// point inside the thumb. Clamped to the content's ends.
pub fn offset_for_pointer(pointer_y: f32, grab: f32, geo: [f32; 4]) -> f32 {
    let [_, max, viewport, thumb_h] = geo;
    let span = (viewport - thumb_h).max(1.0);
    if max <= 0.0 {
        return 0.0;
    }
    let y = (pointer_y - grab).clamp(0.0, span);
    (y / span * max).clamp(0.0, max)
}

/// The gutter: a track whose drag scrolls, and the live-bound thumb.
pub fn scrollbar(s: &AppState, sk: &Skin, viewport: TimelineKey) -> El {
    let thumb_rect: &Live<[f32; 4]> = &s.scroll_thumb;
    let thumb_alpha: &Live<f32> = &s.scroll_thumb_alpha;
    let thumb_fill = if sk.dark {
        Color::WHITE.alpha(0.22)
    } else {
        Color::BLACK.alpha(0.20)
    };
    let thumb = el()
        .key(ScrollThumbKey::raw())
        .absolute(((TRACK_W - THUMB_W) / 2.0).round(), 0.0)
        .w(THUMB_W)
        .h(0.0)
        .radius(THUMB_W / 2.0)
        .fill(thumb_fill)
        .live_rect(thumb_rect)
        .live_opacity(thumb_alpha)
        .hover(if sk.dark {
            Color::WHITE.alpha(0.34)
        } else {
            Color::BLACK.alpha(0.32)
        });

    let track_key = viewport.clone();
    el().key(ScrollTrackKey::raw())
        .w(TRACK_W)
        .h_full()
        .min_h(0.0)
        .label("Timeline scrollbar")
        .on_drag(move |s: &mut AppState, d: &mut Drag, tx: &mut Tx| {
            let geo = s.scroll_geo.get();
            if geo[1] <= 0.0 {
                return;
            }
            let [offset, max, viewport, thumb_h] = [geo[0], geo[1], geo[2], geo[3]];
            let span = (viewport - thumb_h).max(1.0);
            if matches!(d.phase, Phase::Down) {
                // Pressing the thumb keeps the grab point; pressing the track
                // centres the thumb under the pointer, as AppKit does.
                let thumb_y = ((offset / max).clamp(0.0, 1.0) * span).round();
                let on_thumb = d.y >= thumb_y - 1.0 && d.y <= thumb_y + thumb_h + 1.0;
                d.data = if on_thumb {
                    d.y - thumb_y
                } else {
                    thumb_h * 0.5
                };
            }
            let y = (d.y - d.data).clamp(0.0, span);
            let want = (y / span * max).clamp(0.0, max);
            tx.scroll_to_instant(track_key.as_str(), 0.0, want);
        })
        .child(thumb)
        .transition(motion::overlay_fade())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_history_shows_no_thumb() {
        let bar = layout(0.0, 0.0, 800.0);
        assert_eq!(bar.alpha, 0.0);
        assert_eq!(bar.thumb[3], 0.0);
        let bar = layout(0.0, 0.4, 800.0);
        assert_eq!(bar.alpha, 0.0, "sub-point slack is not a scrollbar");
    }

    #[test]
    fn the_thumb_is_proportional_and_pinned_to_the_ends() {
        let bar = layout(0.0, 3200.0, 800.0);
        assert!(
            (bar.thumb[3] - 160.0).abs() < 1.0,
            "800 of 4000: {:?}",
            bar.thumb
        );
        assert_eq!(bar.thumb[1], 0.0, "at the top the thumb is at the top");
        let end = layout(3200.0, 3200.0, 800.0);
        assert!(
            (end.thumb[1] - (800.0 - 160.0)).abs() < 1.0,
            "{:?}",
            end.thumb
        );
    }

    #[test]
    fn a_long_history_keeps_a_grabbable_thumb() {
        let bar = layout(0.0, 500_000.0, 800.0);
        assert!(bar.thumb[3] >= MIN_THUMB, "{}", bar.thumb[3]);
    }

    #[test]
    fn dragging_maps_travel_to_offset_and_clamps() {
        let geo = [0.0, 4000.0, 800.0, 160.0];
        assert_eq!(offset_for_pointer(0.0, 0.0, geo), 0.0);
        let mid = offset_for_pointer(320.0, 0.0, geo);
        assert!((mid - 2000.0).abs() < 1.0, "{mid}");
        assert_eq!(offset_for_pointer(10_000.0, 0.0, geo), 4000.0);
        // The grab point inside the thumb is subtracted, so the thumb does not jump.
        let grabbed = offset_for_pointer(400.0, 40.0, geo);
        let free = offset_for_pointer(400.0, 0.0, geo);
        assert!(grabbed < free);
    }

    #[test]
    fn a_viewport_that_does_not_scroll_never_moves() {
        assert_eq!(
            offset_for_pointer(200.0, 0.0, [0.0, 0.0, 800.0, 800.0]),
            0.0
        );
    }
}
