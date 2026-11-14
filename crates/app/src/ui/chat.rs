//! Chat pane: header, virtualized timeline, typing indicator, composer.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::live::proto::{RowData, RowKind, TimelineDiff};
use crate::live::timeline::LiveTimeline;
use crate::model::*;
use crate::paint::{self, Glyph};
use crate::state::AppState;
use crate::ui::composer::Composer;
use crate::util;

// ---------------------------------------------------------------------------
// Timeline row
// ---------------------------------------------------------------------------

mod row_imp {
    use super::*;

    pub struct Parts {
        pub divider: gtk::Label,
        pub notice: gtk::Label,
        pub msg: gtk::Box,
        pub avatar_slot: gtk::Box,
        pub avatar: gtk::DrawingArea,
        pub sender: gtk::Label,
        pub bubble: gtk::Box,
        pub reply: gtk::Box,
        pub reply_sender: gtk::Label,
        pub reply_excerpt: gtk::Label,
        pub body: gtk::Label,
        pub media: gtk::DrawingArea,
        pub voice: gtk::Box,
        pub voice_len: gtk::Label,
        pub file: gtk::Box,
        pub file_name: gtk::Label,
        pub link: gtk::Box,
        pub link_thumb: gtk::DrawingArea,
        pub link_title: gtk::Label,
        pub link_desc: gtk::Label,
        pub link_domain: gtk::Label,
        pub reactions: gtk::Box,
        pub meta: gtk::Box,
        pub time: gtk::Label,
        pub ticks: gtk::Label,
    }

    #[derive(Default)]
    pub struct TimelineRow {
        pub parts: OnceCell<Parts>,
        pub bound: RefCell<Option<(TimelineItem, MessageObject)>>,
        pub status_handler: RefCell<Option<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TimelineRow {
        const NAME: &'static str = "BpTimelineRow";
        type Type = super::TimelineRow;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for TimelineRow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_orientation(gtk::Orientation::Horizontal);
            obj.set_spacing(9);
            obj.add_css_class("bp-trow");
            obj.set_margin_start(16);
            obj.set_margin_end(16);

            let divider = gtk::Label::new(None);
            divider.add_css_class("bp-daylabel");
            divider.set_hexpand(true);
            divider.set_halign(gtk::Align::Center);
            divider.set_visible(false);

            let notice = gtk::Label::new(None);
            notice.add_css_class("bp-notice");
            notice.set_hexpand(true);
            notice.set_halign(gtk::Align::Center);
            notice.set_visible(false);
            notice.set_wrap(true);

            // avatar slot (fixed width so grouped bubbles stay aligned)
            let avatar = paint::avatar(String::new(), 0, true, 26);
            let avatar_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            avatar_slot.set_width_request(26);
            avatar_slot.set_valign(gtk::Align::End);
            avatar_slot.append(&avatar);
            avatar_slot.set_visible(false);

            let sender = gtk::Label::new(None);
            sender.set_xalign(0.0);
            sender.add_css_class("bp-msgsender");
            sender.set_visible(false);

            // reply quote
            let reply_accent = gtk::Box::new(gtk::Orientation::Vertical, 0);
            reply_accent.set_width_request(3);
            reply_accent.add_css_class("bp-quotebar");
            let reply_texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
            reply_texts.set_hexpand(true);
            let reply_sender = gtk::Label::new(None);
            reply_sender.set_xalign(0.0);
            reply_sender.add_css_class("bp-quotesender");
            let reply_excerpt = gtk::Label::new(None);
            reply_excerpt.set_xalign(0.0);
            reply_excerpt.set_ellipsize(gtk::pango::EllipsizeMode::End);
            reply_excerpt.add_css_class("bp-quoteexcerpt");
            reply_texts.append(&reply_sender);
            reply_texts.append(&reply_excerpt);
            let reply = gtk::Box::new(gtk::Orientation::Horizontal, 7);
            reply.add_css_class("bp-quote");
            reply.append(&reply_accent);
            reply.append(&reply_texts);
            reply.set_visible(false);

            let body = gtk::Label::new(None);
            body.set_wrap(true);
            body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
            body.set_max_width_chars(56);
            body.set_xalign(0.0);
            body.set_selectable(true);
            body.add_css_class("bp-body");

            // media
            let media = gtk::DrawingArea::new();
            media.set_content_width(238);
            media.set_content_height(134);
            media.set_visible(false);
            media.add_css_class("bp-media");
            media.set_halign(gtk::Align::Start);

            let voice = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            voice.add_css_class("bp-voice");
            let play = paint::icon(Glyph::Play, 18, (1.0, 1.0, 1.0), 1.0);
            let wave_area = gtk::DrawingArea::new();
            wave_area.set_content_width(132);
            wave_area.set_content_height(22);
            wave_area.set_draw_func(|_a, cr, w, h| {
                let n = 26;
                for i in 0..n {
                    let x = i as f64 * (w as f64 / n as f64);
                    let amp = ((i * 37) % 11) as f64 / 11.0;
                    let bh = 3.0 + amp * (h as f64 - 6.0);
                    paint::set_source(cr, (1.0, 1.0, 1.0), 0.55);
                    cr.rectangle(x, (h as f64 - bh) / 2.0, 2.0, bh);
                    let _ = cr.fill();
                }
            });
            wave_area.set_valign(gtk::Align::Center);
            let voice_len = gtk::Label::new(Some("0:42"));
            voice_len.add_css_class("bp-voicelen");
            voice.append(&play);
            voice.append(&wave_area);
            voice.append(&voice_len);
            voice.set_visible(false);

            let file = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            file.add_css_class("bp-filecard");
            let file_icon = paint::icon_themed(Glyph::File, 20);
            let file_name = gtk::Label::new(Some("document.pdf"));
            file_name.add_css_class("bp-filename");
            file.append(&file_icon);
            file.append(&file_name);
            file.set_visible(false);

            // link preview card
            let link_thumb = gtk::DrawingArea::new();
            link_thumb.set_content_width(48);
            link_thumb.set_content_height(48);
            let link_title = gtk::Label::new(None);
            link_title.set_xalign(0.0);
            link_title.set_ellipsize(gtk::pango::EllipsizeMode::End);
            link_title.add_css_class("bp-linktitle");
            let link_desc = gtk::Label::new(None);
            link_desc.set_xalign(0.0);
            link_desc.set_ellipsize(gtk::pango::EllipsizeMode::End);
            link_desc.add_css_class("bp-linkdesc");
            let link_domain = gtk::Label::new(None);
            link_domain.set_xalign(0.0);
            link_domain.add_css_class("bp-linkdomain");
            let link_texts = gtk::Box::new(gtk::Orientation::Vertical, 1);
            link_texts.set_hexpand(true);
            link_texts.append(&link_domain);
            link_texts.append(&link_title);
            link_texts.append(&link_desc);
            let link = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            link.add_css_class("bp-linkcard");
            link.append(&link_thumb);
            link.append(&link_texts);
            link.set_visible(false);

            let reactions = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            reactions.add_css_class("bp-reactions");
            reactions.set_visible(false);

            let bubble = gtk::Box::new(gtk::Orientation::Vertical, 5);
            bubble.add_css_class("bp-bubble");
            bubble.append(&reply);
            bubble.append(&body);
            bubble.append(&media);
            bubble.append(&voice);
            bubble.append(&file);
            bubble.append(&link);
            bubble.append(&reactions);

            let time = gtk::Label::new(None);
            time.add_css_class("bp-msgtime");
            let ticks = gtk::Label::new(None);
            ticks.add_css_class("bp-tick");
            ticks.set_visible(false);
            let meta = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            meta.add_css_class("bp-msgmeta");
            meta.set_halign(gtk::Align::End);
            meta.append(&time);
            meta.append(&ticks);
            bubble.append(&meta);

            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.append(&sender);
            content.append(&bubble);

            let msg = gtk::Box::new(gtk::Orientation::Horizontal, 9);
            msg.append(&avatar_slot);
            msg.append(&content);

            gtk::prelude::BoxExt::append(&*obj, &divider);
            gtk::prelude::BoxExt::append(&*obj, &notice);
            gtk::prelude::BoxExt::append(&*obj, &msg);

            let _ = self.parts.set(Parts {
                divider,
                notice,
                msg,
                avatar_slot,
                avatar,
                sender,
                bubble,
                reply,
                reply_sender,
                reply_excerpt,
                body,
                media,
                voice,
                voice_len,
                file,
                file_name,
                link,
                link_thumb,
                link_title,
                link_desc,
                link_domain,
                reactions,
                meta,
                time,
                ticks,
            });
        }
    }

