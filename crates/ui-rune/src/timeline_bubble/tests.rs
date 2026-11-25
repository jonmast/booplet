//! The bubble's unit tests (booplet-8zm).

use super::*;
use booplet_ui_model::model::Tick;

#[cfg(test)]
mod bubble_tests {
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
