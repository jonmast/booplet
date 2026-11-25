//! Media planning and decoded-texture lookups for `AppState` (booplet-wz9).
//!
//! The timeline and inbox report their visible rows here, the planner decides
//! what to fetch, and the view reads decoded textures back by cache key.

use super::*;

impl AppState {
    /// The timeline viewport's visible rows changed: plan fetches for the media
    /// in them (and cancel what scrolled out). Called from the viewport's
    /// `on_visible_rows`, which ignores the return value: a request changes no
    /// visible state, the bytes arrive later as [`AppMsg::MediaLoaded`].
    pub fn media_window(&mut self, visible: std::ops::Range<usize>, max_w: f32) -> bool {
        // The read policy's "what has been seen" bound (booplet-9yd): the last
        // row the viewport reported on screen. Kept even for a mock backend,
        // because the same bookkeeping decides the boundary once the build has a
        // write path.
        self.read_visible_end = Some(visible.end);
        if !self.backend.is_live() {
            return false;
        }
        let chat_id = self.selected.clone();
        let plan = self.media.plan(&chat_id, &self.timeline, visible, max_w);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
        // The header sits outside the timeline's row window. Planning it here
        // covers the compact layout, where the sidebar (the other mount of the
        // same room texture) never reports a visible window.
        self.plan_header_avatar();
        false
    }

    /// Ask for the next pictures in the current window after a delivery made
    /// room under the in-flight cap. A no-op outside live and before a window.
    pub(crate) fn repump_media(&mut self) {
        let (Some(window), Some(max_w)) = (self.media.window(), self.media.max_w()) else {
            return;
        };
        self.media_window(window, max_w);
    }

    /// The decoded texture for a message's live media, if it has arrived. `max_w`
    /// is the timeline column's width budget: the planner asked for the same
    /// size, so the key matches.
    pub fn bubble_image(&self, msg: &Msg, max_w: f32) -> Option<&rune::Image> {
        let key = msg
            .media_spec
            .as_ref()?
            .cache_key(crate::media_live::bubble_px(
                max_w,
                crate::media_live::REQUEST_SCALE,
            ));
        self.media
            .image(&key)
            .filter(|image| image.error().is_none())
    }

    /// The decoded `Pixels` handle for a cache key, for a view that draws through
    /// `El::pixels` rather than Rune's `Image` (lightbox, video frames).
    pub fn media_pixels(&self, key: &str) -> Option<&rune::Pixels> {
        self.media
            .image(key)
            .filter(|image| image.error().is_none())
            .map(rune::Image::pixels)
    }

    /// The decoded texture for a link card's `og:image`, if it has arrived.
    pub fn preview_image(&self, preview: &LinkPreview) -> Option<&rune::Image> {
        let key = preview
            .image
            .as_ref()?
            .cache_key(crate::media_live::link_px());
        self.media
            .image(&key)
            .filter(|image| image.error().is_none())
    }

    /// The decoded texture for an avatar (`mxc://…`) at `pt` points.
    pub fn avatar_image(&self, mxc: &str, pt: f32) -> Option<&rune::Image> {
        self.avatar_image_spec(&Avatar::plain(mxc), pt)
    }

    /// The decoded texture for an [`Avatar`] (plain or encrypted) at `pt`
    /// points. The bridge-contact rows and every other avatar painter share this
    /// one lookup, so the key the planner requests is the key the view paints.
    pub fn avatar_image_spec(&self, avatar: &Avatar, pt: f32) -> Option<&rune::Image> {
        let key = avatar.spec().cache_key(crate::media_live::avatar_px(
            pt,
            crate::media_live::REQUEST_SCALE,
        ));
        self.media
            .image(&key)
            .filter(|image| image.error().is_none())
    }

    /// Decoded textures resident in the shared media cache (the off-screen
    /// backlog is bounded by `media_live::MEDIA_BYTES`; the pinned viewport is
    /// extra). The inbox avatars share this cache.
    pub fn media_textures_len(&self) -> usize {
        self.media.textures_len()
    }

    /// Decoded bytes resident in the shared media cache, for the memory probe.
    pub fn media_textures_bytes(&self) -> usize {
        self.media.textures_bytes()
    }

    /// The inbox row's room avatar, when the live backend knows the URI and its
    /// texture has arrived. Rows are drawn at 40 pt (favourites at 34), so the
    /// request size is the 40 pt one shared by both: the LRU keeps one texture
    /// per room, downsampled for the smaller cell. The chat header draws the
    /// same texture at 34 pt.
    pub fn chat_avatar_image(&self, chat_id: &str) -> Option<&rune::Image> {
        let avatar = self.backend.avatar(chat_id)?;
        self.avatar_image_spec(&avatar, crate::inbox_row::ROW_AVATAR_PT)
    }