    impl WidgetImpl for TimelineRow {}
    impl BoxImpl for TimelineRow {}
}

glib::wrapper! {
    pub struct TimelineRow(ObjectSubclass<row_imp::TimelineRow>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl TimelineRow {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn parts(&self) -> &row_imp::Parts {
        self.imp().parts.get().expect("timeline parts")
    }

    pub fn bound_message(&self) -> Option<MessageObject> {
        self.imp().bound.borrow().as_ref().map(|(_, m)| m.clone())
    }

    pub fn unbind(&self) {
        if let Some(id) = self.imp().status_handler.borrow_mut().take() {
            if let Some((_, m)) = &*self.imp().bound.borrow() {
                m.disconnect(id);
            }
        }
        *self.imp().bound.borrow_mut() = None;
    }

    pub fn bind(
        &self,
        item: &TimelineItem,
        state: &Rc<AppState>,
        first_in_group: bool,
        last_in_group: bool,
    ) {
        let p = self.parts();
        let d = item.data();
        let imp = self.imp();
        self.unbind();
        self.set_visible(true);

        // reset
        p.divider.set_visible(false);
        p.notice.set_visible(false);
        p.msg.set_visible(false);
        p.media.set_visible(false);
        p.voice.set_visible(false);
        p.file.set_visible(false);
        p.link.set_visible(false);
        p.reactions.set_visible(false);
        p.reply.set_visible(false);
        p.ticks.set_visible(false);
        p.time.set_visible(false);
        p.sender.set_visible(false);
        p.avatar_slot.set_visible(false);
        self.set_halign(gtk::Align::Fill);
        self.remove_css_class("own");
        p.bubble.remove_css_class("own");
        p.bubble.remove_css_class("tail");
        p.bubble.remove_css_class("cont");
        p.bubble.remove_css_class("notice");
        self.set_tooltip_text(None);
        p.body.remove_css_class("own");
        p.body.remove_css_class("sticker");
        p.body.remove_css_class("utd");
        p.bubble.remove_css_class("sticker");
        p.divider.remove_css_class("accent");

        if d.kind == Some(TimelineKind::Hidden) {
            // The source timeline item is consumed by the mapper (e.g. a Beeper
            // delivery report). Collapse the row completely.
            self.set_visible(false);
            return;
        }

        match d.kind {
            Some(TimelineKind::Divider) => {
                p.divider.set_label(&d.label);
                p.divider.set_visible(true);
                if d.accent {
                    p.divider.add_css_class("accent");
                }
                self.set_margin_top(if d.accent { 8 } else { 10 });
                self.set_margin_bottom(if d.accent { 6 } else { 4 });
            }
            Some(TimelineKind::Notice) => {
                p.notice.set_label(&d.label);
                p.notice.set_visible(true);
                self.set_margin_top(6);
                self.set_margin_bottom(6);
            }
            Some(TimelineKind::Message) => {
                let Some(msg) = d.message.clone() else {
                    return;
                };
                let md = msg.data();
                p.msg.set_visible(true);
                self.set_margin_top(if first_in_group { 9 } else { 2 });
                self.set_margin_bottom(0);

                p.body.set_label(&md.body);
                p.body.set_visible(!md.body.is_empty());
                p.body.set_max_width_chars(if md.is_me { 48 } else { 56 });
                if md.utd {
                    p.body.add_css_class("utd");
                }

                // own vs other
                if md.is_me {
                    self.add_css_class("own");
                    self.set_halign(gtk::Align::End);
                    p.bubble.add_css_class("own");
                    p.sender.set_visible(false);
                    p.avatar_slot.set_visible(false);
                } else {
                    self.set_halign(gtk::Align::Start);
                    p.avatar_slot.set_visible(true);
                    // membership chip avatar only on first message of a group
                    p.avatar.set_opacity(if first_in_group { 1.0 } else { 0.0 });
                    let label = util::initials(&md.sender);
                    let seed = md.sender_seed;
                    let sender_avatar = md.avatar_url.clone();
                    if let Some(mxc) = &sender_avatar {
                        state.ensure_avatar(mxc, 26);
                    }
                    let avatar_key = sender_avatar.map(|m| format!("avatar:{m}@52"));
                    let textures = state.textures.clone();
                    p.avatar.set_draw_func(move |_a, cr, w, h| {
                        let s = w.min(h) as f64;
                        if let Some(key) = &avatar_key
                            && let Some(texture) = textures.borrow_mut().get(key)
                        {
                            paint::draw_texture_cover(cr, 0.0, 0.0, s, s, texture, s / 2.0);
                            return;
                        }
                        paint::draw_avatar(cr, s, &label, seed, true);
                    });
                    if d.show_sender && first_in_group {
                        p.sender.set_label(&md.sender);
                        let color =
                            paint::hex(util::avatar_color(util::color_index(md.sender_seed)));
                        // a slightly lighter colour reads better on dark surfaces
                        p.sender.set_markup(&format!(
                            "<span foreground=\"{}\" weight=\"bold\">{}</span>",
                            color,
                            glib::markup_escape_text(&md.sender)
                        ));
                        p.sender.set_visible(true);
                    }
                }
                if last_in_group {
                    p.bubble.add_css_class("tail");
                }
                if !first_in_group {
                    p.bubble.add_css_class("cont");
                }
                self.set_tooltip_text(Some(&util::full_time(md.ts)));

                // reply quote
                if let Some(r) = &md.reply_to {
                    p.reply_sender.set_label(&r.sender);
                    p.reply_excerpt.set_label(&r.excerpt);
                    p.reply.set_visible(true);
                }

                // media
                match md.media {
                    MediaKind::Image | MediaKind::Video => {
                        p.media.set_visible(true);
                        let seed = md.id as u64 ^ md.ts as u64;
                        let video = md.media == MediaKind::Video;
                        let media_id = md.media_id.clone();
                        if let Some(id) = &media_id {
                            state.ensure_media(id, 238);
                        }
                        let texture_key = media_id.map(|id| format!("media:{id}@476"));
                        let textures = state.media_textures.clone();
                        p.media.set_draw_func(move |_a, cr, w, h| {
                            let (wf, hf) = (w as f64, h as f64);
                            if let Some(key) = &texture_key
                                && let Some(texture) = textures.borrow_mut().get(key)
                            {
                                paint::draw_texture_cover(cr, 0.0, 0.0, wf, hf, texture, 12.0);
                                if video {
                                    cr.save();
                                    let gsz = 34.0;
                                    cr.translate((wf - gsz) / 2.0, (hf - gsz) / 2.0);
                                    paint::glyph(cr, Glyph::Play, gsz, (1.0, 1.0, 1.0), 0.92);
                                    cr.restore();
                                }
                                return;
                            }
                            let c = util::avatar_color(util::color_index(seed));
                            cr.save();
                            paint::round_rect(cr, 0.0, 0.0, wf, hf, 12.0);
                            cr.clip();
                            paint::set_source(cr, c, 0.55);
                            cr.rectangle(0.0, 0.0, wf, hf);
                            let _ = cr.fill();
                            // soft diagonal highlight
                            let g = gtk::cairo::LinearGradient::new(0.0, 0.0, wf, hf);
                            g.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.16);
                            g.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.12);
                            let _ = cr.set_source(&g);
                            cr.rectangle(0.0, 0.0, wf, hf);
                            let _ = cr.fill();
                            cr.restore();
                            let gsz = if video { 34.0 } else { 30.0 };
                            cr.save();
                            cr.translate((wf - gsz) / 2.0, (hf - gsz) / 2.0);
                            paint::glyph(
                                cr,
                                if video { Glyph::Play } else { Glyph::Photo },
                                gsz,
                                (1.0, 1.0, 1.0),
                                0.92,
                            );
                            cr.restore();
                        });
                    }
                    MediaKind::Voice => {
                        p.voice.set_visible(true);
                        p.voice_len.set_label(&duration_label(md.media_duration_ms));
                    }
                    MediaKind::File => {
                        p.file.set_visible(true);
                        p.file_name
                            .set_label(if md.body.is_empty() { "file" } else { &md.body });
                    }
                    MediaKind::Sticker => {
                        p.media.set_visible(false);
                        p.body.set_label(if md.body.is_empty() {
                            "Sticker"
                        } else {
                            &md.body
                        });
                        p.body.add_css_class("sticker");
                        p.bubble.add_css_class("sticker");
                    }
                    MediaKind::None => {}
                }

                // link preview
                if let Some(l) = &md.link_preview {
                    p.link.set_visible(true);
                    p.link_title.set_label(&l.title);
                    p.link_desc.set_label(&l.description);
                    p.link_domain.set_label(&l.domain);
                    let seed = l.seed;
                    p.link_thumb.set_draw_func(move |_a, cr, w, h| {
                        let (wf, hf) = (w as f64, h as f64);
                        cr.save();
                        paint::round_rect(cr, 0.0, 0.0, wf, hf, 9.0);
                        cr.clip();
                        let c = util::avatar_color(util::color_index(seed));
                        paint::set_source(cr, c, 0.9);
                        cr.rectangle(0.0, 0.0, wf, hf);
                        let _ = cr.fill();
                        let g = gtk::cairo::LinearGradient::new(0.0, hf, wf, 0.0);
                        g.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.2);
                        g.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.22);
                        let _ = cr.set_source(&g);
                        cr.rectangle(0.0, 0.0, wf, hf);
                        let _ = cr.fill();
                        cr.restore();
                        cr.save();
                        cr.translate(wf / 2.0 - 8.0, hf / 2.0 - 8.0);
                        paint::glyph(cr, Glyph::Spark, 16.0, (1.0, 1.0, 1.0), 0.95);
                        cr.restore();
                    });
                }

                // reactions
                if !md.reactions.is_empty() {
                    while let Some(c) = p.reactions.first_child() {
                        p.reactions.remove(&c);
                    }
                    for r in md.reactions.iter().take(4) {
                        let pill = gtk::Label::new(Some(&format!("{} {}", r.emoji, r.count)));
                        pill.add_css_class("bp-reaction");
                        if r.mine {
                            pill.add_css_class("mine");
                        }
                        p.reactions.append(&pill);
                    }
                    p.reactions.set_visible(true);
                }

                // meta
                p.time.set_label(&d.time_label);
                if last_in_group {
                    p.time.set_visible(true);
                }
                if md.is_me && last_in_group {
                    p.ticks.set_visible(true);
                    update_ticks(&p.ticks, md.status);
                    let ticks = p.ticks.clone();
                    let watched = msg.clone();
                    let id = msg.connect_local("status-changed", false, move |_| {
                        update_ticks(&ticks, watched.status());
                        None
                    });
                    *imp.status_handler.borrow_mut() = Some(id);
                }

                if let Some(kind) = d.kind {
                    let _ = kind;
                }
                drop(md);
                *imp.bound.borrow_mut() = Some((item.clone(), msg));
            }
            Some(TimelineKind::Hidden) | None => {}
        }
    }
}

