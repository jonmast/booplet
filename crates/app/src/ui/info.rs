//! Chat Info right panel: network + participants (lazy) + shared media grid
//! (lazy) + mute/pin/archive toggles. Toggles are disabled for the live
//! read-only build; the mock updates its in-memory state.

use std::cell::Cell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::model::{ChatSummary, GalleryItem, Network};
use crate::paint::{self, Glyph};
use crate::state::AppState;
use crate::ui::{blur, viewer};

pub struct ChatInfoPanel {
    pub root: gtk::Box,
    pub close_btn: gtk::Button,
    state: Rc<AppState>,
    name: gtk::Label,
    subtitle: gtk::Label,
    avatar: gtk::DrawingArea,
    badge: gtk::DrawingArea,
    network_line: gtk::Label,
    participants: gtk::Box,
    media_grid: gtk::FlowBox,
    media_empty: gtk::Label,
    media_more: gtk::Label,
    mute: gtk::Switch,
    pin: gtk::Switch,
    archive: gtk::Button,
    archive_icon: gtk::Box,
    archive_label: gtk::Label,
    load_generation: Cell<u64>,
}

impl ChatInfoPanel {
    pub fn new(state: &Rc<AppState>) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("bp-info");
        // The split view owns the width (min/max sidebar width). Requesting a
        // fixed width here made GTK measure 300 px against a 286 px allocation
        // and spam Gtk-CRITICAL every frame of the reveal animation.
        root.set_hexpand(true);
        root.set_vexpand(true);

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.add_css_class("bp-info-head");
        let title = gtk::Label::new(Some("Chat info"));
        title.add_css_class("bp-info-title");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        let close_btn = paint::icon_button(Glyph::Close, 14, "Close chat info");
        header.append(&title);
        header.append(&close_btn);
        root.append(&header);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.add_css_class("bp-info-body");
        scroller.set_child(Some(&body));
        root.append(&scroller);

