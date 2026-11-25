//! The media planner's unit tests (booplet-8zm).

use super::*;

#[cfg(test)]
mod tests {
    use super::*;
    use booplet_ui_model::model::Media;

    fn spec() -> MediaSpec {
        let mut spec = MediaSpec::avatar("mxc://beeper.com/a");
        spec.avatar = false;
        spec
    }

    fn image_msg(id: &str, mxc: &str) -> Msg {
        let mut msg = Msg::new(id, "Ada", "", false, 1_700_000_000);
        let mut spec = MediaSpec::avatar(mxc);
        spec.avatar = false;
        spec.kind = Media::Image;
        spec.aspect = 0.75;
        msg.media_spec = Some(spec);
        msg
    }

    fn text_msg(id: &str) -> Msg {
        Msg::new(id, "Ada", "hello", false, 1_700_000_000)
    }

    #[test]
    fn the_same_request_is_issued_once() {
        let mut requests = MediaRequests::new();
        let spec = spec();
        let key = requests.want(&spec, 360).expect("first request");
        assert_eq!(key, "media:mxc://beeper.com/a:360");
        assert_eq!(requests.want(&spec, 360), None, "still in flight");
        // A different display size is a different texture.
        assert_eq!(
            requests.want(&spec, 1280).as_deref(),
            Some("media:mxc://beeper.com/a:1280")
        );
        requests.done(&key);
        assert!(requests.want(&spec, 360).is_some(), "retried after done");
    }

    #[test]
    fn failures_are_not_retried_in_a_loop() {
        let mut requests = MediaRequests::new();
        let spec = spec();
        let key = requests.want(&spec, 360).expect("request");
        requests.failed(&key);
        assert!(requests.is_failed(&key));
        assert_eq!(requests.want(&spec, 360), None);
        requests.clear();
        assert!(requests.want(&spec, 360).is_some());
    }

    #[test]
    fn display_sizes_are_bounded_and_scale_aware() {
        // Every bubble picture shares one request size, whatever box asks for
        // it: this is what makes a sticker's 148 pt paint and the planner's
        // 420 pt request the same texture.
        assert_eq!(bubble_px(148.0, 2.0), BUBBLE_PX);
        assert_eq!(bubble_px(320.0, 1.0), BUBBLE_PX);
        assert_eq!(bubble_px(4000.0, 1.0), BUBBLE_PX);
        assert_eq!(BUBBLE_PX, 720, "360 pt at 2x, the widest bubble");
        assert_eq!(avatar_px(32.0, 1.0), 32);
        assert_eq!(avatar_px(32.0, 2.0), 64);
        assert_eq!(avatar_px(0.0, 1.0), 16);
    }