fn message_key(item: &TimelineItem) -> Option<(String, bool, i64)> {
    let d = item.data();
    let message = d.message.as_ref()?;
    let md = message.data();
    Some((md.sender.clone(), md.is_me, md.ts))
}

/// Group consecutive messages from the same sender on the same day. Computed
/// from the model at bind time so incremental timeline diffs never need a
/// metadata rebuild.
fn grouping(model: &gio::ListStore, pos: u32, current: &TimelineItem) -> (bool, bool) {
    let Some((sender, is_me, ts)) = message_key(current) else {
        return (true, true);
    };
    let day = util::day_key(ts);
    let prev = (0..pos).rev().find_map(|p| visible_neighbor(model, p));
    let next = (pos + 1..model.n_items()).find_map(|p| visible_neighbor(model, p));
    let same = |other: &TimelineItem| {
        message_key(other)
            .is_some_and(|(os, oi, ot)| os == sender && oi == is_me && util::day_key(ot) == day)
    };
    let first = prev.as_ref().is_none_or(|p| !same(p));
    let last = next.as_ref().is_none_or(|n| !same(n));
    (first, last)
}

/// The nearest row that participates in grouping; consumed (hidden) rows are
/// skipped so a delivery report between two messages does not break the group.
fn visible_neighbor(model: &gio::ListStore, pos: u32) -> Option<TimelineItem> {
    let item = model
        .item(pos)
        .and_then(|o| o.downcast::<TimelineItem>().ok())?;
    let hidden = item.data().kind == Some(TimelineKind::Hidden);
    if hidden { None } else { Some(item) }
}