        // ---- profile card -------------------------------------------------
        let profile = gtk::Box::new(gtk::Orientation::Vertical, 8);
        profile.add_css_class("bp-info-profile");
        let avatar = paint::avatar(String::new(), 0, true, 64);
        avatar.set_halign(gtk::Align::Center);
        let avatar_overlay = gtk::Overlay::new();
        avatar_overlay.set_child(Some(&avatar));
        let badge = paint::network_badge(Network::Sms, 18, Some(paint::surface()));
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::End);
        avatar_overlay.add_overlay(&badge);
        avatar_overlay.set_halign(gtk::Align::Center);
        let name = gtk::Label::new(None);
        name.add_css_class("bp-info-name");
        name.set_halign(gtk::Align::Center);
        name.set_wrap(true);
        name.set_justify(gtk::Justification::Center);
        name.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
        let subtitle = gtk::Label::new(None);
        subtitle.add_css_class("bp-info-sub");
        subtitle.set_halign(gtk::Align::Center);
        subtitle.set_wrap(true);
        subtitle.set_justify(gtk::Justification::Center);
        subtitle.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
        profile.append(&avatar_overlay);
        profile.append(&name);
        profile.append(&subtitle);
        body.append(&profile);

        // ---- network ------------------------------------------------------
        body.append(&section_title("Network"));
        let network_line = gtk::Label::new(None);
        network_line.add_css_class("bp-info-network");
        network_line.set_xalign(0.0);
        network_line.set_wrap(true);
        let network_wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
        network_wrap.add_css_class("bp-info-sectionbody");
        network_wrap.append(&network_line);
        body.append(&network_wrap);

        // ---- actions ------------------------------------------------------
        body.append(&section_title("Actions"));
        let actions = gtk::Box::new(gtk::Orientation::Vertical, 0);
        actions.add_css_class("bp-info-actions");
        let (mute_row, mute) = toggle_row("Mute notifications", Glyph::BellOff);
        let (pin_row, pin) = toggle_row("Pin to top", Glyph::Bookmark);
        let (archive_btn, archive_icon, archive_label) = action_row("Archive", Glyph::Archive);
        actions.append(&mute_row);
        actions.append(&pin_row);
        actions.append(&archive_btn);
        body.append(&actions);

        // ---- participants -------------------------------------------------
        body.append(&section_title("Participants"));
        let participants = gtk::Box::new(gtk::Orientation::Vertical, 0);
        participants.add_css_class("bp-info-people");
        body.append(&participants);

        // ---- shared media -------------------------------------------------
        body.append(&section_title("Shared media"));
        // A flow box wraps to one column when the sidebar is squeezed; a fixed
        // 3-column grid forced a 276 px minimum, which GTK allocated 138 px
        // during the overlay animation (the "Allocation width too small"
        // Gtk-CRITICAL spam).
        let media_grid = gtk::FlowBox::new();
        media_grid.set_selection_mode(gtk::SelectionMode::None);
        media_grid.set_max_children_per_line(3);
        media_grid.set_min_children_per_line(1);
        media_grid.set_row_spacing(4);
        media_grid.set_column_spacing(4);
        media_grid.set_halign(gtk::Align::Start);
        media_grid.set_valign(gtk::Align::Start);
        media_grid.add_css_class("bp-info-media");
        let media_wrap = gtk::Box::new(gtk::Orientation::Vertical, 6);
        media_wrap.add_css_class("bp-info-sectionbody");
        media_wrap.append(&media_grid);
        let media_empty = gtk::Label::new(Some("Photos and videos from this chat appear here."));
        media_empty.add_css_class("bp-info-empty");
        media_empty.set_wrap(true);
        media_empty.set_xalign(0.0);
        let media_more = gtk::Label::new(None);
        media_more.add_css_class("bp-info-more");
        media_more.set_xalign(0.0);
        media_more.set_visible(false);
        media_wrap.append(&media_empty);
        media_wrap.append(&media_more);
        body.append(&media_wrap);

        let panel = Rc::new(Self {
            root,
            close_btn,
            state: state.clone(),
            name,
            subtitle,
            avatar,
            badge,
            network_line,
            participants,
            media_grid,
            media_empty,
            media_more,
            mute,
            pin,
            archive: archive_btn,
            archive_icon,
            archive_label,
            load_generation: Cell::new(0),
        });
        panel.wire_toggles();
        panel
    }

    fn wire_toggles(self: &Rc<Self>) {
        let live = self.state.backend.is_live();
        for switch in [&self.mute, &self.pin] {
            switch.set_sensitive(!live);
        }
        self.archive.set_sensitive(!live);
        if live {
            for switch in [&self.mute, &self.pin] {
                switch.set_tooltip_text(Some("Read-only test build"));
            }
            self.archive.set_tooltip_text(Some("Read-only test build"));
        }

        {
            let weak = Rc::downgrade(self);
            self.mute.connect_state_set(move |_, active| {
                if let Some(panel) = weak.upgrade() {
                    if let Some(chat) = panel.state.current_chat_snapshot() {
                        // Take the snapshot value, never hold the ChatData guard
                        // across `toggle_mute` (it emits `changed`, which
                        // re-enters ChatSummary::data()).
                        let muted = chat.data().muted;
                        if muted != active {
                            panel.state.toggle_mute(&chat);
                        }
                    }
                }
                gtk::glib::Propagation::Proceed
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.pin.connect_state_set(move |_, active| {
                if let Some(panel) = weak.upgrade() {
                    if let Some(chat) = panel.state.current_chat_snapshot() {
                        let pinned = chat.data().pinned;
                        if pinned != active {
                            panel.state.toggle_pin(&chat);
                        }
                    }
                }
                gtk::glib::Propagation::Proceed
            });
        }
        {
            // Archive is an action, not a toggle switch: archiving closes the
            // open chat, so a switch would be misleading (and its programmatic
            // `set_active` re-entered `archive()` from `refresh`).
            let weak = Rc::downgrade(self);
            self.archive.connect_clicked(move |_| {
                let Some(panel) = weak.upgrade() else {
                    return;
                };
                let Some(chat) = panel.state.current_chat_snapshot() else {
                    return;
                };
                panel.state.toggle_archive(&chat);
                if panel.state.current_chat_snapshot().is_none() {
                    if let Some(split) = &*panel.state.info_split.borrow() {
                        split.set_show_sidebar(false);
                    }
                }
            });
        }
    }

    /// Called whenever the open chat changes and on mute/pin updates.
    pub fn refresh(self: &Rc<Self>, chat: &ChatSummary) {
        let (
            id,
            network,
            chat_name,
            is_dm,
            members_count,
            avatar_label,
            seed,
            phone,
            members,
            avatar_mxc,
            muted,
            pinned,
            archived,
        ) = {
            let data = chat.data();
            (
                data.id.clone(),
                data.network,
                data.name.clone(),
                data.is_dm,
                data.members,
                data.avatar_label.clone(),
                data.avatar_seed,
                data.avatar_phone,
                data.member_names.clone(),
                data.avatar_url.clone(),
                data.muted,
                data.pinned,
                data.archived,
            )
        };
        self.name.set_label(&chat_name);
        self.subtitle.set_label(&format!(
            "{} · {}",
            network.label(),
            if is_dm {
                "direct message".to_owned()
            } else {
                format!("{members_count} people")
            }
        ));
        // `Network` section: account line only. Prefixing `network.label()`
        // again produced "WhatsApp / WhatsApp · +1 415…".
        self.network_line.set_label(network.account_label());

        // avatar (mxc if the bridge supplied one)
        let label = avatar_label;
        let avatar_key = avatar_mxc.map(|mxc| {
            self.state.ensure_avatar(&mxc, 64);
            format!("avatar:{mxc}@128")
        });
        let textures = self.state.textures.clone();
        self.avatar.set_draw_func(move |_a, cr, w, h| {
            let s = w.min(h) as f64;
            if let Some(key) = &avatar_key
                && let Some(texture) = textures.borrow_mut().get(key)
            {
                paint::draw_texture_cover(cr, 0.0, 0.0, s, s, texture, s / 2.0);
                return;
            }
            paint::draw_chat_avatar(cr, s, &label, seed, is_dm, phone, &members, true);
        });
        self.badge.set_draw_func(move |_a, cr, w, h| {
            paint::draw_network_badge(cr, w.min(h) as f64, network, Some(paint::surface()), false);
        });

        self.mute.set_active(muted);
        self.pin.set_active(pinned);
        // A button, not a switch: never emits an action while syncing state.
        self.archive_label
            .set_label(if archived { "Move to Inbox" } else { "Archive" });
        while let Some(child) = self.archive_icon.first_child() {
            self.archive_icon.remove(&child);
        }
        let glyph = if archived {
            Glyph::Inbox
        } else {
            Glyph::Archive
        };
        self.archive_icon.append(&paint::icon_themed(glyph, 16));
        let live = self.state.backend.is_live();
        for switch in [&self.mute, &self.pin] {
            switch.set_sensitive(!live);
        }
        self.archive.set_sensitive(!live);
        self.archive.set_tooltip_text(Some(if live {
            "Read-only test build"
        } else if archived {
            "Move this chat back to the Inbox"
        } else {
            "Archive this chat"
        }));

        // Lazy sections: populate on idle so opening the panel never blocks.
        let generation = self.load_generation.get() + 1;
        self.load_generation.set(generation);
        while let Some(child) = self.participants.first_child() {
            self.participants.remove(&child);
        }
        while let Some(child) = self.media_grid.first_child() {
            self.media_grid.remove(&child);
        }
        self.media_empty.set_visible(true);
        self.media_more.set_visible(false);
        let weak = Rc::downgrade(self);
        gtk::glib::idle_add_local_once(move || {
            let Some(panel) = weak.upgrade() else {
                return;
            };
            if panel.load_generation.get() != generation {
                return;
            }
            panel.load_participants(&id);
            panel.load_media(&id);
        });
    }

    fn load_participants(self: &Rc<Self>, chat_id: &str) {
        let names = self.state.backend.participants(chat_id);
        if names.is_empty() {
            let empty = gtk::Label::new(Some(
                "The member list appears after the room finishes syncing.",
            ));
            empty.add_css_class("bp-info-empty");
            empty.set_wrap(true);
            empty.set_xalign(0.0);
            self.participants.append(&empty);
            return;
        }
        for name in names.iter().take(14) {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
            row.add_css_class("bp-person");
            let avatar = paint::avatar(
                crate::util::initials(name),
                crate::util::hash64(name),
                true,
                26,
            );
            let label = gtk::Label::new(Some(name));
            label.add_css_class("bp-person-name");
            label.set_xalign(0.0);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_hexpand(true);
            row.append(&avatar);
            row.append(&label);
            self.participants.append(&row);
        }
        let (is_dm, total) = self
            .state
            .current_chat_snapshot()
            .map(|c| (c.data().is_dm, c.data().members))
            .unwrap_or((true, 0));
        let shown = names.len().min(14) as u32;
        // A DM has one counterpart (plus you), so "+N other members" was wrong
        // there; only groups get the remaining-member line.
        if !is_dm && total > shown {
            let rest = total - shown;
            let more = gtk::Label::new(Some(&format!(
                "+ {rest} other member{}",
                if rest == 1 { "" } else { "s" }
            )));
            more.add_css_class("bp-info-more");
            more.set_xalign(0.0);
            self.participants.append(&more);
        }
    }

    fn load_media(self: &Rc<Self>, chat_id: &str) {
        let items = self.state.backend.shared_media(chat_id);
        if items.is_empty() {
            self.media_empty.set_visible(true);
            return;
        }
        self.media_empty.set_visible(false);
        let total = items.len();
        for (i, item) in items.into_iter().take(18).enumerate() {
            let cell = media_cell(self.state.clone(), item, i);
            self.media_grid.insert(&cell, -1);
        }
        if total > 18 {
            self.media_more.set_label(&format!("+ {} more", total - 18));
            self.media_more.set_visible(true);
        }
    }
}

fn media_cell(state: Rc<AppState>, item: GalleryItem, index: usize) -> gtk::Button {
    let btn = gtk::Button::new();
    btn.add_css_class("bp-media-cell");
    let area = gtk::DrawingArea::new();
    area.set_content_width(76);
    area.set_content_height(76);
    let key = item.media_id.as_ref().map(|id| {
        state.ensure_media(id, 80);
        format!("media:{id}@160")
    });
    let textures = state.media_textures.clone();
    let placeholder = item
        .blurhash
        .as_deref()
        .and_then(|h| blur::decode(h, 32, 32))
        .map(Rc::new);
    let video = item.video;
    let seed = item.seed;
    area.set_draw_func(move |_a, cr, w, h| {
        let (wf, hf) = (w as f64, h as f64);
        paint::round_rect(cr, 0.0, 0.0, wf, hf, 8.0);
        cr.clip();
        if let Some(key) = &key
            && let Some(texture) = textures.borrow_mut().get(key)
        {
            paint::draw_texture_cover(cr, 0.0, 0.0, wf, hf, texture, 8.0);
        } else if let Some(p) = &placeholder {
            blur::draw_cover(cr, 0.0, 0.0, wf, hf, 8.0, p);
        } else {
            let c = crate::util::avatar_color(crate::util::color_index(seed));
            paint::set_source(cr, c, 0.85);
            cr.rectangle(0.0, 0.0, wf, hf);
            let _ = cr.fill();
            paint::glyph(cr, Glyph::Photo, 24.0, (1.0, 1.0, 1.0), 0.9);
        }
        if video {
            cr.translate(wf / 2.0 - 11.0, hf / 2.0 - 11.0);
            paint::glyph(cr, Glyph::Play, 22.0, (1.0, 1.0, 1.0), 0.95);
        }
    });
    btn.set_child(Some(&area));
    btn.connect_clicked(move |_| {
        let items: Vec<GalleryItem> = state
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| state.backend.shared_media(&c.data().id))
            .unwrap_or_default();
        if !items.is_empty() {
            viewer::open(&state, items, index);
        }
    });
    btn
}