    #[test]
    fn only_pictures_are_planned() {
        let mut rows = vec![image_msg("m0", "mxc://beeper.com/0")];
        let mut voice = Msg::new("v", "Ada", "", false, 1_700_000_000);
        voice.media = Media::Voice;
        let mut voice_spec = MediaSpec::avatar("mxc://beeper.com/voice");
        voice_spec.avatar = false;
        voice_spec.kind = Media::Voice;
        voice.media_spec = Some(voice_spec);
        rows.push(voice);
        let mut file = Msg::new("f", "Ada", "", false, 1_700_000_000);
        file.media = Media::File;
        let mut file_spec = MediaSpec::avatar("mxc://beeper.com/file");
        file_spec.avatar = false;
        file_spec.kind = Media::File;
        file.media_spec = Some(file_spec);
        rows.push(file);
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 0..3, 420.0);
        assert_eq!(plan.start.len(), 1, "one picture, not the voice or file");
        assert!(plan.start[0].key.contains("beeper.com/0"));
        // The voice note's row still exists; its bytes arrive on play, not now.
        assert!(rows[1].media_spec.is_some());
    }

    #[test]
    fn visible_rows_fill_the_cap_before_the_margin() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 8..20, 420.0);
        // The first plan for a chat enters it: nothing is cancelled, everything
        // in the window is new.
        assert!(plan.left_chat);
        assert!(plan.cancel.is_empty());
        assert_eq!(plan.start.len(), MAX_INFLIGHT);
        assert!(
            plan.start
                .iter()
                .all(|r| r.key.contains("mxc://beeper.com/")),
            "requests carry the spec they belong to"
        );
        // Bottom-up: the first request is the last visible row. All ten slots
        // belong to visible rows; the margin is planned but waits for a slot.
        let visible: Vec<String> = (8..20)
            .map(|i| format!("media:mxc://beeper.com/{i}:{BUBBLE_PX}"))
            .collect();
        assert!(
            plan.start.iter().all(|r| visible.contains(&r.key)),
            "a prefetch displaced a visible row: {:?}",
            plan.start.iter().map(|r| &r.key).collect::<Vec<_>>()
        );
        assert!(plan.start[0].key.contains("beeper.com/19"));
        assert_eq!(media.inflight_len(), MAX_INFLIGHT);
    }

    #[test]
    fn a_prefetch_margin_is_planned_after_the_visible_rows() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        // Opening a chat plans only what is on screen: no eager download of the
        // previous screenful (see `MediaState::plan`).
        let opening = media.plan("room", &rows, 10..12, 420.0);
        assert_eq!(opening.start.len(), 2, "no look-ahead on the first plan");
        // A scroll establishes the direction of travel and the margin.
        let plan = media.plan("room", &rows, 9..12, 420.0);
        let keys: Vec<&str> = plan.start.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                // the row that scrolled into view
                "media:mxc://beeper.com/9:720",
                // nearest-first look-ahead, biased toward older (the direction
                // of the scroll), then the newer side, up to the in-flight cap
                "media:mxc://beeper.com/8:720",
                "media:mxc://beeper.com/12:720",
                "media:mxc://beeper.com/7:720",
                "media:mxc://beeper.com/13:720",
            ],
            "visible rows first, then the nearest margin the byte budget can hold"
        );
    }

    #[test]
    fn visible_requests_displace_prefetches_when_the_cap_is_full() {
        // The visible screen is text; the whole in-flight cap is prefetch images
        // for the next screen. A jump puts images on screen: their requests must
        // cancel prefetches rather than queue behind them.
        let mut rows: Vec<Msg> = (0..10).map(|i| text_msg(&format!("t{i}"))).collect();
        rows.extend(
            (10..40).map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}"))),
        );
        let mut media = MediaState::new();
        // The first plan arms the window; the second scrolls into the images
        // and fills the cap with prefetches.
        media.plan("room", &rows, 0..10, 420.0);
        let first = media.plan("room", &rows, 0..10, 420.0);
        assert_eq!(first.start.len(), 4, "the byte budget fills with prefetch");
        assert!(first.start.iter().all(|r| {
            let row: usize = r
                .key
                .rsplit(':')
                .nth(1)
                .and_then(|s| s.rsplit('/').next())
                .and_then(|s| s.parse().ok())
                .unwrap_or(usize::MAX);
            (10..14).contains(&row)
        }));

        let plan = media.plan("room", &rows, 14..24, 420.0);
        let started: Vec<&str> = plan.start.iter().map(|r| r.key.as_str()).collect();
        for i in 20..24 {
            let key = format!("media:mxc://beeper.com/{i}:720");
            assert!(
                started.contains(&key.as_str()),
                "visible row {i} did not start: {started:?}"
            );
        }
        assert!(
            plan.cancel.len() >= 4,
            "prefetches were cancelled to make room: {:?}",
            plan.cancel
        );
        assert!(
            plan.cancel.iter().all(|k| {
                let row: usize = k
                    .rsplit(':')
                    .nth(1)
                    .and_then(|s| s.rsplit('/').next())
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(usize::MAX);
                !(14..24).contains(&row)
            }),
            "no visible row's fetch was cancelled: {:?}",
            plan.cancel
        );
    }

    #[test]
    fn only_keys_outside_the_extended_window_are_cancelled() {
        let rows: Vec<Msg> = (0..20)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        // The opening plan has no margin; the second one arms it.
        media.plan("room", &rows, 6..10, 420.0);
        let armed = media.plan("room", &rows, 6..10, 420.0);
        let in_flight: HashSet<String> = armed.start.iter().map(|r| r.key.clone()).collect();
        // A one-row scroll: the extended windows overlap almost completely, so
        // nothing that is still near the viewport may be cancelled.
        let second = media.plan("room", &rows, 7..11, 420.0);
        assert!(
            second.cancel.is_empty(),
            "a neighbouring prefetch was cancelled: {:?}",
            second.cancel
        );
        for key in &in_flight {
            assert!(
                media.requests.is_inflight(key) || media.textures.contains(key),
                "an in-window prefetch was dropped: {key}"
            );
        }
    }

    #[test]
    fn a_row_leaving_the_extended_window_cancels_its_fetch() {
        let rows: Vec<Msg> = (0..10)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        // Arm the window, then plan visible 0..4 with a 4-row margin below.
        media.plan("room", &rows, 0..1, 420.0);
        let first = media.plan("room", &rows, 0..4, 420.0);
        // Visible 0..4 plus a 4-row margin below: rows 0..8 are in flight.
        assert_eq!(first.start.len(), 7, "row 0 was already in flight");
        assert_eq!(media.inflight_len(), 8);
        let second = media.plan("room", &rows, 6..9, 420.0);
        assert!(!second.left_chat);
        // The new extended window is 3..12: rows 0,1,2 left it, rows 3..8 stay.
        assert_eq!(
            second.cancel,
            vec![
                "media:mxc://beeper.com/0:720".to_string(),
                "media:mxc://beeper.com/1:720".to_string(),
                "media:mxc://beeper.com/2:720".to_string(),
            ],
            "only the rows outside the extended window are dropped"
        );
        assert_eq!(media.inflight_len(), 7, "rows 3..9 are still in flight");
    }

    #[test]
    fn leaving_a_chat_releases_the_textures_it_pinned() {
        let rows: Vec<Msg> = (0..20)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        // Eight on-screen pictures are pinned, so they total more than the
        // off-screen budget (8 × the 2 MB estimate).
        for request in media.plan("room", &rows, 0..8, 420.0).start {
            media.loaded(&request.key, b"not-an-image-until-decoded");
        }
        assert!(media.textures_len() >= 8);
        assert!(media.textures.bytes() > MEDIA_BYTES);
        media.leave();
        assert!(
            media.visible_bytes() == 0,
            "no picture is on screen after leaving"
        );
        assert!(
            media.textures.unpinned_bytes() <= MEDIA_BYTES,
            "the old room's pictures are evicted to the budget: {} > {}",
            media.textures.unpinned_bytes(),
            MEDIA_BYTES
        );
        assert!(
            media.textures_len() < 8,
            "the pinned viewport was released: {} resident",
            media.textures_len()
        );
    }

    #[test]
    fn the_byte_budget_bounds_a_media_chat() {
        let rows: Vec<Msg> = (0..40)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let mut keys = Vec::new();
        // Pump the plan the way `AppState::MediaLoaded` does: a delivery frees a
        // slot for the next picture. The eight-row viewport is pinned; the
        // margin is what the byte budget bounds.
        for _ in 0..6 {
            let plan = media.plan("room", &rows, 16..24, 420.0);
            if plan.start.is_empty() {
                break;
            }
            for request in plan.start {
                keys.push(request.key.clone());
                assert!(media.loaded(&request.key, b"not-an-image-until-decoded"));
            }
        }
        assert!(keys.len() >= 12, "delivered {} pictures", keys.len());
        assert!(
            media.textures.unpinned_bytes() <= MEDIA_BYTES,
            "prefetch kept {} bytes over a {} byte budget",
            media.textures.unpinned_bytes(),
            MEDIA_BYTES
        );
        assert!(
            media.textures.bytes() >= media.visible_bytes(),
            "the pinned viewport is counted in the resident bytes"
        );
        // The planner never starts more prefetch than the budget can hold, so
        // nothing it delivered had to be evicted on arrival.
        assert_eq!(
            media.textures_len(),
            keys.len(),
            "a delivered picture was evicted: the plan overspent the budget"
        );
    }

    #[test]
    fn a_prefetch_the_budget_dropped_is_not_fetched_again_until_visible() {
        let rows: Vec<Msg> = (0..60)
            .map(|i| image_msg(&format!("m{i}"), &format!("mxc://beeper.com/{i}")))
            .collect();
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let mut delivered = Vec::new();
        for _ in 0..8 {
            let plan = media.plan("room", &rows, 0..9, 420.0);
            if plan.start.is_empty() {
                break;
            }
            for request in plan.start {
                delivered.push(request.key.clone());
                media.loaded(&request.key, b"not-an-image-until-decoded");
            }
        }
        assert!(
            !media.deferred.is_empty(),
            "the budget deferred a prefetch the window still wants ({} delivered)",
            delivered.len()
        );
        let dropped = media
            .deferred
            .iter()
            .find(|key| !media.textures.contains(key))
            .cloned()
            .expect("a deferred prefetch is not resident");
        // The same window must not fetch it again: that would be an endless
        // fetch → evict → fetch loop.
        let again = media.plan("room", &rows, 0..9, 420.0);
        assert!(
            again.start.iter().all(|r| r.key != dropped),
            "the dropped prefetch was requested again: {:?}",
            again.start
        );
        // Scrolling it on screen makes it visible: visibility always wins.
        let row: usize = dropped
            .rsplit(':')
            .nth(1)
            .and_then(|s| s.rsplit('/').next())
            .and_then(|s| s.parse().ok())
            .expect("row index in the key");
        let visible = media.plan("room", &rows, row..row + 1, 420.0);
        assert!(
            visible.start.iter().any(|r| r.key == dropped),
            "a deferred key that became visible was not fetched: {:?}",
            visible.start
        );
    }

    #[test]
    fn small_avatars_do_not_evict_bubbles_one_for_one() {
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let rows: Vec<Msg> = (0..12)
            .map(|i| image_msg(&format!("b{i}"), &format!("mxc://beeper.com/b{i}")))
            .collect();
        let mut bubbles = Vec::new();
        for _ in 0..2 {
            for request in media.plan("room", &rows, 0..12, 420.0).start {
                bubbles.push(request.key.clone());
                assert!(media.loaded(&request.key, b"bubble"));
            }
        }
        assert_eq!(bubbles.len(), 12, "all twelve bubbles resident");

        // A screenful of room avatars arrives. The old count LRU (12) evicted
        // one bubble per avatar; the byte budget has room for all of them.
        let avatars: Vec<(String, Avatar)> = (0..10)
            .map(|i| {
                (
                    format!("room-{i}"),
                    Avatar::plain(format!("mxc://beeper.com/a{i}")),
                )
            })
            .collect();
        let plan = media.plan_inbox_avatars(&avatars, 0..10, 80);
        assert_eq!(plan.start.len(), 10);
        for request in plan.start {
            assert!(media.loaded(&request.key, b"avatar"));
        }
        for key in &bubbles {
            assert!(
                media.image(key).is_some(),
                "a 35 kB avatar evicted a 2 MB bubble: {key}"
            );
        }
        assert!(media.textures.unpinned_bytes() <= MEDIA_BYTES);
        assert_eq!(media.textures_len(), 22, "12 bubbles + 10 avatars");
    }

    #[test]
    fn the_lightbox_full_size_texture_stays_out_of_the_bubble_cache() {
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        // The viewer insert also reaches this hook; its key is the viewer's and
        // its texture is already in the viewer's own byte-bounded cache.
        assert!(!media.loaded("view:media:mxc://beeper.com/a:1280", b"still"));
        assert_eq!(media.textures_len(), 0);
        assert_eq!(media.textures_bytes(), 0);
    }

    #[test]
    fn a_texture_weight_includes_the_mip_chain() {
        // 720 × 540 RGBA is 1.49 MB; the mip pyramid adds about a third.
        let top = 720 * 540 * 4;
        assert_eq!(texture_bytes(720, 0.75, false), top + top / 3);
        assert_eq!(texture_bytes(80, 1.0, true), 80 * 80 * 4 + 80 * 80 * 4 / 3);
    }

    #[test]
    fn leaving_the_chat_cancels_everything_and_keeps_textures() {
        let rows = vec![image_msg("m0", "mxc://beeper.com/0")];
        let mut media = MediaState::new();
        media.attach_decoder(ImageCache::new(std::sync::Arc::new(|| {})));
        let first = media.plan("room-a", &rows, 0..1, 420.0);
        assert_eq!(media.inflight_len(), 1);
        let key = first.start[0].key.clone();
        // A loaded blob stays resident across the switch (the LRU owns it).
        assert!(media.loaded(&key, b"not-an-image-until-decoded"));
        assert_eq!(media.textures_len(), 1);

        let plan = media.plan(
            "room-b",
            &[image_msg("n0", "mxc://beeper.com/1")],
            0..1,
            420.0,
        );
        assert!(plan.left_chat);
        assert_eq!(
            plan.cancel,
            vec![key.clone()],
            "the old chat's fetch is dropped"
        );
        assert_eq!(media.inflight_len(), 1, "room-b's own request");
        assert_eq!(media.textures_len(), 1, "the texture survives the switch");
    }

    #[test]
    fn a_failed_key_is_not_asked_for_again() {
        let rows = vec![image_msg("m0", "mxc://beeper.com/bad")];
        let mut media = MediaState::new();
        let plan = media.plan("room", &rows, 0..1, 420.0);
        let key = plan.start[0].key.clone();
        media.failed(&key);
        let again = media.plan("room", &rows, 0..1, 420.0);
        assert!(again.start.is_empty());
    }
}