fn duration_label(ms: Option<u64>) -> String {
    let total = ms.unwrap_or(0) / 1000;
    format!("{}:{:02}", total / 60, total % 60)
}

/// "Lucia Fischer" → "Lucia"; phone numbers are shown whole.
fn short_name(name: &str) -> String {
    if util::is_phone_like(name) {
        name.to_string()
    } else {
        name.split_whitespace().next().unwrap_or(name).to_string()
    }
}

fn update_ticks(label: &gtk::Label, status: SendStatus) {
    let (text, class) = match status {
        SendStatus::None => ("", ""),
        SendStatus::Sending => ("⋯", "sending"),
        SendStatus::Sent => ("✓", "sent"),
        SendStatus::Delivered => ("✓✓", "delivered"),
        SendStatus::Read => ("✓✓", "read"),
        SendStatus::Failed => ("Retry", "failed"),
    };
    label.set_label(text);
    label.set_css_classes(&["bp-tick", class]);
    label.set_visible(!text.is_empty());
}

impl Default for TimelineRow {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Chat pane
// ---------------------------------------------------------------------------

pub struct ChatPane {
    pub root: gtk::Stack,
    pub composer: Rc<Composer>,
    pub name: gtk::Label,
    pub subtitle: gtk::Label,
    pub avatar: gtk::DrawingArea,
    pub badge: gtk::DrawingArea,
    store: gio::ListStore,
    list: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    typing: gtk::Revealer,
    typing_name: gtk::Label,
    current: RefCell<Option<ChatSummary>>,
    state: std::rc::Weak<AppState>,
    generation: Cell<u64>,
    pub back_btn: gtk::Button,
    live: RefCell<Option<LiveTimeline>>,
    live_events: RefCell<HashMap<String, MessageObject>>,
}

impl ChatPane {
    pub fn new(state: &Rc<AppState>) -> Rc<ChatPane> {
        let composer = Composer::new();

        // ---- header ------------------------------------------------------
        let avatar = paint::chat_avatar(String::new(), 0, true, false, Vec::new(), 36, true);
        let badge = paint::network_badge(Network::Sms, 14, Some(paint::surface()));
        let badge_overlay = gtk::Overlay::new();
        badge_overlay.set_child(Some(&avatar));
        badge_overlay.add_overlay(&badge);
        badge.set_halign(gtk::Align::End);
        badge.set_valign(gtk::Align::End);
        badge_overlay.set_valign(gtk::Align::Center);

        let name = gtk::Label::new(Some(""));
        name.add_css_class("bp-chatname");
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let subtitle = gtk::Label::new(Some(""));
        subtitle.add_css_class("bp-chatsub");
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
        names.set_valign(gtk::Align::Center);
        names.append(&name);
        names.append(&subtitle);

        let back_btn = paint::icon_button(Glyph::ChevronDown, 16, "Back to inbox");
        back_btn.set_visible(false);

        let header_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        header_spacer.set_hexpand(true);

        let info_btn = paint::icon_button(Glyph::Info, 18, "Chat info");
        let search_btn = paint::icon_button(Glyph::Search, 17, "Search in chat  ·  Ctrl+F");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 11);
        header.add_css_class("bp-chathead");
        header.append(&back_btn);
        header.append(&badge_overlay);
        header.append(&names);
        header.append(&header_spacer);
        header.append(&search_btn);
        header.append(&info_btn);