    /// Ask the backend for the open chat's header photo. The header is not a
    /// timeline row, and in the compact layout there is no sidebar to request
    /// the same room texture, so the header must plan it itself.
    pub(crate) fn plan_header_avatar(&mut self) {
        if !self.backend.is_live() || self.selected.is_empty() {
            return;
        }
        let avatar = self.backend.avatar(&self.selected);
        let px = crate::media_live::avatar_px(
            crate::inbox_row::ROW_AVATAR_PT,
            crate::media_live::REQUEST_SCALE,
        );
        let plan = self.media.plan_header_avatar(avatar.as_ref(), px);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
    }

    /// Fetch the `@` picker's avatars at the size its rows draw them. The live
    /// backend de-duplicates by cache key, so a redraw cannot start a second
    /// request; a member with no profile picture keeps the initials disc.
    pub(crate) fn plan_member_avatars(&mut self) {
        if !self.backend.is_live() || self.members.is_empty() {
            return;
        }
        // The picker's rows and the info panel's roster draw the same people at
        // different sizes. The panel's size is only fetched while it is open.
        let mut sizes = vec![crate::view::composer::MENTION_AVATAR_PT];
        if self.info_open {
            sizes.push(crate::info_panel::INFO_AVATAR_PT);
        }
        let mut requests = Vec::new();
        for member in &self.members {
            let Some(avatar) = member.avatar.as_ref().filter(|avatar| !avatar.is_empty()) else {
                continue;
            };
            let spec = avatar.spec();
            for &pt in &sizes {
                let px = crate::media_live::avatar_px(pt, crate::media_live::REQUEST_SCALE);
                let key = spec.cache_key(px);
                if self.media.image(&key).is_none() {
                    requests.push(booplet_ui_model::MediaRequest {
                        key,
                        spec: spec.clone(),
                        px,
                    });
                }
            }
        }
        for request in requests {
            self.backend.request_media(request);
        }
    }

    /// Fetch the new-chat dialog's contact avatars (booplet-ta9). The dialog
    /// draws at most `new_chat::MAX_ROWS` rows and all of them are on screen, so
    /// the planner treats every avatar as visible: the shared request ledger
    /// skips what is in flight or already failed, and the texture cache skips
    /// what is resident, which is what makes a filter change or a reopen instant.
    pub(crate) fn plan_new_chat_avatars(&mut self) {
        if !self.new_chat.open {
            return;
        }
        let rows: Vec<(String, Avatar)> = self
            .new_chat
            .rows()
            .iter()
            .filter_map(|row| {
                let contact = row.contact()?;
                let avatar = contact.avatar.clone().filter(|avatar| !avatar.is_empty())?;
                Some((contact.id.clone(), avatar))
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let px = crate::media_live::avatar_px(
            crate::view::new_chat::ROW_AVATAR_PT,
            crate::media_live::REQUEST_SCALE,
        );
        let plan = self.media.plan_contact_avatars(&rows, px);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
    }

    /// The inbox viewport's visible rows changed: plan live room-avatar fetches
    /// for them, one per visible row, and cancel the ones that scrolled away.
    ///
    /// Paint-only like [`AppState::media_window`]: the handler returns false, so
    /// a scroll does not commit a view pass for a request.
    pub fn inbox_avatar_window(&self) -> Option<std::ops::Range<usize>> {
        self.inbox_avatar_window.clone()
    }

    pub fn inbox_media_window(&mut self, visible: std::ops::Range<usize>) -> bool {
        self.inbox_avatar_window = Some(visible);
        self.replan_inbox_avatars();
        false
    }

    pub(crate) fn replan_inbox_avatars(&mut self) {
        if !self.backend.is_live() {
            return;
        }
        let Some(range) = self.inbox_avatar_window.clone() else {
            return;
        };
        let ids = self.visible_ids();
        // The planner looks ahead by one viewport each way, so it needs the
        // avatar rows around the window, not only the visible ones. A chat
        // without a photo keeps its place with an empty avatar so the margin's
        // row indices stay aligned with the list.
        let mut rows = Vec::with_capacity(ids.len());
        for id in &ids {
            rows.push((id.clone(), self.backend.avatar(id).unwrap_or_default()));
        }
        let px = crate::media_live::avatar_px(
            crate::inbox_row::ROW_AVATAR_PT,
            crate::media_live::REQUEST_SCALE,
        );
        let plan = self.media.plan_inbox_avatars(&rows, range, px);
        for key in plan.cancel {
            self.backend.cancel_media(&key);
        }
        for request in plan.start {
            self.backend.request_media(request);
        }
    }
}