fn section_title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("bp-info-section");
    label.set_xalign(0.0);
    label
}

fn toggle_row(text: &str, glyph: Glyph) -> (gtk::Box, gtk::Switch) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("bp-info-toggle");
    let icon = paint::icon_themed(glyph, 16);
    let label = gtk::Label::new(Some(text));
    label.add_css_class("bp-info-toggle-label");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    row.append(&icon);
    row.append(&label);
    row.append(&switch);
    (row, switch)
}

/// A full-width action button (icon + label + chevron) for things that act on
/// the chat instead of toggling a setting. Returns the button plus the icon slot
/// and label so `refresh` can relabel it.
fn action_row(text: &str, glyph: Glyph) -> (gtk::Button, gtk::Box, gtk::Label) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.add_css_class("bp-info-toggle");
    row.add_css_class("action");
    row.set_hexpand(true);
    let icon = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    icon.set_valign(gtk::Align::Center);
    icon.append(&paint::icon_themed(glyph, 16));
    let label = gtk::Label::new(Some(text));
    label.add_css_class("bp-info-toggle-label");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    let chevron = paint::icon_themed(Glyph::ChevronRight, 14);
    chevron.add_css_class("bp-info-chevron");
    let btn = gtk::Button::new();
    btn.add_css_class("bp-info-action");
    btn.set_child(Some(&row));
    row.append(&icon);
    row.append(&label);
    row.append(&chevron);
    (btn, icon, label)
}