        // ---- timeline ----------------------------------------------------
        let store = gio::ListStore::new::<TimelineItem>();
        let factory = gtk::SignalListItemFactory::new();
        let bind_state = state.clone();
        let bind_store = store.clone();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = TimelineRow::new();
            item.set_child(Some(&row));
        });
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(row) = item.child().and_then(|c| c.downcast::<TimelineRow>().ok()) else {
                return;
            };
            let Some(ti) = item.item().and_then(|o| o.downcast::<TimelineItem>().ok()) else {
                return;
            };
            let (first, last) = grouping(&bind_store, item.position(), &ti);
            row.bind(&ti, &bind_state, first, last);
        });
        factory.connect_unbind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(row) = item.child().and_then(|c| c.downcast::<TimelineRow>().ok()) {
                row.unbind();
            }
        });

        let selection = gtk::NoSelection::new(Some(store.clone()));
        let list = gtk::ListView::new(Some(selection), Some(factory));
        list.add_css_class("bp-timeline");
        list.set_valign(gtk::Align::End);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&list));
        scroller.set_vexpand(true);
        scroller.add_css_class("bp-timeline-scroll");

        // typing indicator
        let typing_name = gtk::Label::new(None);
        typing_name.add_css_class("bp-typing-name");
        let dots = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        dots.set_valign(gtk::Align::Center);
        for (i, cls) in ["d1", "d2", "d3"].iter().enumerate() {
            let dot = gtk::Box::new(gtk::Orientation::Vertical, 0);
            dot.set_width_request(5);
            dot.set_height_request(5);
            dot.add_css_class("bp-typing-dot");
            dot.add_css_class(cls);
            dots.append(&dot);
            let _ = i;
        }
        let typing_bubble = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        typing_bubble.add_css_class("bp-typing");
        typing_bubble.append(&typing_name);
        typing_bubble.append(&dots);
        let typing_holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        typing_holder.set_margin_start(58);
        typing_holder.set_margin_bottom(2);
        typing_holder.set_halign(gtk::Align::Start);
        typing_holder.append(&typing_bubble);
        let typing = gtk::Revealer::new();
        typing.set_transition_type(gtk::RevealerTransitionType::SlideUp);
        typing.set_transition_duration(160);
        typing.set_child(Some(&typing_holder));
        typing.set_reveal_child(false);

        // ---- assemble ----------------------------------------------------
        let chat_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        chat_page.add_css_class("bp-chat");
        chat_page.append(&header);
        chat_page.append(&scroller);
        chat_page.append(&typing);
        chat_page.append(&composer.root);

        // empty state
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 0);
        empty.add_css_class("bp-chat-empty");
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        let halo = gtk::Box::new(gtk::Orientation::Vertical, 0);
        halo.set_halign(gtk::Align::Center);
        halo.add_css_class("bp-halo");
        let spark = paint::icon(Glyph::Spark, 40, (1.0, 1.0, 1.0), 0.95);
        spark.set_halign(gtk::Align::Center);
        spark.set_valign(gtk::Align::Center);
        halo.append(&spark);
        let title = gtk::Label::new(Some("Everything, in one place"));
        title.add_css_class("bp-hero-title");
        let sub = gtk::Label::new(Some(
            "iMessage, SMS, WhatsApp, Signal, Telegram and Discord —\nwithout the Matrix plumbing.",
        ));
        sub.add_css_class("bp-hero-sub");
        sub.set_justify(gtk::Justification::Center);
        let hints = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        hints.set_halign(gtk::Align::Center);
        hints.set_margin_top(18);
        for (k, label) in [
            ("Ctrl K", "Quick switch"),
            ("Ctrl ;", "Archive"),
            ("Ctrl E", "Archive chat"),
        ] {
            let chip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            chip.add_css_class("bp-keyhint");
            let key = gtk::Label::new(Some(k));
            key.add_css_class("bp-key");
            let txt = gtk::Label::new(Some(label));
            txt.add_css_class("bp-keylabel");
            chip.append(&key);
            chip.append(&txt);
            hints.append(&chip);
        }
        empty.append(&halo);
        empty.append(&title);
        empty.append(&sub);
        empty.append(&hints);
        empty.set_margin_top(10);

        let root = gtk::Stack::new();
        root.set_transition_type(gtk::StackTransitionType::Crossfade);
        root.set_transition_duration(120);
        root.set_hexpand(true);
        root.add_named(&empty, Some("empty"));
        root.add_named(&chat_page, Some("chat"));
        root.set_visible_child_name("empty");

        let pane = Rc::new(ChatPane {
            root,
            composer: composer.clone(),
            name,
            subtitle,
            avatar,
            badge,
            store,
            list,
            scroller,
            typing,
            typing_name,
            current: RefCell::new(None),
            state: Rc::downgrade(state),
            generation: Cell::new(0),
            back_btn,
            live: RefCell::new(None),
            live_events: RefCell::new(HashMap::new()),
        });

        pane.wire_composer();
        pane.composer.set_read_only(!state.backend.can_send());
        pane.start_live_pump();
        pane
    }

    /// Poll the open room's timeline diffs on the GTK thread. One timer for the
    /// lifetime of the pane; the feed is swapped when a room is opened.
    fn start_live_pump(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            let Some(pane) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            pane.pump_live();
            glib::ControlFlow::Continue
        });

        // Back-pagination when the timeline is scrolled to the top.
        let weak = Rc::downgrade(self);
        self.scroller
            .vadjustment()
            .connect_value_changed(move |adj| {
                let Some(pane) = weak.upgrade() else {
                    return;
                };
                if adj.value() > 48.0 {
                    return;
                }
                if let Some(feed) = &*pane.live.borrow()
                    && !feed.at_start()
                {
                    feed.paginate(30);
                }
            });
    }

    fn pump_live(self: &Rc<Self>) {
        let mut diffs = Vec::new();
        if let Some(feed) = &*self.live.borrow() {
            loop {
                match feed.rx.try_recv() {
                    Ok(diff) => diffs.push(diff),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                }
            }
        } else {
            return;
        }
        if diffs.is_empty() {
            return;
        }

        let prepended = diffs.iter().any(|d| {
            matches!(
                d,
                TimelineDiff::PushFront(_) | TimelineDiff::Insert { index: 0, .. }
            )
        });
        let adj = self.scroller.vadjustment();
        let anchor = adj.upper() - adj.value();

        let mut scroll_bottom = false;
        for diff in diffs {
            match diff {
                TimelineDiff::Reset(rows) => {
                    self.live_events.borrow_mut().clear();
                    let items: Vec<TimelineItem> =
                        rows.iter().map(|r| self.row_to_item(r)).collect();
                    self.store.splice(0, self.store.n_items(), &items);
                    scroll_bottom = true;
                }
                TimelineDiff::Append(rows) => {
                    let items: Vec<TimelineItem> =
                        rows.iter().map(|r| self.row_to_item(r)).collect();
                    self.store.extend_from_slice(&items);
                    scroll_bottom = true;
                }
                TimelineDiff::PushBack(row) => {
                    self.store.append(&self.row_to_item(&row));
                    scroll_bottom = true;
                }
                TimelineDiff::PushFront(row) => {
                    self.store.insert(0, &self.row_to_item(&row));
                }
                TimelineDiff::Insert { index, value } => {
                    if index <= self.store.n_items() as usize {
                        self.store.insert(index as u32, &self.row_to_item(&value));
                    }
                }
                TimelineDiff::Set { index, value } => {
                    if index < self.store.n_items() as usize {
                        self.store
                            .splice(index as u32, 1, &[self.row_to_item(&value)]);
                    }
                }
                TimelineDiff::Remove { index } => {
                    if index < self.store.n_items() as usize {
                        self.store.remove(index as u32);
                    }
                }
                TimelineDiff::Truncate { length } => {
                    let n = self.store.n_items();
                    if (length as u32) < n {
                        self.store
                            .splice(length as u32, n - length as u32, &[] as &[TimelineItem]);
                    }
                }
                TimelineDiff::Clear => self.store.remove_all(),
                TimelineDiff::PopFront => {
                    if self.store.n_items() > 0 {
                        self.store.remove(0);
                    }
                }
                TimelineDiff::PopBack => {
                    let n = self.store.n_items();
                    if n > 0 {
                        self.store.remove(n - 1);
                    }
                }
                TimelineDiff::Status { event_id, status } => {
                    if let Some(msg) = self.live_events.borrow().get(&event_id) {
                        msg.set_status(status);
                    }
                }
                TimelineDiff::AtStart(_) => {}
            }
        }

        let at_bottom = anchor < 120.0;
        if prepended && !scroll_bottom {
            // Keep the same content under the viewport after a page arrives.
            let adj2 = self.scroller.vadjustment();
            let new_value = (adj2.upper() - adj2.page_size() - anchor).max(0.0);
            adj2.set_value(new_value);
        } else if scroll_bottom && at_bottom {
            self.scroll_bottom();
        }
    }

    fn row_to_item(&self, row: &RowData) -> TimelineItem {
        match row.kind {
            RowKind::Divider => {
                if row.accent {
                    TimelineItem::divider_accent(row.label.clone())
                } else {
                    TimelineItem::divider(row.label.clone())
                }
            }
            RowKind::Notice => TimelineItem::notice(row.label.clone()),
            RowKind::Hidden => TimelineItem::hidden(),
            RowKind::Message => {
                let Some(mut data) = row.message.clone() else {
                    return TimelineItem::hidden();
                };
                let msg = MessageObject::new(data.clone());
                if let Some(event_id) = &data.event_id {
                    self.live_events
                        .borrow_mut()
                        .insert(event_id.clone(), msg.clone());
                }
                let time = if data.edited {
                    format!("{} · edited", util::clock(data.ts))
                } else {
                    util::clock(data.ts)
                };
                let seed = data.sender_seed;
                data.show_sender = data.show_sender && !data.is_me;
                TimelineItem::message(
                    msg,
                    true,
                    true,
                    util::color_index(seed),
                    time,
                    data.show_sender,
                )
            }
        }
    }

    fn wire_composer(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.composer.set_on_send(move |text| {
            if let Some(pane) = weak.upgrade() {
                pane.send(text);
            }
        });
        let weak = Rc::downgrade(self);
        *self.composer.on_typing.borrow_mut() = Some(Box::new(move || {
            if let Some(_pane) = weak.upgrade() {
                // The mock has no outgoing typing notifications; the indicator we
                // show is the *other* party typing, driven by the auto-reply.
            }
        }));
    }

    pub fn open(self: &Rc<Self>, chat: &ChatSummary) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let (
            name,
            network,
            label,
            seed,
            is_dm,
            member_count,
            unread,
            id,
            phone,
            member_names,
            avatar_url,
        ) = {
            let d = chat.data();
            (
                d.name.clone(),
                d.network,
                d.avatar_label.clone(),
                d.avatar_seed,
                d.is_dm,
                d.members,
                d.unread,
                d.id.clone(),
                d.avatar_phone,
                d.member_names.clone(),
                d.avatar_url.clone(),
            )
        };
        self.name.set_label(&name);
        self.subtitle.set_label(&format!(
            "{} · {}",
            network.label(),
            if is_dm {
                "direct message".to_string()
            } else {
                format!("{member_count} people")
            }
        ));
        if let Some(mxc) = &avatar_url {
            state.ensure_avatar(mxc, 36);
        }
        let avatar_key = avatar_url.map(|m| format!("avatar:{m}@72"));
        let textures = state.textures.clone();
        self.avatar.set_draw_func(move |_a, cr, w, h| {
            let s = w.min(h) as f64;
            if let Some(key) = &avatar_key
                && let Some(texture) = textures.borrow_mut().get(key)
            {
                paint::draw_texture_cover(cr, 0.0, 0.0, s, s, texture, s / 2.0);
                return;
            }
            paint::draw_chat_avatar(cr, s, &label, seed, is_dm, phone, &member_names, true);
        });
        self.badge.set_draw_func(move |_a, cr, w, h| {
            paint::draw_network_badge(cr, w.min(h) as f64, network, Some(paint::surface()), false);
        });
        self.composer.set_network(Some(network));
        self.composer.set_read_only(!state.backend.can_send());
        self.composer.clear();
        self.root.set_visible_child_name("chat");

        self.generation.set(self.generation.get() + 1);
        *self.current.borrow_mut() = Some(chat.clone());

        // Opening a room drops the previous live timeline and its subscription.
        *self.live.borrow_mut() = None;
        self.live_events.borrow_mut().clear();

        if let Some(feed) = state.backend.open_timeline(&id, network) {
            self.store.remove_all();
            self.typing.set_reveal_child(false);
            *self.live.borrow_mut() = Some(feed);
            return;
        }

        // Mock path: build the flattened timeline from generated messages.
        let messages = state.backend.messages(&id);
        let items = build_timeline(messages, unread);
        self.store.remove_all();
        self.store.extend_from_slice(&items);

        // open at the bottom; with few unread messages the divider stays in view
        let list = self.list.clone();
        glib::idle_add_local_once(move || {
            let n = list.model().map(|m| m.n_items()).unwrap_or(0);
            if n > 0 {
                list.scroll_to(n - 1, gtk::ListScrollFlags::NONE, None);
            }
        });

        // typing indicator (deterministic per chat): a real participant, never
        // the group title
        if unread > 0 && util::hash64(&id) % 3 == 0 {
            if let Some(who) = state.backend.typing_member(&id) {
                self.show_typing(&short_name(&who));
            } else {
                self.typing.set_reveal_child(false);
            }
        } else {
            self.typing.set_reveal_child(false);
        }
    }

    pub fn clear(&self) {
        *self.live.borrow_mut() = None;
        self.live_events.borrow_mut().clear();
        self.store.remove_all();
        *self.current.borrow_mut() = None;
        self.typing.set_reveal_child(false);
        self.composer.clear();
        self.root.set_visible_child_name("empty");
    }

    pub fn queue_draw(&self) {
        self.list.queue_draw();
        self.avatar.queue_draw();
    }

    fn show_typing(&self, who: &str) {
        self.typing_name.set_label(&format!("{who} is typing"));
        if !self.typing.reveals_child() {
            self.typing.set_reveal_child(true);
            self.scroll_bottom();
        }
    }

    fn send(self: &Rc<Self>, text: String) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        if !state.backend.can_send() {
            return;
        }
        let Some(chat) = self.current.borrow().clone() else {
            return;
        };
        let id = chat.data().id.clone();
        let msg = state.backend.send(&id, &text);
        let item = TimelineItem::message(msg.clone(), true, true, 0, util::clock(msg.ts()), false);
        self.store.append(&item);
        self.scroll_bottom();
        self.composer.clear_reply();

        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        let msg_status = msg.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(550), move || {
            let Some(pane) = weak.upgrade() else {
                return;
            };
            if pane.generation.get() != generation {
                return;
            }
            msg_status.set_status(SendStatus::Delivered);
        });

        // the other side starts typing, then replies
        if let Some(who) = state.backend.typing_after_send(&id) {
            let weak = Rc::downgrade(self);
            let who2 = short_name(&who);
            glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
                if let Some(pane) = weak.upgrade() {
                    if pane.generation.get() == generation {
                        pane.show_typing(&who2);
                    }
                }
            });
            let weak = Rc::downgrade(self);
            let state2 = state.clone();
            let msg_final = msg.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(2800), move || {
                let Some(pane) = weak.upgrade() else {
                    return;
                };
                if pane.generation.get() != generation {
                    return;
                }
                pane.typing.set_reveal_child(false);
                msg_final.set_status(SendStatus::Read);
                let (sender, body) = state2.backend.auto_reply(&id);
                let mut data = MsgData::text(sender, body, util::now_secs(), false);
                data.show_sender = true;
                let reply = MessageObject::new(data);
                let item = TimelineItem::message(
                    reply,
                    false,
                    true,
                    5,
                    util::clock(util::now_secs()),
                    true,
                );
                pane.store.append(&item);
                pane.scroll_bottom();
            });
        }
    }

    fn scroll_bottom(&self) {
        let list = self.list.clone();
        glib::idle_add_local_once(move || {
            let n = list.model().map(|m| m.n_items()).unwrap_or(0);
            if n > 0 {
                list.scroll_to(n - 1, gtk::ListScrollFlags::NONE, None);
            }
        });
    }

    pub fn redraw_badges(&self) {
        if let Some(chat) = self.current.borrow().clone() {
            let network = chat.data().network;
            self.badge.set_draw_func(move |_a, cr, w, h| {
                paint::draw_network_badge(
                    cr,
                    w.min(h) as f64,
                    network,
                    Some(paint::surface()),
                    false,
                );
            });
        }
    }

    pub fn focus_composer(&self) {
        self.composer.focus();
    }

    pub fn list(&self) -> &gtk::ListView {
        &self.list
    }

    pub fn scroller(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }
}

fn build_timeline(messages: Vec<MessageObject>, unread: u32) -> Vec<TimelineItem> {
    let now = util::now_secs();
    let mut items: Vec<TimelineItem> = Vec::new();
    let mut prev_day: Option<i64> = None;
    let mut prev_sender: Option<String> = None;
    let total = messages.len();
    let first_unread_idx = if unread > 0 && (unread as usize) < total {
        Some(total - unread as usize)
    } else {
        None
    };

    for (i, m) in messages.iter().enumerate() {
        let d = m.data();
        let day = util::day_key(d.ts);
        if prev_day != Some(day) {
            items.push(TimelineItem::divider(util::day_label(d.ts, now)));
            prev_day = Some(day);
            prev_sender = None;
        }
        if Some(i) == first_unread_idx {
            items.push(TimelineItem::divider_accent("New messages"));
            prev_sender = None;
        }
        if d.sender == "System" {
            let duplicate = matches!(
                items.last().map(|it| (it.data().kind, it.data().label.clone())),
                Some((Some(TimelineKind::Notice), ref label)) if *label == d.body
            );
            if !duplicate {
                items.push(TimelineItem::notice(d.body.clone()));
            }
            prev_sender = None;
            continue;
        }
        let first = prev_sender.as_deref() != Some(d.sender.as_str());
        let last = match messages.get(i + 1) {
            Some(n) => {
                let nd = n.data();
                nd.sender != d.sender || util::day_key(nd.ts) != day || nd.is_me != d.is_me
            }
            None => true,
        };
        items.push(TimelineItem::message(
            m.clone(),
            first,
            last,
            util::color_index(d.sender_seed),
            util::clock(d.ts),
            d.show_sender,
        ));
        prev_sender = Some(d.sender.clone());
    }
    items
}

// Keep gdk imported for the context-menu gesture wiring that follows in a later pass.
#[allow(dead_code)]
fn _keep(_: gdk::ModifierType, _: gio::ListStore) {}
