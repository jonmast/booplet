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
use crate::ui::info::ChatInfoPanel;
use crate::ui::{blur, viewer, voice};
use crate::util;

// ---------------------------------------------------------------------------
// Timeline row
// ---------------------------------------------------------------------------

mod row_imp {
    use super::*;

    pub struct Parts {
        pub divider: gtk::Label,
        /// Relocated "New messages" divider drawn above a message row when the
        /// user's local read position has moved past the server's read marker.
        pub unread: gtk::Label,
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
        pub voice_play: gtk::DrawingArea,
        pub voice_wave: gtk::DrawingArea,
        pub voice_len: gtk::Label,
        pub file: gtk::Box,
        pub file_name: gtk::Label,
        pub link: gtk::Box,
        pub link_thumb: gtk::DrawingArea,
        pub link_title: gtk::Label,
        pub link_desc: gtk::Label,
        pub link_domain: gtk::Label,
        pub reactions: gtk::FlowBox,
        pub overflow: gtk::Label,
        pub meta: gtk::Box,
        pub time: gtk::Label,
        pub ticks: gtk::DrawingArea,
        pub retry: gtk::Button,
        pub hover: gtk::Box,
        pub hover_react: gtk::Button,
        pub hover_reply: gtk::Button,
        pub hover_more: gtk::Button,
    }

    #[derive(Default)]
    pub struct TimelineRow {
        pub parts: OnceCell<Parts>,
        pub bound: RefCell<Option<(TimelineItem, MessageObject)>>,
        /// The row's model item, for every kind (dividers included, which never
        /// populate `bound`). Used to re-apply unread-divider state in place.
        pub item: RefCell<Option<TimelineItem>>,
        pub status_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub gallery: RefCell<Vec<GalleryItem>>,
        pub state: RefCell<Option<std::rc::Weak<AppState>>>,
        pub voice_wave_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub voice_wave_ctrl: RefCell<Option<gtk::GestureDrag>>,
        pub voice_play_ctrl: RefCell<Option<gtk::GestureClick>>,
        pub voice_listener: Cell<Option<u64>>,
        /// Store position of the bound item (for selection/highlight helpers).
        pub index: Cell<u32>,
        /// Re-runs `bind()` with fresh grouping/gallery arguments after a local
        /// mutation (reaction toggle, edit, delete).
        pub rebind: RefCell<Option<Rc<dyn Fn()>>>,
        /// Grouping flags the current bind used, so `rebind` matches it.
        pub first: Cell<bool>,
        pub last: Cell<bool>,
        pub collapse: Cell<bool>,
        /// Link handler installed on the body label (one at a time).
        pub link_handler: RefCell<Option<glib::SignalHandlerId>>,
        /// Click handler on the reply quote (one at a time).
        pub reply_handler: RefCell<Option<glib::SignalHandlerId>>,
        /// Retry handler installed on the tick label (one at a time).
        pub retry_handler: RefCell<Option<glib::SignalHandlerId>>,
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
            obj.set_orientation(gtk::Orientation::Vertical);
            obj.add_css_class("bp-trow");
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
            row.add_css_class("bp-trow-inner");
            row.set_margin_start(16);
            row.set_margin_end(16);

            let divider = gtk::Label::new(None);
            divider.add_css_class("bp-daylabel");
            divider.set_hexpand(true);
            divider.set_halign(gtk::Align::Center);
            divider.set_visible(false);

            let unread = gtk::Label::new(Some("New messages"));
            unread.add_css_class("bp-daylabel");
            unread.add_css_class("accent");
            unread.set_hexpand(true);
            unread.set_halign(gtk::Align::Center);
            unread.set_visible(false);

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
            sender.set_ellipsize(gtk::pango::EllipsizeMode::End);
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
            play.set_cursor_from_name(Some("pointer"));
            let wave_area = gtk::DrawingArea::new();
            wave_area.set_content_width(132);
            wave_area.set_content_height(22);
            wave_area.set_cursor_from_name(Some("pointer"));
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
            voice_len.set_tooltip_text(Some("Voice message"));
            voice.append(&play);
            voice.append(&wave_area);
            voice.append(&voice_len);
            voice.set_visible(false);

            // image / gallery click → full viewer
            let media_click = gtk::GestureClick::new();
            let weak_obj = obj.downgrade();
            media_click.connect_released(move |gesture, _, x, y| {
                let Some(obj) = weak_obj.upgrade() else {
                    return;
                };
                let imp = obj.imp();
                let items = imp.gallery.borrow().clone();
                let state = imp.state.borrow().as_ref().and_then(|w| w.upgrade());
                let Some(state) = state else {
                    return;
                };
                if items.is_empty() {
                    return;
                }
                let (w, h) = gesture
                    .widget()
                    .map(|w| (w.width() as f64, w.height() as f64))
                    .unwrap_or((238.0, 134.0));
                let cols = if items.len() <= 2 {
                    items.len().max(1)
                } else {
                    2
                };
                let rows = items.len().div_ceil(cols).max(1);
                let col = ((x / (w / cols as f64)) as usize).min(cols - 1);
                let row = ((y / (h / rows as f64)) as usize).min(rows - 1);
                let index = (row * cols + col).min(items.len() - 1);
                viewer::open(&state, items, index);
            });
            media.add_controller(media_click);
            media.set_cursor_from_name(Some("pointer"));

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

            let reactions = gtk::FlowBox::new();
            reactions.add_css_class("bp-reactions");
            reactions.set_selection_mode(gtk::SelectionMode::None);
            reactions.set_max_children_per_line(6);
            reactions.set_column_spacing(4);
            reactions.set_row_spacing(4);
            reactions.set_halign(gtk::Align::Start);
            reactions.set_valign(gtk::Align::Start);
            reactions.set_visible(false);

            // "+N" overflow chip: opens a popover with every reaction. A label
            // with a click gesture (like the pills) is used instead of a
            // GtkButton: buttons inside a ListView row do not receive the
            // press here, while label gestures do.
            let overflow = gtk::Label::new(None);
            overflow.add_css_class("bp-reaction");
            overflow.add_css_class("bp-reaction-more");
            overflow.set_visible(false);
            overflow.set_halign(gtk::Align::Start);
            overflow.set_valign(gtk::Align::Center);
            overflow.set_cursor_from_name(Some("pointer"));

            let bubble = gtk::Box::new(gtk::Orientation::Vertical, 5);
            bubble.add_css_class("bp-bubble");
            bubble.append(&reply);
            bubble.append(&body);
            bubble.append(&media);
            bubble.append(&voice);
            bubble.append(&file);
            bubble.append(&link);
            bubble.append(&reactions);
            bubble.append(&overflow);

            let time = gtk::Label::new(None);
            time.add_css_class("bp-msgtime");
            // Delivery state is drawn (not glyph text): a check pair stays
            // legible at 10 px and read/delivered/sent are visually distinct.
            let ticks = gtk::DrawingArea::new();
            ticks.add_css_class("bp-ticks");
            ticks.set_content_width(20);
            ticks.set_content_height(11);
            ticks.set_valign(gtk::Align::Center);
            ticks.set_visible(false);
            let retry = gtk::Button::with_label("Retry");
            retry.add_css_class("bp-tick");
            retry.add_css_class("bp-retry");
            retry.add_css_class("failed");
            retry.set_visible(false);
            retry.set_has_frame(false);
            retry.set_cursor_from_name(Some("pointer"));
            retry.set_tooltip_text(Some("Send failed — click to retry"));
            let meta = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            meta.add_css_class("bp-msgmeta");
            meta.set_halign(gtk::Align::End);
            meta.append(&time);
            meta.append(&retry);
            meta.append(&ticks);
            bubble.append(&meta);

            let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
            content.append(&sender);
            content.append(&bubble);

            let msg = gtk::Box::new(gtk::Orientation::Horizontal, 9);
            msg.append(&avatar_slot);
            msg.append(&content);

            // Hover action bar (react · reply · more). It floats over the row,
            // so showing it never changes row height or shifts the timeline.
            let (hover, hover_react, hover_reply, hover_more) = build_hover_bar(&*obj);
            hover.set_halign(gtk::Align::End);
            hover.set_valign(gtk::Align::Start);
            hover.set_margin_top(1);
            hover.set_margin_end(18);
            hover.set_visible(false);

            gtk::prelude::BoxExt::append(&row, &divider);
            gtk::prelude::BoxExt::append(&row, &notice);
            gtk::prelude::BoxExt::append(&row, &msg);
            // GtkOverlay is final, so the row stays a Box and wraps its content
            // in an inner overlay. The action bar floats above the bubble
            // without changing the row's height.
            let overlay = gtk::Overlay::new();
            overlay.set_child(Some(&row));
            overlay.add_overlay(&hover);
            overlay.set_hexpand(true);
            gtk::prelude::BoxExt::append(&*obj, &unread);
            gtk::prelude::BoxExt::append(&*obj, &overlay);

            // Right-click and long-press open the full context menu.
            {
                let weak = obj.downgrade();
                let click = gtk::GestureClick::new();
                click.set_button(3);
                click.connect_pressed(move |_, _, x, y| {
                    if let Some(obj) = weak.upgrade() {
                        open_context_menu(&obj, x, y);
                    }
                });
                obj.add_controller(click);
            }
            {
                let weak = obj.downgrade();
                let long = gtk::GestureLongPress::new();
                long.connect_pressed(move |_, x, y| {
                    if let Some(obj) = weak.upgrade() {
                        open_context_menu(&obj, x, y);
                    }
                });
                obj.add_controller(long);
            }
            // Hover reveal. `enter` is not emitted for rows inside a
            // `GtkListView` on this GTK build, so reveal on motion and hide on
            // leave. The pane keeps only one row's bar visible at a time.
            {
                let weak = obj.downgrade();
                let motion = gtk::EventControllerMotion::new();
                motion.connect_motion(move |_, _, _| {
                    if let Some(obj) = weak.upgrade() {}
                    if let Some(obj) = weak.upgrade()
                        && let Some(pane) = pane_for(&obj)
                    {
                        let index = obj.imp().index.get();
                        let actionable = obj
                            .imp()
                            .bound
                            .borrow()
                            .as_ref()
                            .is_some_and(|(_, m)| !m.data().deleted);
                        pane.refresh_hover(actionable.then_some(index));
                    }
                });
                let weak = obj.downgrade();
                motion.connect_leave(move |_| {
                    if let Some(obj) = weak.upgrade()
                        && let Some(pane) = pane_for(&obj)
                    {
                        // Leaving a row clears the bar; the next row's motion
                        // reveals its own (GTK emits leave before motion).
                        pane.refresh_hover(None);
                    }
                });
                obj.add_controller(motion);
            }
            // Reply quote → jump to the original.
            {
                let weak = obj.downgrade();
                let click = gtk::GestureClick::new();
                click.connect_released(move |_, _, _, _| {
                    let Some(row) = weak.upgrade() else {
                        return;
                    };
                    let Some((msg, _)) = row_message(&row) else {
                        return;
                    };
                    let Some(target) = msg.data().reply_to.clone() else {
                        return;
                    };
                    if let Some(pane) = pane_for(&row) {
                        pane.jump_to_reply(&target);
                    }
                });
                reply.add_controller(click);
            }
            // Link preview card opens its URL.
            {
                let weak = obj.downgrade();
                let click = gtk::GestureClick::new();
                click.connect_released(move |_, _, _, _| {
                    let Some(row) = weak.upgrade() else {
                        return;
                    };
                    let Some((msg, _)) = row_message(&row) else {
                        return;
                    };
                    let md = msg.data().clone();
                    if let Some(url) = message_url(&md) {
                        open_uri(&row, &url);
                    }
                });
                link.add_controller(click);
            }

            let _ = self.parts.set(Parts {
                divider,
                unread,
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
                voice_play: play,
                voice_wave: wave_area,
                voice_len,
                file,
                file_name,
                link,
                link_thumb,
                link_title,
                link_desc,
                link_domain,
                reactions,
                overflow,
                meta,
                time,
                ticks,
                retry,
                hover,
                hover_react,
                hover_reply,
                hover_more,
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

/// Where the unread "New messages" divider belongs for one timeline row.
#[derive(Clone, Copy, Default)]
struct UnreadMarks {
    /// Draw the server read-marker divider on this row.
    marker: bool,
    /// Draw the relocated divider above this row.
    here: bool,
}

/// Placement of the unread divider over a row list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct UnreadLayout {
    /// Show the server's read-marker divider (only when a visible row follows).
    server_marker: bool,
    /// Show a divider above this row instead of the server position.
    moved_to: Option<u32>,
}

/// Stable identity of the row the user has locally read. Stored by value (not
/// by widget pointer) so it survives mock pagination and live row replacements.
#[derive(Clone, PartialEq, Eq)]
enum ReadFloor {
    Message { id: u64, ts: i64 },
    Notice { label: String },
}

fn read_floor_of(item: &TimelineItem) -> Option<ReadFloor> {
    let d = item.data();
    match d.kind? {
        TimelineKind::Message => {
            let m = d.message.as_ref()?.data();
            Some(ReadFloor::Message { id: m.id, ts: m.ts })
        }
        TimelineKind::Notice => Some(ReadFloor::Notice {
            label: d.label.clone(),
        }),
        _ => None,
    }
}

fn read_floor_matches(floor: &ReadFloor, item: &TimelineItem) -> bool {
    let d = item.data();
    match (floor, d.kind) {
        (ReadFloor::Message { id, ts }, Some(TimelineKind::Message)) => {
            d.message.as_ref().is_some_and(|m| {
                let m = m.data();
                m.id == *id && m.ts == *ts
            })
        }
        (ReadFloor::Notice { label }, Some(TimelineKind::Notice)) => {
            d.label.as_str() == label.as_str()
        }
        _ => false,
    }
}

/// Decide where the unread divider goes.
///
/// With no local read position the server marker is authoritative, but only
/// when a visible row follows it: matrix-sdk can place the marker in front of a
/// trailing hidden Beeper delivery report, which used to leave "New messages"
/// stranded at the very bottom. Once the user has read locally (`floor`), the
/// stale server marker is dropped and the divider follows the first unread row.
fn unread_layout(
    len: u32,
    marker: Option<u32>,
    floor: Option<u32>,
    content: impl Fn(u32) -> bool,
) -> UnreadLayout {
    let first_after = |start: u32| ((start + 1)..len).find(|i| content(*i));
    match floor {
        None => UnreadLayout {
            server_marker: marker.is_some_and(|m| first_after(m).is_some()),
            moved_to: None,
        },
        Some(f) => UnreadLayout {
            server_marker: false,
            moved_to: first_after(f),
        },
    }
}

impl TimelineRow {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn parts(&self) -> &row_imp::Parts {
        self.imp().parts.get().expect("timeline parts")
    }

    /// Re-run `bind` with fresh grouping after a local mutation.
    pub fn rebind(&self) {
        if let Some(f) = self.imp().rebind.borrow().clone() {
            f();
        }
    }

    /// Update only the unread-divider state, without rebinding the whole row
    /// (used when the local read floor moves on a scroll).
    fn apply_unread(&self, marks: UnreadMarks) {
        let Some(item) = self.imp().item.borrow().clone() else {
            return;
        };
        let d = item.data();
        match d.kind {
            Some(TimelineKind::Divider) if d.accent => self.set_visible(marks.marker),
            Some(TimelineKind::Message | TimelineKind::Notice) => {
                self.parts().unread.set_visible(marks.here);
            }
            _ => {}
        }
    }

    /// Re-apply the keyboard-selection highlight after a (re)bind.
    pub fn restore_selection(&self) {
        let selected = pane_for(self).and_then(|p| p.selected_index());
        if selected == Some(self.imp().index.get()) {
            self.add_css_class("selected");
        } else {
            self.remove_css_class("selected");
        }
    }

    pub fn bound_message(&self) -> Option<MessageObject> {
        self.imp().bound.borrow().as_ref().map(|(_, m)| m.clone())
    }

    pub fn unbind(&self) {
        let imp = self.imp();
        if let Some(id) = imp.link_handler.borrow_mut().take() {
            self.parts().body.disconnect(id);
        }
        if let Some(id) = imp.reply_handler.borrow_mut().take() {
            self.parts().reply.disconnect(id);
        }
        if let Some(id) = imp.retry_handler.borrow_mut().take() {
            self.parts().retry.disconnect(id);
        }
        if let Some(id) = imp.status_handler.borrow_mut().take() {
            if let Some((_, m)) = &*imp.bound.borrow() {
                m.disconnect(id);
            }
        }
        if let Some(id) = imp.voice_wave_handler.borrow_mut().take() {
            self.parts().voice_wave.disconnect(id);
        }
        if let Some(controller) = imp.voice_wave_ctrl.borrow_mut().take() {
            self.parts().voice_wave.remove_controller(&controller);
        }
        if let Some(controller) = imp.voice_play_ctrl.borrow_mut().take() {
            self.parts().voice_play.remove_controller(&controller);
        }
        if let Some(id) = imp.voice_listener.take() {
            // The player lives in AppState; rows unsubscribe when recycled.
            if let Some(state) = imp.state.borrow().as_ref().and_then(|w| w.upgrade()) {
                state.voice.unlisten(id);
            }
        }
        imp.gallery.borrow_mut().clear();
        *imp.state.borrow_mut() = None;
        *imp.bound.borrow_mut() = None;
        *imp.item.borrow_mut() = None;
    }

    pub fn bind(
        &self,
        item: &TimelineItem,
        state: &Rc<AppState>,
        first_in_group: bool,
        last_in_group: bool,
        gallery: Vec<GalleryItem>,
        collapse: bool,
        unread: UnreadMarks,
    ) {
        let p = self.parts();
        let d = item.data();
        let imp = self.imp();
        self.unbind();
        *imp.item.borrow_mut() = Some(item.clone());
        self.set_visible(!collapse);

        // Narrow side windows get narrower bubbles, media and margins. Sizing
        // is derived from the timeline viewport (logical pixels) so a 360 px
        // pane never clips — window.width() can be physical at fractional scale.
        let compact = state.compact_mode.get();
        let window_w = state
            .chat
            .borrow()
            .as_ref()
            .map(|pane| pane.scroller().width())
            .filter(|w| *w > 0)
            .unwrap_or(360)
            .max(300);
        self.set_margin_start(if compact { 12 } else { 16 });
        self.set_margin_end(if compact { 12 } else { 16 });
        let (media_w, single_h, gallery_h) = if compact {
            let w = (window_w - 110).clamp(176, 430);
            (w, (w as f64 * 0.56) as i32, (w as f64 * 0.72) as i32)
        } else {
            (238, 134, 238)
        };
        let body_chars = if compact {
            (((window_w - 112) as f32 / 6.6) as i32).clamp(20, 56)
        } else if d.message.as_ref().is_some_and(|m| m.data().is_me) {
            48
        } else {
            56
        };

        // reset
        p.divider.set_visible(false);
        p.unread.set_visible(false);
        p.notice.set_visible(false);
        p.msg.set_visible(false);
        p.media.set_visible(false);
        p.voice.set_visible(false);
        p.file.set_visible(false);
        p.link.set_visible(false);
        p.reactions.set_visible(false);
        p.overflow.set_visible(false);
        p.reply.set_visible(false);
        p.ticks.set_visible(false);
        p.retry.set_visible(false);
        p.time.set_visible(false);
        p.sender.set_visible(false);
        p.avatar_slot.set_visible(false);
        p.hover.set_visible(false);
        self.set_halign(gtk::Align::Fill);
        self.remove_css_class("own");
        self.remove_css_class("deleted-message");
        p.bubble.remove_css_class("own");
        p.bubble.remove_css_class("tail");
        p.bubble.remove_css_class("cont");
        p.bubble.remove_css_class("notice");
        p.bubble.remove_css_class("deleted");
        self.set_tooltip_text(None);
        p.body.remove_css_class("own");
        p.body.remove_css_class("sticker");
        p.body.remove_css_class("utd");
        p.body.remove_css_class("deleted");
        p.body.set_cursor_from_name(None);
        p.bubble.remove_css_class("sticker");
        p.divider.remove_css_class("accent");
        p.reply.set_cursor_from_name(None);
        p.reply.set_tooltip_text(None);
        p.link.set_cursor_from_name(None);
        p.link.set_tooltip_text(None);

        if d.kind == Some(TimelineKind::Hidden) || collapse {
            // The source timeline item is consumed by the mapper (e.g. a Beeper
            // delivery report), or this row is part of a gallery drawn by the
            // first media row.
            self.set_visible(false);
            return;
        }
        *imp.gallery.borrow_mut() = gallery.clone();
        *imp.state.borrow_mut() = Some(Rc::downgrade(state));

        match d.kind {
            Some(TimelineKind::Divider) => {
                // The server's read marker is only meaningful when a visible
                // row follows it. Beeper rooms often end with hidden
                // `com.beeper.message_send_status` events, which the marker can
                // sit in front of, leaving "New messages" stranded at the very
                // bottom with nothing below it.
                if d.accent && !unread.marker {
                    self.set_visible(false);
                    return;
                }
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
                p.unread.set_visible(unread.here);
                self.set_margin_top(6);
                self.set_margin_bottom(6);
            }
            Some(TimelineKind::Message) => {
                let Some(msg) = d.message.clone() else {
                    return;
                };
                let md = msg.data().clone();
                p.msg.set_visible(true);
                p.unread.set_visible(unread.here);
                self.set_margin_top(if first_in_group { 9 } else { 2 });
                self.set_margin_bottom(0);

                // Deleted messages keep their slot but lose their content.
                if md.deleted {
                    p.body.set_label("Message deleted");
                    p.body.set_visible(true);
                    p.body.set_max_width_chars(body_chars);
                    p.body.add_css_class("deleted");
                    p.bubble.add_css_class("deleted");
                    self.add_css_class("deleted-message");
                    p.time.set_label(&d.time_label);
                    p.time.set_visible(last_in_group);
                    p.hover.set_visible(false);
                    *imp.bound.borrow_mut() = Some((item.clone(), msg));
                    return;
                }

                let (markup, has_links) = linkify(&md.body, md.is_me);
                p.body.set_markup(&markup);
                p.body.set_visible(!md.body.is_empty());
                p.body.set_max_width_chars(body_chars);
                if has_links {
                    p.body.set_cursor_from_name(Some("pointer"));
                }
                if md.utd {
                    p.body.add_css_class("utd");
                } else if has_links {
                    let body_label = p.body.clone();
                    let id = p.body.connect_activate_link(move |_, uri| {
                        open_uri(&body_label, uri);
                        glib::Propagation::Stop
                    });
                    *imp.link_handler.borrow_mut() = Some(id);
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
                        p.sender.set_tooltip_text(Some(&md.sender));
                        p.sender.set_max_width_chars(if compact { 24 } else { 40 });
                        let color =
                            paint::hex(util::sender_color(util::color_index(md.sender_seed)));
                        // a darker/lighter variant reads better on bubble surfaces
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

                // reply quote → jump to (and flash) the original message
                if let Some(r) = &md.reply_to {
                    p.reply_sender.set_label(&r.sender);
                    p.reply_excerpt.set_label(&r.excerpt);
                    p.reply.set_visible(true);
                    p.reply.set_cursor_from_name(Some("pointer"));
                    p.reply
                        .set_tooltip_text(Some("Jump to the original message"));
                }

                // media (single image/video or a grid gallery)
                match md.media {
                    MediaKind::Image | MediaKind::Video => {
                        p.media.set_visible(true);
                        let items = if gallery.is_empty() {
                            md.gallery_item().into_iter().collect::<Vec<_>>()
                        } else {
                            gallery.clone()
                        };
                        let n = items.len().max(1);
                        let cols = if n <= 2 { n } else { 2 };
                        let rows = n.div_ceil(cols);
                        p.media.set_content_width(media_w);
                        p.media
                            .set_content_height(if rows > 1 { gallery_h } else { single_h });
                        let mut keys = Vec::new();
                        let mut placeholders = Vec::new();
                        for item in &items {
                            if let Some(id) = &item.media_id {
                                state.ensure_media(id, 238);
                                keys.push(Some(format!("media:{id}@476")));
                            } else {
                                keys.push(None);
                            }
                            placeholders.push(
                                item.blurhash
                                    .as_deref()
                                    .and_then(|h| blur::decode(h, 36, 27))
                                    .map(Rc::new),
                            );
                        }
                        let textures = state.media_textures.clone();
                        p.media.set_draw_func(move |_a, cr, w, h| {
                            let (wf, hf) = (w as f64, h as f64);
                            let gap = if n > 1 { 3.0 } else { 0.0 };
                            let cw = (wf - gap * (cols - 1) as f64) / cols as f64;
                            let ch = (hf - gap * (rows - 1) as f64) / rows as f64;
                            for (i, item) in items.iter().enumerate() {
                                let col = i % cols;
                                let row = i / cols;
                                let x = col as f64 * (cw + gap);
                                let y = row as f64 * (ch + gap);
                                cr.save();
                                paint::round_rect(cr, x, y, cw, ch, if n > 1 { 8.0 } else { 12.0 });
                                cr.clip();
                                let mut drawn = false;
                                if let Some(key) = &keys[i]
                                    && let Some(texture) = textures.borrow_mut().get(key)
                                {
                                    paint::draw_texture_cover(cr, x, y, cw, ch, texture, 8.0);
                                    drawn = true;
                                }
                                if !drawn {
                                    if let Some(p) = &placeholders[i] {
                                        blur::draw_cover(cr, x, y, cw, ch, 8.0, p);
                                    } else {
                                        let c = util::avatar_color(util::color_index(item.seed));
                                        paint::set_source(cr, c, 0.55);
                                        cr.rectangle(x, y, cw, ch);
                                        let _ = cr.fill();
                                        let g =
                                            gtk::cairo::LinearGradient::new(x, y, x + cw, y + ch);
                                        g.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.16);
                                        g.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.12);
                                        let _ = cr.set_source(&g);
                                        cr.rectangle(x, y, cw, ch);
                                        let _ = cr.fill();
                                    }
                                }
                                cr.restore();
                                if item.video || (!drawn && n == 1) {
                                    let gsz = if item.video { 34.0 } else { 28.0 };
                                    cr.save();
                                    cr.translate(x + (cw - gsz) / 2.0, y + (ch - gsz) / 2.0);
                                    paint::glyph(
                                        cr,
                                        if item.video {
                                            Glyph::Play
                                        } else {
                                            Glyph::Photo
                                        },
                                        gsz,
                                        (1.0, 1.0, 1.0),
                                        0.92,
                                    );
                                    cr.restore();
                                }
                            }
                        });
                    }
                    MediaKind::Voice => {
                        p.voice.set_visible(true);
                        p.voice_wave
                            .set_content_width(if compact { 104 } else { 132 });
                        p.voice_len.set_label(&duration_label(md.media_duration_ms));
                        if let Some(media_id) = md.media_id.clone() {
                            let duration = md.media_duration_ms;
                            let total = duration_label(duration);
                            let key = media_id.clone();
                            let player = state.voice.clone();
                            let wave = p.voice_wave.clone();
                            let play = p.voice_play.clone();
                            let len = p.voice_len.clone();
                            let progress = Rc::new(Cell::new(0.0f64));
                            let elapsed = Rc::new(Cell::new(0u64));
                            let wave_key = key.clone();
                            let progress_draw = progress.clone();
                            let own = md.is_me;
                            wave.set_draw_func(move |_a, cr, w, h| {
                                let n = 26;
                                let p = progress_draw.get();
                                for i in 0..n {
                                    let x = i as f64 * (w as f64 / n as f64);
                                    let amp = ((i * 37 + (wave_key.len() * 11)) % 11) as f64 / 11.0;
                                    let bh = 3.0 + amp * (h as f64 - 6.0);
                                    let frac = i as f64 / n as f64;
                                    if frac <= p {
                                        if own {
                                            paint::set_source(cr, (1.0, 1.0, 1.0), 0.98);
                                        } else {
                                            paint::set_source(cr, paint::accent(), 0.95);
                                        }
                                    } else if own {
                                        paint::set_source(cr, (1.0, 1.0, 1.0), 0.38);
                                    } else {
                                        paint::set_source(cr, paint::ink(), 0.38);
                                    }
                                    cr.rectangle(x, (h as f64 - bh) / 2.0, 2.0, bh);
                                    let _ = cr.fill();
                                }
                            });
                            // progress callback
                            let progress_cb = progress.clone();
                            let elapsed_cb = elapsed.clone();
                            let wave_cb = wave.clone();
                            let play_cb = play.clone();
                            let len_cb = len.clone();
                            let total_cb = total.clone();
                            let key_cb = key.clone();
                            let player_cb = player.clone();
                            let callback: Rc<dyn Fn(voice::Playback)> =
                                Rc::new(move |pb: voice::Playback| {
                                    let active = player_cb.key().as_deref() == Some(&key_cb);
                                    if active {
                                        progress_cb.set(pb.position as f64);
                                    } else {
                                        progress_cb.set(0.0);
                                    }
                                    elapsed_cb.set(pb.elapsed_ms);
                                    wave_cb.queue_draw();
                                    let playing = active && pb.playing;
                                    let key_c = key_cb.clone();
                                    play_cb.set_draw_func(move |_a, cr, w, h| {
                                        let s = w.min(h) as f64;
                                        paint::glyph(
                                            cr,
                                            if playing { Glyph::Pause } else { Glyph::Play },
                                            s,
                                            if own { (1.0, 1.0, 1.0) } else { paint::ink() },
                                            1.0,
                                        );
                                        let _ = key_c;
                                    });
                                    play_cb.queue_draw();
                                    let label = if active && pb.elapsed_ms > 0 {
                                        format!(
                                            "{} / {}",
                                            duration_label(Some(pb.elapsed_ms)),
                                            total_cb
                                        )
                                    } else {
                                        total_cb.clone()
                                    };
                                    len_cb.set_label(&label);
                                });
                            // Subscribe to the process-wide player so the row
                            // reflects playback that started before it was
                            // bound (and progress for every tick after).
                            if let Some(old) = imp.voice_listener.take() {
                                player.unlisten(old);
                            }
                            let listener = player.listen(&key, callback.clone());
                            imp.voice_listener.set(Some(listener));
                            if let Some((fraction, elapsed_ms)) = player.progress(&key) {
                                callback(voice::Playback {
                                    playing: player.is_playing(&key),
                                    position: fraction,
                                    elapsed_ms,
                                });
                            }
                            {
                                if let Some(old) = imp.voice_play_ctrl.borrow_mut().take() {
                                    play.remove_controller(&old);
                                }
                                let callback = callback.clone();
                                let media_id = media_id.clone();
                                let player = player.clone();
                                let state2 = state.clone();
                                let click = gtk::GestureClick::new();
                                click.connect_released(move |_, _, _, _| {
                                    if let Some(path) = state2.media_file(&media_id) {
                                        player.toggle(
                                            media_id.clone(),
                                            path,
                                            duration,
                                            callback.clone(),
                                        );
                                    } else {
                                        state2.flash_toast("Loading voice message…");
                                        voice::play_when_ready(
                                            &state2,
                                            &media_id,
                                            duration,
                                            callback.clone(),
                                        );
                                    }
                                });
                                play.add_controller(click.clone());
                                *imp.voice_play_ctrl.borrow_mut() = Some(click);
                            }
                            {
                                if let Some(old) = imp.voice_wave_ctrl.borrow_mut().take() {
                                    p.voice_wave.remove_controller(&old);
                                }
                                let player = player.clone();
                                let wave2 = p.voice_wave.clone();
                                let drag = gtk::GestureDrag::new();
                                drag.connect_drag_update(move |_, x, _| {
                                    let w = wave2.width().max(1) as f64;
                                    player.seek((x / w) as f32);
                                });
                                p.voice_wave.add_controller(drag.clone());
                                *imp.voice_wave_ctrl.borrow_mut() = Some(drag);
                            }
                        }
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
                    p.link_thumb.set_visible(l.has_image);
                    p.link_thumb
                        .set_content_width(if compact { 40 } else { 48 });
                    p.link_thumb
                        .set_content_height(if compact { 40 } else { 48 });
                    p.link_title.set_label(&l.title);
                    p.link_desc.set_label(&l.description);
                    p.link_domain.set_label(&l.domain);
                    p.link.set_cursor_from_name(Some("pointer"));
                    let url = message_url(&md).unwrap_or_else(|| format!("https://{}", l.domain));
                    p.link.set_tooltip_text(Some(&format!("Open {url}")));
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

                // reactions: up to four pills plus a "+N" overflow button
                if !md.reactions.is_empty() {
                    while let Some(c) = p.reactions.first_child() {
                        p.reactions.remove(&c);
                    }
                    let pane = pane_for(self);
                    for r in md.reactions.iter().take(4) {
                        let pill = gtk::Label::new(Some(&format!("{} {}", r.emoji, r.count)));
                        pill.add_css_class("bp-reaction");
                        if r.mine {
                            pill.add_css_class("mine");
                        }
                        pill.set_cursor_from_name(Some("pointer"));
                        pill.set_tooltip_text(Some(if r.mine {
                            "You reacted — click to remove"
                        } else {
                            "Click to react"
                        }));
                        if let Some(pane) = pane.clone() {
                            let this = self.downgrade();
                            let msg2 = msg.clone();
                            let emoji = r.emoji.clone();
                            let click = gtk::GestureClick::new();
                            click.connect_released(move |_, _, _, _| {
                                let Some(row) = this.upgrade() else {
                                    return;
                                };
                                if !pane.actions_enabled() {
                                    pane.flash_read_only();
                                    return;
                                }
                                pane.toggle_reaction(&msg2, &emoji);
                                let _ = &row;
                            });
                            pill.add_controller(click);
                        }
                        p.reactions.insert(&pill, -1);
                    }
                    p.reactions.set_visible(true);
                    if md.reactions.len() > 4 {
                        let hidden: u32 = md.reactions.iter().skip(4).map(|r| r.count).sum();
                        p.overflow.set_label(&format!("+{hidden}"));
                        p.overflow.set_visible(true);
                        if let Some(pane) = pane.clone() {
                            let this = self.downgrade();
                            let msg2 = msg.clone();
                            let weak_label = p.overflow.downgrade();
                            let click = gtk::GestureClick::new();
                            click.connect_released(move |_, _, _, _| {
                                let Some(row) = this.upgrade() else {
                                    return;
                                };
                                let Some(label) = weak_label.upgrade() else {
                                    return;
                                };
                                reaction_list_popover(
                                    label.upcast_ref::<gtk::Widget>(),
                                    &row,
                                    &pane,
                                    &msg2,
                                );
                            });
                            p.overflow.add_controller(click);
                        }
                    }
                }

                // meta (recompute the label so an edit shows "· edited")
                let time_text = if md.edited {
                    format!("{} · edited", util::clock(md.ts))
                } else {
                    util::clock(md.ts)
                };
                p.time.set_label(&time_text);
                if last_in_group {
                    p.time.set_visible(true);
                }
                if md.is_me && last_in_group {
                    let network = state
                        .current_chat_snapshot()
                        .map(|c| c.data().network)
                        .unwrap_or(Network::Other);
                    update_ticks(&p.ticks, &p.retry, md.status, network, md.is_me);
                    let ticks = p.ticks.clone();
                    let retry_label = p.retry.clone();
                    let watched = msg.clone();
                    let id = msg.connect_local("status-changed", false, move |_| {
                        let status = watched.status();
                        update_ticks(&ticks, &retry_label, status, network, true);
                        None
                    });
                    *imp.status_handler.borrow_mut() = Some(id);
                    // Retry on click (mock/local only).
                    let weak_row = self.downgrade();
                    let msg2 = msg.clone();
                    let id = p.retry.connect_clicked(move |_| {
                        if let Some(row) = weak_row.upgrade()
                            && let Some(pane) = pane_for(&row)
                        {
                            pane.retry_message(&msg2);
                        }
                    });
                    *imp.retry_handler.borrow_mut() = Some(id);
                }

                // Actions availability (read-only builds: tooltips only).
                let enabled = can_act(state);
                for (btn, tip) in [
                    (&p.hover_react, "React"),
                    (&p.hover_reply, "Reply  ·  Ctrl+Shift+R"),
                    (&p.hover_more, "More actions"),
                ] {
                    btn.set_sensitive(enabled);
                    btn.set_tooltip_text(Some(if enabled { tip } else { read_only_tip() }));
                }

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

/// Beeper breaks a message run after a five-minute gap as well as on a sender
/// or day change.
const GROUP_WINDOW_SECS: i64 = 5 * 60;

fn within_group_window(a: i64, b: i64) -> bool {
    (b - a).abs() <= GROUP_WINDOW_SECS
}

// ---------------------------------------------------------------------------
// Message actions (hover bar, context menu, reaction picker)
// ---------------------------------------------------------------------------

/// Actions that change a message need a writable room. The mock has a local
/// send path; a live room only gets one when the (off-by-default) `live-send`
/// feature is compiled in. Copy/view-source stay available read-only.
fn can_act(state: &AppState) -> bool {
    state.backend.can_send()
}

fn read_only_tip() -> &'static str {
    "Read-only build — sending, reactions and edits are disabled"
}

fn row_message(row: &TimelineRow) -> Option<(MessageObject, std::rc::Weak<AppState>)> {
    let imp = row.imp();
    let msg = imp.bound.borrow().as_ref().map(|(_, m)| m.clone())?;
    let state = imp.state.borrow().as_ref().and_then(|w| w.upgrade());
    Some((msg, std::rc::Rc::downgrade(&state?)))
}

fn pane_for(row: &TimelineRow) -> Option<Rc<ChatPane>> {
    let state = row
        .imp()
        .state
        .borrow()
        .as_ref()
        .and_then(|w| w.upgrade())?;
    state.chat.borrow().clone()
}

fn menu_item(label: &str, enabled: bool, tooltip: Option<&str>) -> gtk::Button {
    let btn = gtk::Button::with_label(label);
    btn.add_css_class("bp-menuitem");
    btn.set_halign(gtk::Align::Fill);
    btn.set_sensitive(enabled);
    if let Some(tip) = tooltip {
        btn.set_tooltip_text(Some(tip));
    }
    btn
}

fn build_hover_bar(obj: &TimelineRow) -> (gtk::Box, gtk::Button, gtk::Button, gtk::Button) {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 1);
    bar.add_css_class("bp-msgactions");

    let react = gtk::Button::new();
    react.add_css_class("bp-msgbtn");
    react.set_child(Some(&paint::icon_themed(Glyph::Smile, 13)));
    react.set_tooltip_text(Some("React"));

    let reply = gtk::Button::new();
    reply.add_css_class("bp-msgbtn");
    reply.set_child(Some(&paint::icon_themed(Glyph::Reply, 13)));
    reply.set_tooltip_text(Some("Reply  ·  Ctrl+Shift+R"));

    let more = gtk::Button::new();
    more.add_css_class("bp-msgbtn");
    let dots = gtk::Label::new(Some("⋯"));
    dots.add_css_class("bp-msgbtn-dots");
    more.set_child(Some(&dots));
    more.set_tooltip_text(Some("More actions"));

    bar.append(&react);
    bar.append(&reply);
    bar.append(&more);

    {
        let weak = obj.downgrade();
        react.connect_clicked(move |btn| {
            let Some(row) = weak.upgrade() else {
                return;
            };
            let Some(pane) = pane_for(&row) else {
                return;
            };
            let Some((msg, _)) = row_message(&row) else {
                return;
            };
            if !pane.actions_enabled() {
                pane.flash_read_only();
                return;
            }
            quick_react_popover(btn, &row, &pane, &msg);
        });
    }
    {
        let weak = obj.downgrade();
        reply.connect_clicked(move |_| {
            let Some(row) = weak.upgrade() else {
                return;
            };
            let Some(pane) = pane_for(&row) else {
                return;
            };
            let Some((msg, _)) = row_message(&row) else {
                return;
            };
            if !pane.actions_enabled() {
                pane.flash_read_only();
                return;
            }
            pane.start_reply(&msg);
        });
    }
    {
        let weak = obj.downgrade();
        more.connect_clicked(move |btn| {
            let Some(row) = weak.upgrade() else {
                return;
            };
            open_context_menu_for(&row, Some(btn.upcast_ref()), 0.0, 0.0);
        });
    }

    (bar, react, reply, more)
}

fn open_context_menu(row: &TimelineRow, x: f64, y: f64) {
    open_context_menu_for(row, None, x, y);
}

fn open_context_menu_for(row: &TimelineRow, anchor: Option<&gtk::Widget>, x: f64, y: f64) {
    let Some((msg, _)) = row_message(row) else {
        return;
    };
    if msg.data().deleted {
        return;
    }
    let Some(pane) = pane_for(row) else {
        return;
    };
    let state = row.imp().state.borrow().as_ref().and_then(|w| w.upgrade());
    let Some(state) = state else {
        return;
    };
    let enabled = pane.actions_enabled();
    let md = msg.data().clone();
    let own = md.is_me;

    let pop = gtk::Popover::new();
    pop.add_css_class("bp-msgmenu");
    pop.set_has_arrow(true);
    if let Some(anchor) = anchor {
        pop.set_parent(anchor);
    } else {
        pop.set_parent(row);
    }
    let wrap = gtk::Box::new(gtk::Orientation::Vertical, 2);
    wrap.add_css_class("bp-menubox");
    pop.set_child(Some(&wrap));

    // Quick reactions inside the context menu.
    let quick = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    quick.add_css_class("bp-quickreact");
    for emoji in ["❤️", "👍", "😂", "🎉", "😮", "😢"] {
        let b = gtk::Button::with_label(emoji);
        b.add_css_class("bp-quickemoji");
        b.set_sensitive(enabled);
        if !enabled {
            b.set_tooltip_text(Some(read_only_tip()));
        }
        let pane2 = pane.clone();
        let msg2 = msg.clone();
        let pop2 = pop.clone();
        b.connect_clicked(move |_| {
            pane2.toggle_reaction(&msg2, emoji);
            pop2.popdown();
        });
        quick.append(&b);
    }
    wrap.append(&quick);
    let sep = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    sep.add_css_class("bp-menusep");
    wrap.append(&sep);

    let reply_ok = enabled && pane.composer.reply_supported();
    let reply = menu_item(
        "Reply",
        reply_ok,
        Some(if reply_ok {
            "Reply  ·  Ctrl+Shift+R"
        } else if !enabled {
            read_only_tip()
        } else {
            "This network doesn't support replies"
        }),
    );
    {
        let pane = pane.clone();
        let msg = msg.clone();
        let pop = pop.clone();
        reply.connect_clicked(move |_| {
            pane.start_reply(&msg);
            pop.popdown();
        });
    }
    wrap.append(&reply);

    let copy = menu_item("Copy text", true, None);
    {
        let body = md.body.clone();
        let pop = pop.clone();
        copy.connect_clicked(move |_| {
            copy_to_clipboard(&body);
            pop.popdown();
        });
    }
    wrap.append(&copy);

    if let Some(url) = message_url(&md) {
        let copy_link = menu_item("Copy link", true, None);
        {
            let pop = pop.clone();
            let url2 = url.clone();
            copy_link.connect_clicked(move |_| {
                copy_to_clipboard(&url2);
                pop.popdown();
            });
        }
        wrap.append(&copy_link);
        let open_link = menu_item("Open link", true, None);
        {
            let pop = pop.clone();
            let url2 = url.clone();
            let row2 = row.clone();
            open_link.connect_clicked(move |_| {
                open_uri(&row2, &url2);
                pop.popdown();
            });
        }
        wrap.append(&open_link);
    }

    if own {
        let edit = menu_item(
            "Edit message",
            enabled,
            Some(if enabled {
                "Up in an empty composer edits your last message"
            } else {
                read_only_tip()
            }),
        );
        {
            let pane = pane.clone();
            let msg = msg.clone();
            let pop = pop.clone();
            edit.connect_clicked(move |_| {
                pane.start_edit(&msg);
                pop.popdown();
            });
        }
        wrap.append(&edit);

        let delete = menu_item(
            "Delete message",
            enabled,
            Some(if enabled {
                "Delete for everyone"
            } else {
                read_only_tip()
            }),
        );
        delete.add_css_class("destructive");
        {
            let pane = pane.clone();
            let msg = msg.clone();
            let pop = pop.clone();
            delete.connect_clicked(move |_| {
                pane.delete_message(&msg);
                pop.popdown();
            });
        }
        wrap.append(&delete);
    }

    let source = menu_item(
        "View source",
        true,
        Some("Event id, timestamp and delivery state"),
    );
    {
        let state = state.clone();
        let md = md.clone();
        let pop = pop.clone();
        let msg2 = msg.clone();
        source.connect_clicked(move |btn| {
            show_source(&state, btn, &md, &msg2);
            pop.popdown();
        });
    }
    wrap.append(&source);

    let cleanup = pop.clone();
    pop.connect_closed(move |_| {
        cleanup.unparent();
    });
    if anchor.is_none() {
        pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    }
    pop.popup();
}

fn quick_react_popover(
    anchor: &gtk::Button,
    row: &TimelineRow,
    pane: &Rc<ChatPane>,
    msg: &MessageObject,
) {
    let pop = gtk::Popover::new();
    pop.set_parent(anchor);
    pop.add_css_class("bp-quickreact-pop");
    let box_ = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    for emoji in ["❤️", "👍", "😂", "🎉", "😮", "😢"] {
        let b = gtk::Button::with_label(emoji);
        b.add_css_class("bp-quickemoji");
        let pane = pane.clone();
        let msg = msg.clone();
        let pop2 = pop.clone();
        b.connect_clicked(move |_| {
            pane.toggle_reaction(&msg, emoji);
            pop2.popdown();
        });
        box_.append(&b);
    }
    pop.set_child(Some(&box_));
    let cleanup = pop.clone();
    pop.connect_closed(move |_| {
        cleanup.unparent();
    });
    let _ = row;
    pop.popup();
}

/// "+N": every reaction on the message, each row toggles it.
fn reaction_list_popover(
    anchor: &gtk::Widget,
    _row: &TimelineRow,
    pane: &Rc<ChatPane>,
    msg: &MessageObject,
) {
    let pop = gtk::Popover::new();
    pop.set_parent(anchor);
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    list.add_css_class("bp-menubox");
    for r in msg.data().reactions.clone() {
        let b = gtk::Button::new();
        b.add_css_class("bp-menuitem");
        let rowbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let emoji = gtk::Label::new(Some(&r.emoji));
        let count = gtk::Label::new(Some(&r.count.to_string()));
        count.add_css_class("bp-reaction-count");
        let mine = gtk::Label::new(if r.mine { Some("You") } else { None });
        mine.add_css_class("bp-reaction-mine");
        mine.set_hexpand(true);
        mine.set_xalign(1.0);
        rowbox.append(&emoji);
        rowbox.append(&count);
        rowbox.append(&mine);
        b.set_child(Some(&rowbox));
        b.set_sensitive(pane.actions_enabled());
        if !pane.actions_enabled() {
            b.set_tooltip_text(Some(read_only_tip()));
        }
        let pane = pane.clone();
        let msg = msg.clone();
        let emoji = r.emoji.clone();
        let pop2 = pop.clone();
        b.connect_clicked(move |_| {
            pane.toggle_reaction(&msg, &emoji);
            pop2.popdown();
        });
        list.append(&b);
    }
    pop.set_child(Some(&list));
    let cleanup = pop.clone();
    pop.connect_closed(move |_| {
        cleanup.unparent();
    });
    pop.popup();
}

fn copy_to_clipboard(text: &str) {
    if let Some(display) = gtk::gdk::Display::default() {
        display.clipboard().set_text(text);
    }
}

/// First `http(s)`/`www.` URL in a message body.
fn first_url(body: &str) -> Option<String> {
    let mut rest = body;
    while let Some(pos) = rest.find("http") {
        let tail = &rest[pos..];
        if tail.starts_with("http://") || tail.starts_with("https://") {
            let end = tail.find(|c: char| c.is_whitespace()).unwrap_or(tail.len());
            return Some(trim_url(&tail[..end]).to_string());
        }
        rest = &tail[4..];
    }
    if let Some(pos) = body.find("www.") {
        let tail = &body[pos..];
        let end = tail.find(|c: char| c.is_whitespace()).unwrap_or(tail.len());
        return Some(format!("https://{}", trim_url(&tail[..end])));
    }
    None
}

fn trim_url(url: &str) -> &str {
    url.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\''])
}

fn message_url(md: &MsgData) -> Option<String> {
    if let Some(preview) = &md.link_preview {
        if !preview.url.is_empty() {
            return Some(preview.url.clone());
        }
        return Some(format!("https://{}", preview.domain));
    }
    first_url(&md.body)
}

/// Pango markup for a message body: escaped text with URLs turned into links
/// (underlined, accent-tinted on incoming bubbles, white on own bubbles).
fn linkify(body: &str, own: bool) -> (String, bool) {
    let link_color = if own {
        "#ffffff".to_string()
    } else {
        paint::hex(paint::accent())
    };
    let mut out = String::new();
    let mut rest = body;
    let mut found = false;
    while !rest.is_empty() {
        let next = rest
            .find("http://")
            .map(|i| (i, "http://".len()))
            .into_iter()
            .chain(rest.find("https://").map(|i| (i, "https://".len())))
            .chain(rest.find("www.").map(|i| (i, 0usize)))
            .min_by_key(|(i, _)| *i);
        let Some((start, prefix)) = next else {
            out.push_str(&glib::markup_escape_text(rest));
            break;
        };
        out.push_str(&glib::markup_escape_text(&rest[..start]));
        let tail = &rest[start..];
        let end = tail.find(|c: char| c.is_whitespace()).unwrap_or(tail.len());
        let token = &tail[..end];
        let trimmed = trim_url(token);
        let trailing = &token[trimmed.len()..];
        let href = if prefix == 0 {
            format!("https://{trimmed}")
        } else {
            trimmed.to_string()
        };
        out.push_str(&format!(
            "<span foreground=\"{link_color}\" underline=\"single\"><a href=\"{}\">{}</a></span>",
            glib::markup_escape_text(&href),
            glib::markup_escape_text(trimmed)
        ));
        out.push_str(&glib::markup_escape_text(trailing));
        found = true;
        rest = &tail[end..];
    }
    (out, found)
}

/// Open a URL with `GtkUriLauncher` (the portal-aware path on Wayland).
pub(crate) fn open_uri(parent: &impl IsA<gtk::Widget>, uri: &str) {
    if uri.is_empty() {
        return;
    }
    let window = parent
        .as_ref()
        .root()
        .and_then(|r| r.downcast::<gtk::Window>().ok());
    let launcher = gtk::UriLauncher::new(uri);
    launcher.launch(window.as_ref(), None::<&gio::Cancellable>, |res| {
        if let Err(err) = res {
            eprintln!("open uri failed: {err}");
        }
    });
}

fn show_source(state: &AppState, parent: &gtk::Button, md: &MsgData, msg: &MessageObject) {
    let status = match md.status {
        SendStatus::None => "—",
        SendStatus::Sending => "Sending",
        SendStatus::Sent => "Sent",
        SendStatus::Delivered => "Delivered",
        SendStatus::Read => "Read",
        SendStatus::Failed => "Failed",
    };
    let reactions: Vec<String> = md
        .reactions
        .iter()
        .map(|r| format!("{} ×{}", r.emoji, r.count))
        .collect();
    let mut lines = vec![
        format!(
            "Event id: {}",
            md.event_id
                .clone()
                .unwrap_or_else(|| format!("mock-{}", md.id))
        ),
        format!("Sender: {}", md.sender),
        format!("Time: {}", util::full_time(md.ts)),
        format!("Delivery: {status}"),
        format!("Message id: {}", md.id),
    ];
    if md.edited {
        lines.push("Edited: yes".into());
    }
    if md.deleted {
        lines.push("Redacted: yes".into());
    }
    if !reactions.is_empty() {
        lines.push(format!("Reactions: {}", reactions.join(", ")));
    }
    if let Some(reply) = &md.reply_to {
        lines.push(format!("Reply to {}: {}", reply.sender, reply.excerpt));
    }
    if let Some(preview) = &md.link_preview {
        lines.push(format!("Link preview: {}", preview.url));
    }

    let win = gtk::Window::builder()
        .title("Message source")
        .default_width(460)
        .build();
    if let Some(parent) = parent
        .root()
        .and_then(|r| r.downcast::<gtk::Window>().ok())
        .or_else(|| {
            state
                .window
                .borrow()
                .clone()
                .map(|w| w.upcast::<gtk::Window>())
        })
    {
        win.set_transient_for(Some(&parent));
    }
    win.set_modal(true);
    win.add_css_class("bp-source-dialog");
    let body = gtk::Label::new(Some(&lines.join("\n")));
    body.set_selectable(true);
    body.set_xalign(0.0);
    body.set_wrap(true);
    body.add_css_class("bp-source");
    let close = gtk::Button::with_label("Close");
    close.add_css_class("suggested-action");
    close.set_halign(gtk::Align::End);
    let win2 = win.clone();
    close.connect_clicked(move |_| win2.close());
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 12);
    bx.set_margin_top(16);
    bx.set_margin_bottom(16);
    bx.set_margin_start(18);
    bx.set_margin_end(18);
    bx.append(&body);
    bx.append(&close);
    win.set_child(Some(&bx));
    let keys = gtk::EventControllerKey::new();
    let win3 = win.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            win3.close();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(keys);
    // `msg` is kept for symmetry with the caller's source line, and to make the
    // message identity obvious if a future build shows the raw JSON.
    let _ = msg;
    win.present();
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
        message_key(other).is_some_and(|(os, oi, ot)| {
            os == sender && oi == is_me && util::day_key(ot) == day && within_group_window(ts, ot)
        })
    };
    let first = prev.as_ref().is_none_or(|p| !same(p));
    let last = next.as_ref().is_none_or(|n| !same(n));
    (first, last)
}

/// Consecutive image/video messages from the same sender on the same day form
/// a gallery: the first row draws a grid and the rest collapse. Returns the
/// grid items for the run leader and whether this row should collapse.
fn gallery_at(model: &gio::ListStore, pos: u32) -> (Vec<GalleryItem>, bool) {
    fn media_item(model: &gio::ListStore, pos: u32) -> Option<(GalleryItem, String, bool, i64)> {
        let item = model
            .item(pos)
            .and_then(|o| o.downcast::<TimelineItem>().ok())?;
        let data = item.data();
        if data.kind != Some(TimelineKind::Message) {
            return None;
        }
        let message = data.message.as_ref()?;
        let md = message.data();
        let gallery = md.gallery_item()?;
        Some((gallery, md.sender.clone(), md.is_me, md.ts))
    }

    let Some((_, _sender, _is_me, ts)) = media_item(model, pos) else {
        return (Vec::new(), false);
    };
    let day = util::day_key(ts);
    // Back-to-back media is a gallery even when different people posted it
    // (common in group chats); the day boundary still breaks the run.
    let same = |p: u32| media_item(model, p).is_some_and(|(_, _, _, t)| util::day_key(t) == day);
    let mut start = pos;
    let mut guard = 0;
    while start > 0 && guard < 4 && same(start - 1) {
        start -= 1;
        guard += 1;
    }
    let mut items = Vec::new();
    let mut p = start;
    let mut guard = 0;
    while p < model.n_items() && guard < 4 && same(p) {
        if let Some((item, _, _, _)) = media_item(model, p) {
            items.push(item);
        }
        p += 1;
        guard += 1;
    }
    if items.len() < 2 {
        return (Vec::new(), false);
    }
    if pos == start {
        (items, false)
    } else {
        (Vec::new(), true)
    }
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

/// Mock timelines load this many messages at a time (back-pagination page).
const MOCK_PAGE: usize = 30;

fn truncate(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

fn is_ancestor(ancestor: &gtk::Widget, widget: &gtk::Widget) -> bool {
    let mut current = Some(widget.clone());
    while let Some(w) = current {
        if w == *ancestor {
            return true;
        }
        current = w.parent();
    }
    false
}

/// "Lucia Fischer" → "Lucia"; phone numbers are shown whole.
fn short_name(name: &str) -> String {
    if util::is_phone_like(name) {
        name.to_string()
    } else {
        name.split_whitespace().next().unwrap_or(name).to_string()
    }
}

fn update_ticks(
    area: &gtk::DrawingArea,
    retry: &gtk::Button,
    status: SendStatus,
    network: Network,
    own: bool,
) {
    if status == SendStatus::Failed {
        area.set_visible(false);
        retry.set_visible(true);
        retry.set_css_classes(&["bp-tick", "bp-retry", "failed"]);
        retry.set_tooltip_text(Some("Send failed — click to retry"));
        return;
    }
    retry.set_visible(false);
    if status == SendStatus::None {
        area.set_visible(false);
        return;
    }
    let state = match status {
        SendStatus::Sending => "sending",
        SendStatus::Sent => "sent",
        SendStatus::Delivered => "delivered",
        SendStatus::Read => "read",
        _ => "",
    };
    // Per-network hooks (`.bp-ticks.whatsapp.read`, …) so a custom stylesheet
    // can restyle checks per bridge without touching code.
    area.set_css_classes(&["bp-ticks", network.id(), state]);
    area.set_visible(true);
    let dark = paint::is_dark();
    area.set_draw_func(move |_a, cr, w, h| {
        paint::draw_delivery_ticks(cr, w as f64, h as f64, status, network, own, dark);
    });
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
    /// "live" pill shown only in a live-send build.
    live_badge: gtk::Label,
    /// The in-pane header (hidden in compact mode, where the window-level
    /// compact header takes over).
    pub header: gtk::Box,
    store: gio::ListStore,
    list: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    typing: gtk::Revealer,
    typing_name: gtk::Label,
    current: RefCell<Option<ChatSummary>>,
    state: std::rc::Weak<AppState>,
    generation: Cell<u64>,
    pub back_btn: gtk::Button,
    pub info_btn: gtk::Button,
    pub info: Rc<ChatInfoPanel>,
    live: RefCell<Option<LiveTimeline>>,
    live_events: RefCell<HashMap<String, MessageObject>>,
    /// Keyboard message selection (store position).
    selected: Cell<Option<u32>>,
    /// In-progress edit: (target message, original body).
    editing: RefCell<Option<MessageObject>>,
    /// Reply target: (event id, sender, excerpt). The id is `None` in the mock.
    reply_target: RefCell<Option<(Option<String>, String, String)>>,
    /// `com.beeper.room_features` for the open chat.
    caps: Cell<crate::backend::ChatCaps>,
    /// Mock timeline paging: the full message list for the open chat and the
    /// index of the first loaded message.
    mock_messages: RefCell<Vec<MessageObject>>,
    mock_start: Cell<usize>,
    mock_unread: Cell<u32>,
    /// Last row the user has locally read (reached the bottom of). Never sent
    /// anywhere: the app stays read-only, so this only moves the "New
    /// messages" divider in this window.
    read_floor: RefCell<Option<ReadFloor>>,
    /// When the user last wheel/touchpad-scrolled, so follow-on scrolls (a
    /// newly revealed typing row, kinetic motion) do not yank them back down.
    last_user_scroll: Cell<Option<std::time::Instant>>,
    /// Store index of the row currently showing its hover action bar.
    hovered: Cell<Option<u32>>,
    hover_epoch: Cell<u64>,
    /// Debounce for mock back-pagination (the anchor restore re-fires
    /// `value-changed` while the value is still near zero).
    paginate_guard: Cell<bool>,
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
        let live_badge = gtk::Label::new(None);
        live_badge.add_css_class("bp-livebadge");
        live_badge.set_valign(gtk::Align::Center);
        live_badge.set_visible(false);
        let name_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        name_row.set_valign(gtk::Align::Center);
        name_row.append(&name);
        name_row.append(&live_badge);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
        names.set_valign(gtk::Align::Center);
        names.append(&name_row);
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
            let pos = item.position();
            let (first, last) = grouping(&bind_store, pos, &ti);
            let (gallery, collapse) = gallery_at(&bind_store, pos);
            let unread = bind_state
                .chat
                .borrow()
                .as_ref()
                .map(|pane| pane.unread_marks(pos, &ti))
                .unwrap_or_default();
            row.imp().index.set(pos);
            row.imp().first.set(first);
            row.imp().last.set(last);
            row.imp().collapse.set(collapse);
            row.bind(&ti, &bind_state, first, last, gallery, collapse, unread);

            // Re-run bind with fresh grouping after a local mutation (reaction
            // toggle / edit / delete) without touching the model.
            let weak_row = row.downgrade();
            let store2 = bind_store.clone();
            let state2 = bind_state.clone();
            let ti2 = ti.clone();
            *row.imp().rebind.borrow_mut() = Some(Rc::new(move || {
                let Some(row) = weak_row.upgrade() else {
                    return;
                };
                let pos = (0..store2.n_items()).find(|i| {
                    store2
                        .item(*i)
                        .and_then(|o| o.downcast::<TimelineItem>().ok())
                        .is_some_and(|x| x == ti2)
                });
                let pos = pos.unwrap_or(row.imp().index.get());
                let (first, last) = grouping(&store2, pos, &ti2);
                let (gallery, collapse) = gallery_at(&store2, pos);
                let unread = state2
                    .chat
                    .borrow()
                    .as_ref()
                    .map(|pane| pane.unread_marks(pos, &ti2))
                    .unwrap_or_default();
                row.imp().index.set(pos);
                row.imp().first.set(first);
                row.imp().last.set(last);
                row.imp().collapse.set(collapse);
                row.bind(&ti2, &state2, first, last, gallery, collapse, unread);
                row.restore_selection();
            }));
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
        title.set_wrap(true);
        title.set_justify(gtk::Justification::Center);
        title.set_max_width_chars(24);
        let sub = gtk::Label::new(Some(
            "iMessage, SMS, WhatsApp, Signal, Telegram and Discord —\nwithout the Matrix plumbing.",
        ));
        sub.add_css_class("bp-hero-sub");
        sub.set_justify(gtk::Justification::Center);
        sub.set_wrap(true);
        sub.set_max_width_chars(34);
        let hints = gtk::FlowBox::new();
        hints.set_selection_mode(gtk::SelectionMode::None);
        hints.set_max_children_per_line(3);
        hints.set_column_spacing(8);
        hints.set_row_spacing(6);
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
            hints.insert(&chip, -1);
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

        let info = ChatInfoPanel::new(state);
        let pane = Rc::new(ChatPane {
            root,
            composer: composer.clone(),
            name,
            subtitle,
            avatar,
            badge,
            live_badge: live_badge.clone(),
            header: header.clone(),
            store,
            list,
            scroller,
            typing,
            typing_name,
            current: RefCell::new(None),
            state: Rc::downgrade(state),
            generation: Cell::new(0),
            back_btn,
            info_btn: info_btn.clone(),
            info: info.clone(),
            live: RefCell::new(None),
            live_events: RefCell::new(HashMap::new()),
            selected: Cell::new(None),
            editing: RefCell::new(None),
            reply_target: RefCell::new(None),
            caps: Cell::new(crate::backend::ChatCaps::default()),
            mock_messages: RefCell::new(Vec::new()),
            mock_start: Cell::new(0),
            mock_unread: Cell::new(0),
            read_floor: RefCell::new(None),
            last_user_scroll: Cell::new(None),
            paginate_guard: Cell::new(false),
            hovered: Cell::new(None),
            hover_epoch: Cell::new(0),
        });

        // Chat Info: header `i` toggles the OverlaySplitView sidebar.
        {
            let weak = Rc::downgrade(&pane);
            info_btn.connect_clicked(move |_| {
                let Some(pane) = weak.upgrade() else {
                    return;
                };
                let Some(state) = pane.state.upgrade() else {
                    return;
                };
                let show = state
                    .info_split
                    .borrow()
                    .as_ref()
                    .map(|split| !split.shows_sidebar())
                    .unwrap_or(false);
                if let Some(split) = &*state.info_split.borrow() {
                    split.set_show_sidebar(show);
                }
                if show {
                    // Snapshot first: never hold a `current_chat` guard across
                    // `refresh`, which can run widget callbacks that re-enter
                    // AppState (the Chat Info archive crash).
                    if let Some(chat) = state.current_chat_snapshot() {
                        pane.info.refresh(&chat);
                    }
                }
            });
        }
        {
            let weak_state = Rc::downgrade(state);
            info.close_btn.connect_clicked(move |_| {
                if let Some(state) = weak_state.upgrade()
                    && let Some(split) = &*state.info_split.borrow()
                {
                    split.set_show_sidebar(false);
                }
            });
        }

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
                if let Some(feed) = &*pane.live.borrow() {
                    if !feed.at_start() {
                        feed.paginate(30);
                    }
                    return;
                }
                // Mock path: the page is held in memory and spliced back in.
                if pane.mock_start.get() == 0 || pane.paginate_guard.get() {
                    return;
                }
                pane.paginate_guard.set(true);
                pane.paginate_mock();
                let weak2 = Rc::downgrade(&pane);
                glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
                    if let Some(pane) = weak2.upgrade() {
                        pane.paginate_guard.set(false);
                    }
                });
            });

        // Local read tracking for the unread divider. Only real wheel/touchpad
        // scrolls count: programmatic `scroll_bottom` and layout jumps must not
        // dismiss it when a chat opens.
        let weak = Rc::downgrade(self);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        scroll.connect_scroll(move |_, _dx, _dy| {
            if let Some(pane) = weak.upgrade() {
                pane.last_user_scroll.set(Some(std::time::Instant::now()));
                pane.note_user_scroll();
            }
            glib::Propagation::Proceed
        });
        self.scroller.add_controller(scroll);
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
        let anchor = self.distance_from_bottom();
        let at_bottom = anchor <= 2.0;

        let mut scroll_bottom = false;
        let mut appended = false;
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
                    appended = true;
                }
                TimelineDiff::PushBack(row) => {
                    self.store.append(&self.row_to_item(&row));
                    scroll_bottom = true;
                    appended = true;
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

        if prepended && !scroll_bottom {
            // Keep the same content under the viewport after a page arrives.
            let adj2 = self.scroller.vadjustment();
            let new_value = (adj2.upper() - adj2.page_size() - anchor).max(0.0);
            adj2.set_value(new_value);
        } else if scroll_bottom && at_bottom {
            self.scroll_bottom();
        }
        // Watching the newest end while a message arrives: it is read, so the
        // divider must not pop up (local-only; no receipt is sent).
        if appended && at_bottom && !prepended {
            self.mark_read_to_last();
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
        self.composer.set_on_draft(move |text| {
            if let Some(pane) = weak.upgrade()
                && let Some(state) = pane.state.upgrade()
                && let Some(chat) = pane.current.borrow().clone()
            {
                // Snapshot the id: `&chat.data().id` would keep the ChatData
                // guard alive for the whole call, and `set_draft` emits a
                // `changed` signal (the live RefCell abort).
                let id = chat.data().id.clone();
                state.set_draft(&id, &text);
            }
        });
        let weak = Rc::downgrade(self);
        self.composer.set_on_up_empty(move || {
            if let Some(pane) = weak.upgrade() {
                pane.edit_last_own();
            }
        });
        let weak = Rc::downgrade(self);
        *self.composer.on_typing.borrow_mut() = Some(Box::new(move || {
            if let Some(_pane) = weak.upgrade() {
                // The mock has no outgoing typing notifications; the indicator we
                // show is the *other* party typing, driven by the auto-reply.
            }
        }));

        // Typing after clicking a message must still reach the composer.
        // A selectable GtkLabel takes keyboard focus when clicked (needed for
        // selection/copy), so characters typed while it holds focus are routed
        // into the composer instead of going nowhere.
        let weak = Rc::downgrade(self);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(pane) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if mods.intersects(
                gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::SUPER_MASK,
            ) {
                return glib::Propagation::Proceed;
            }
            if pane.composer.has_focus() {
                return glib::Propagation::Proceed;
            }
            // Only redirect when the message label itself holds focus.
            let window = pane
                .root
                .root()
                .and_then(|r| r.downcast::<gtk::Window>().ok());
            let Some(window) = window else {
                return glib::Propagation::Proceed;
            };
            let Some(focus) = gtk::prelude::GtkWindowExt::focus(&window) else {
                return glib::Propagation::Proceed;
            };
            if !is_ancestor(
                pane.scroller.upcast_ref::<gtk::Widget>(),
                focus.upcast_ref(),
            ) {
                return glib::Propagation::Proceed;
            }
            if key == gtk::gdk::Key::BackSpace {
                pane.composer.delete_last_char();
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::Return || key == gtk::gdk::Key::KP_Enter {
                pane.composer.focus();
                return glib::Propagation::Stop;
            }
            if let Some(ch) = key.to_unicode()
                && !ch.is_control()
            {
                pane.composer.focus();
                pane.composer.insert_text(&ch.to_string());
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.root.add_controller(keys);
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
        let caps = state.backend.chat_caps(&id);
        self.caps.set(caps);
        self.composer.set_caps(caps.text, caps.reply);
        self.composer
            .set_live_mode(state.backend.is_live() && state.backend.can_send());
        self.live_badge
            .set_label(state.backend.live_badge().unwrap_or_default());
        self.live_badge
            .set_visible(state.backend.live_badge().is_some());
        // Restore this chat's draft instead of dropping whatever was typed.
        let draft = state.draft(&id);
        self.composer.set_text(&draft);
        self.root.set_visible_child_name("chat");

        self.generation.set(self.generation.get() + 1);
        *self.current.borrow_mut() = Some(chat.clone());
        // A different room has its own read position; never carry the old one.
        self.read_floor.borrow_mut().take();
        self.info.refresh(chat);
        if let Some(split) = &*state.info_split.borrow()
            && split.shows_sidebar()
        {
            split.set_show_sidebar(true);
        }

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
        // Only the tail page is loaded; scrolling to the top paginates back
        // (the mock keeps the remaining history in `mock_messages`).
        let messages = state.backend.messages(&id);
        let total = messages.len();
        let start = total.saturating_sub(MOCK_PAGE);
        *self.mock_messages.borrow_mut() = messages;
        self.mock_start.set(start);
        self.mock_unread.set(unread);
        self.rebuild_mock();

        // open at the bottom; with few unread messages the divider stays in view
        self.scroll_bottom();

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
        self.editing.borrow_mut().take();
        self.selected.set(None);
        self.mock_messages.borrow_mut().clear();
        self.mock_start.set(0);
        self.read_floor.borrow_mut().take();
        self.composer.clear();
        self.root.set_visible_child_name("empty");
    }

    /// Switch the pane between the desktop look and the narrow single-chat
    /// layout. Re-binds the timeline on the next layout pass so bubble/media
    /// caps follow the new width (the old allocation is still current while
    /// `apply` runs) without touching the composer or the scroll position.
    pub fn set_compact(&self, compact: bool) {
        self.header.set_visible(!compact);
        self.composer.set_compact(compact);
        if compact {
            self.root.add_css_class("compact");
        } else {
            self.root.remove_css_class("compact");
        }
        let store = self.store.clone();
        let scroller = self.scroller.clone();
        glib::idle_add_local_once(move || {
            let n = store.n_items();
            if n == 0 {
                return;
            }
            let adj = scroller.vadjustment();
            let offset_bottom = (adj.upper() - adj.page_size() - adj.value()).max(0.0);
            let items: Vec<TimelineItem> = (0..n)
                .filter_map(|i| {
                    store
                        .item(i)
                        .and_then(|o| o.downcast::<TimelineItem>().ok())
                })
                .collect();
            store.splice(0, n, &items);
            let adj = scroller.vadjustment();
            let adj2 = adj.clone();
            glib::idle_add_local_once(move || {
                let max = (adj2.upper() - adj2.page_size()).max(0.0);
                adj2.set_value((max - offset_bottom).clamp(0.0, max));
            });
        });
    }

    pub fn queue_draw(&self) {
        self.list.queue_draw();
        self.avatar.queue_draw();
    }

    fn show_typing(&self, who: &str) {
        self.typing_name.set_label(&format!("{who} is typing"));
        if !self.typing.reveals_child() {
            // Only follow when the newest end is already in view; revealing
            // the indicator must not yank someone reading history back down
            // (wheel events can lag behind kinetic scrolling).
            let settling = self
                .last_user_scroll
                .get()
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(700));
            let follow = self.at_bottom() && !settling;
            self.typing.set_reveal_child(true);
            if follow {
                self.scroll_bottom();
            }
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
        state.drop_draft(&id);

        // Edit mode: Enter commits the edit instead of sending a new message.
        if let Some(target) = self.editing.borrow_mut().take() {
            self.apply_edit(&target, &text);
            return;
        }

        let reply = self.reply_target.borrow_mut().take();
        let reply_id = reply.as_ref().and_then(|r| r.0.clone());
        let msg = state
            .backend
            .send_with_reply(&id, &text, reply_id.as_deref());
        // Activity revives an archived chat (Beeper behaviour).
        if let Some(chat_now) = state.chat_by_id(&id) {
            state.note_activity(&chat_now);
        }
        self.composer.clear_reply();

        if state.backend.echoes_via_timeline() {
            // The timeline diff is the local echo; appending here would
            // duplicate the bubble, and the mock delivery timers must not run.
            self.scroll_bottom();
            return;
        }

        // The mock returns the pending object; attach the reply quote locally
        // (the live backend gets it from the timeline event).
        if let Some((_, sender, excerpt)) = &reply {
            let reply = ReplyRef {
                sender: sender.clone(),
                excerpt: excerpt.clone(),
            };
            msg.update(|d| d.reply_to = Some(reply));
        }
        let item = TimelineItem::message(msg.clone(), true, true, 0, util::clock(msg.ts()), false);
        self.store.append(&item);
        self.scroll_bottom();
        self.mark_read_to_last();
        // The backend moved the chat to the top and updated its preview; rebind
        // rows and re-sort so the inbox agrees with the timeline immediately.
        state.refresh_order();

        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        let msg_status = msg.clone();
        let weak_state = Rc::downgrade(&state);
        let id_status = id.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(550), move || {
            let Some(pane) = weak.upgrade() else {
                return;
            };
            if pane.generation.get() != generation {
                return;
            }
            msg_status.set_status(SendStatus::Delivered);
            if let Some(state) = weak_state.upgrade() {
                state.set_send_status(&id_status, SendStatus::Delivered);
            }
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
                state2.set_send_status(&id, SendStatus::Read);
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
                // Only follow the reply when the pane is still at the newest
                // end; otherwise the divider marks it as new.
                let at_bottom = pane.at_bottom();
                pane.store.append(&item);
                if at_bottom {
                    pane.scroll_bottom();
                    pane.mark_read_to_last();
                }
            });
        }
    }

    /// Pixel distance from the bottom of the viewport to the end of the
    /// content (0 when pinned to the bottom). `upper - value` is not this: it
    /// equals the viewport height when the view is at the bottom.
    fn distance_from_bottom(&self) -> f64 {
        let adj = self.scroller.vadjustment();
        (adj.upper() - adj.page_size() - adj.value()).max(0.0)
    }

    fn at_bottom(&self) -> bool {
        self.distance_from_bottom() <= 2.0
    }

    /// A row that carries visible timeline content (not a divider or one of the
    /// hidden delivery-report slots).
    fn content_at(&self, pos: u32) -> bool {
        self.store
            .item(pos)
            .and_then(|o| o.downcast::<TimelineItem>().ok())
            .is_some_and(|item| {
                matches!(
                    item.data().kind,
                    Some(TimelineKind::Message | TimelineKind::Notice)
                )
            })
    }

    fn first_content_after(&self, pos: u32) -> Option<u32> {
        ((pos + 1)..self.store.n_items()).find(|i| self.content_at(*i))
    }

    fn is_unread_marker(&self, pos: u32) -> bool {
        self.store
            .item(pos)
            .and_then(|o| o.downcast::<TimelineItem>().ok())
            .is_some_and(|item| {
                let d = item.data();
                d.kind == Some(TimelineKind::Divider) && d.accent
            })
    }

    /// Store position of `floor`, if that row is still in the timeline.
    fn floor_pos_of(&self, floor: &ReadFloor) -> Option<u32> {
        (0..self.store.n_items()).rev().find(|pos| {
            self.store
                .item(*pos)
                .and_then(|o| o.downcast::<TimelineItem>().ok())
                .is_some_and(|item| read_floor_matches(floor, &item))
        })
    }

    /// Current store position of the locally-read row, if it is still there.
    fn read_floor_pos(&self) -> Option<u32> {
        let floor = self.read_floor.borrow().clone()?;
        self.floor_pos_of(&floor)
    }

    /// Where the unread divider goes for the row at `pos`.
    fn unread_marks(&self, pos: u32, item: &TimelineItem) -> UnreadMarks {
        let is_marker = {
            let d = item.data();
            d.kind == Some(TimelineKind::Divider) && d.accent
        };
        let floor_pos = self.read_floor_pos();
        if is_marker {}
        let layout = unread_layout(
            self.store.n_items(),
            is_marker.then_some(pos),
            floor_pos,
            |i| self.content_at(i),
        );
        UnreadMarks {
            marker: is_marker && layout.server_marker,
            here: layout.moved_to == Some(pos) && !is_marker,
        }
    }

    /// Move the local read position to the newest visible row. Purely local:
    /// it hides/relocates the unread divider in this window and is never sent
    /// as a receipt or read marker.
    fn mark_read_to_last(self: &Rc<Self>) {
        let n = self.store.n_items();
        let Some(last) = (0..n).rev().find_map(|pos| {
            let item = self.store.item(pos)?.downcast::<TimelineItem>().ok()?;
            read_floor_of(&item)
        }) else {
            return;
        };
        let old = self.read_floor.borrow().clone();
        if old.as_ref() == Some(&last) {
            return;
        }
        *self.read_floor.borrow_mut() = Some(last);
        // Only the rows whose divider state changes need a refresh: the server
        // marker (only on the first local read), the row that used to carry the
        // relocated divider, and the new first unread row. Replace each with
        // itself to make the ListView bind it again, after the current signal
        // has settled (a diff may have shifted positions meanwhile).
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(pane) = weak.upgrade() else {
                return;
            };
            let mut affected = Vec::new();
            match &old {
                None => {
                    affected.extend(
                        (0..pane.store.n_items()).filter(|pos| pane.is_unread_marker(*pos)),
                    );
                }
                Some(floor) => {
                    if let Some(pos) = pane.floor_pos_of(floor)
                        && let Some(next) = pane.first_content_after(pos)
                    {
                        affected.push(next);
                    }
                }
            }
            if let Some(pos) = pane.read_floor_pos()
                && let Some(next) = pane.first_content_after(pos)
            {
                affected.push(next);
            }
            affected.sort_unstable();
            affected.dedup();
            pane.for_each_row(|row| {
                let pos = row.imp().index.get();
                if affected.binary_search(&pos).is_ok()
                    && let Some(item) = row.imp().item.borrow().clone()
                {
                    row.apply_unread(pane.unread_marks(pos, &item));
                }
            });
        });
    }

    /// The user wheel/touchpad-scrolled. If that brings the newest row into
    /// view, treat it as read for the divider (locally only).
    fn note_user_scroll(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        // Let kinetic scrolling settle: the adjustment can still report the
        // old position right after the wheel event.
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            let Some(pane) = weak.upgrade() else {
                return;
            };
            if pane.at_bottom() {
                pane.mark_read_to_last();
            }
        });
    }

    /// Scroll so the newest row is fully visible, not merely "partially
    /// revealed". `ListScrollFlags::NONE` only guarantees partial visibility and
    /// the ListView allocates new rows lazily, so the adjustment is pinned to
    /// the true bottom over the next few frames (8 × 40 ms) until the new row
    /// has been measured.
    fn scroll_bottom(&self) {
        let list = self.list.clone();
        let scroller = self.scroller.clone();
        let mut left = 10u32;
        glib::timeout_add_local(std::time::Duration::from_millis(35), move || {
            if scroller.root().is_none() {
                return glib::ControlFlow::Break;
            }
            let n = list.model().map(|m| m.n_items()).unwrap_or(0);
            if n > 0 {
                list.scroll_to(n - 1, gtk::ListScrollFlags::NONE, None);
            }
            let adj = scroller.vadjustment();
            let max = (adj.upper() - adj.page_size()).max(0.0);
            if (adj.value() - max).abs() > 0.5 {
                adj.set_value(max);
            }
            left -= 1;
            if left == 0 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    // -- message actions ---------------------------------------------------

    pub fn actions_enabled(&self) -> bool {
        self.state.upgrade().map(|s| can_act(&s)).unwrap_or(false)
    }

    pub fn flash_read_only(&self) {
        if let Some(state) = self.state.upgrade() {
            state.flash_toast(read_only_tip());
        }
    }

    pub fn selected_index(&self) -> Option<u32> {
        self.selected.get()
    }

    /// Every live `TimelineRow` widget in the timeline (visible rows only;
    /// recycled rows are detached). Used for cheap in-place styling.
    fn for_each_row(&self, mut f: impl FnMut(&TimelineRow)) {
        fn walk(widget: &gtk::Widget, f: &mut impl FnMut(&TimelineRow)) {
            if let Some(row) = widget.downcast_ref::<TimelineRow>() {
                f(row);
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                walk(&c, f);
                child = c.next_sibling();
            }
        }
        walk(self.list.upcast_ref::<gtk::Widget>(), &mut f);
    }

    fn row_for_message(&self, msg: &MessageObject) -> Option<TimelineRow> {
        let mut found = None;
        self.for_each_row(|row| {
            if found.is_none() && row.bound_message().is_some_and(|bound| bound == *msg) {
                found = Some(row.clone());
            }
        });
        found
    }

    fn position_of(&self, msg: &MessageObject) -> Option<u32> {
        (0..self.store.n_items()).find(|i| {
            self.store
                .item(*i)
                .and_then(|o| o.downcast::<TimelineItem>().ok())
                .and_then(|item| item.data().message.clone())
                .is_some_and(|m| m == *msg)
        })
    }

    fn rebind_message(&self, msg: &MessageObject) {
        if let Some(row) = self.row_for_message(msg) {
            row.rebind();
        }
    }

    fn selected_message(&self) -> Option<MessageObject> {
        let pos = self.selected.get()?;
        self.message_at(pos)
    }

    fn message_at(&self, pos: u32) -> Option<MessageObject> {
        let item = self.store.item(pos)?.downcast::<TimelineItem>().ok()?;
        let data = item.data();
        if data.kind == Some(TimelineKind::Message) {
            data.message.clone()
        } else {
            None
        }
    }

    fn refresh_hover(&self, target: Option<u32>) {
        self.hovered.set(target);
        let epoch = self.hover_epoch.get() + 1;
        self.hover_epoch.set(epoch);
        self.for_each_row(|row| {
            let show = Some(row.imp().index.get()) == target;
            row.parts().hover.set_visible(show);
        });
        if target.is_some() {
            // Safety net: a missing `leave` (list recycling) must not leave a
            // bar floating over an unrelated message.
            let weak_state = self.state.upgrade().map(|s| Rc::downgrade(&s));
            glib::timeout_add_local_once(std::time::Duration::from_secs(6), move || {
                if let Some(state) = weak_state.as_ref().and_then(|w| w.upgrade())
                    && let Some(pane) = state.chat.borrow().clone()
                    && pane.hover_epoch.get() == epoch
                {
                    pane.refresh_hover(None);
                }
            });
        }
    }

    fn flash_row(&self, pos: u32) {
        let mut hits: Vec<TimelineRow> = Vec::new();
        self.for_each_row(|row| {
            if row.imp().index.get() == pos {
                hits.push(row.clone());
            }
        });
        for row in &hits {
            row.add_css_class("flash");
        }
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            for row in &hits {
                row.remove_css_class("flash");
            }
        });
    }

    pub fn start_reply(&self, msg: &MessageObject) {
        let md = msg.data().clone();
        let sender = if md.is_me {
            "yourself".to_string()
        } else {
            md.sender.clone()
        };
        let excerpt = if md.body.is_empty() {
            md.media.label().to_string()
        } else {
            md.body.clone()
        };
        if !self.composer.reply_supported() {
            self.toast("This network doesn't support replies");
            return;
        }
        let event_id = md.event_id.clone();
        *self.reply_target.borrow_mut() = Some((event_id, md.sender.clone(), excerpt.clone()));
        self.composer.show_reply(&sender, &truncate(&excerpt, 90));
        *self.editing.borrow_mut() = None;
    }

    pub fn start_edit(&self, msg: &MessageObject) {
        if !self.actions_enabled() {
            self.flash_read_only();
            return;
        }
        let md = msg.data().clone();
        if !md.is_me || md.deleted {
            return;
        }
        let chat = self.current.borrow().clone();
        let Some(chat) = chat else {
            return;
        };
        let name = chat.data().name.clone();
        self.composer.show_edit(&name, &md.body);
        *self.editing.borrow_mut() = Some(msg.clone());
    }

    pub fn reply_to_last(&self) {
        let last = (0..self.store.n_items())
            .rev()
            .find_map(|i| self.message_at(i));
        match last {
            Some(msg) => self.start_reply(&msg),
            None => {
                if let Some(state) = self.state.upgrade() {
                    state.flash_toast("No message to reply to yet");
                }
            }
        }
    }

    /// ↑ in an empty composer: edit your last message (Beeper behaviour).
    pub fn edit_last_own(&self) {
        // Find the newest message *of ours* (not just the newest message).
        let last = (0..self.store.n_items())
            .rev()
            .filter_map(|i| self.message_at(i))
            .find(|m| m.data().is_me && !m.data().deleted);
        match last {
            Some(msg) => self.start_edit(&msg),
            None => {
                if let Some(state) = self.state.upgrade() {
                    state.flash_toast(if self.actions_enabled() {
                        "No message of yours to edit"
                    } else {
                        read_only_tip()
                    });
                }
            }
        }
    }

    pub fn toggle_reaction(&self, msg: &MessageObject, emoji: &str) {
        if !self.actions_enabled() {
            self.flash_read_only();
            return;
        }
        let chat = self.current.borrow().clone();
        let Some(chat) = chat else {
            return;
        };
        let id = chat.data().id.clone();
        let accepted = self
            .state
            .upgrade()
            .map(|state| state.backend.react(&id, msg, emoji))
            .unwrap_or(false);
        if !accepted {
            self.toast("Reactions aren't available for this chat");
            return;
        }
        self.rebind_message(msg);
    }

    pub fn delete_message(&self, msg: &MessageObject) {
        if !self.actions_enabled() {
            self.flash_read_only();
            return;
        }
        if !msg.data().is_me {
            return;
        }
        let chat = self.current.borrow().clone();
        let Some(chat) = chat else {
            return;
        };
        let id = chat.data().id.clone();
        let accepted = self
            .state
            .upgrade()
            .map(|state| state.backend.delete(&id, msg))
            .unwrap_or(false);
        if !accepted {
            self.toast("Deleting isn't available for this chat");
            return;
        }
        self.toast("Message deleted");
        self.rebind_message(msg);
    }

    pub fn retry_message(&self, msg: &MessageObject) {
        if !self.actions_enabled() {
            self.flash_read_only();
            return;
        }
        let id = self
            .current
            .borrow()
            .as_ref()
            .map(|c| c.data().id.clone())
            .unwrap_or_default();
        if let Some(state) = self.state.upgrade()
            && state.backend.retry_send(&id, msg)
        {
            // Live backends abort the failed echo and resend; the timeline
            // reports the new state.
            return;
        }
        msg.set_status(SendStatus::Sending);
        let msg2 = msg.clone();
        let weak_state = self.state.upgrade().map(|s| Rc::downgrade(&s));
        glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
            msg2.set_status(SendStatus::Delivered);
            if let Some(state) = weak_state.as_ref().and_then(|w| w.upgrade())
                && let Some(chat) = state.current_chat_snapshot()
            {
                let id = chat.data().id.clone();
                state.set_send_status(&id, SendStatus::Delivered);
            }
        });
    }

    fn apply_edit(&self, target: &MessageObject, body: &str) {
        let chat = self.current.borrow().clone();
        let Some(chat) = chat else {
            return;
        };
        let id = chat.data().id.clone();
        let accepted = self
            .state
            .upgrade()
            .map(|state| {
                state.drop_draft(&id);
                state.backend.edit(&id, target, body)
            })
            .unwrap_or(false);
        if !accepted {
            self.toast("Editing isn't available for this chat");
            return;
        }
        self.toast("Message edited");
        self.rebind_message(target);
    }

    /// Click a reply quote: scroll to the original and flash it. When the
    /// original is older than the loaded page, paginate back a bounded number
    /// of pages (mock and live) before giving up with a toast.
    pub fn jump_to_reply(&self, reply: &ReplyRef) {
        let needle = reply.excerpt.trim_end_matches('…').trim().to_lowercase();
        if needle.is_empty() {
            self.toast("The original message isn't loaded");
            return;
        }
        let find = |pane: &ChatPane| -> Option<u32> {
            (0..pane.store.n_items()).rev().find(|i| {
                pane.message_at(*i).is_some_and(|m| {
                    let md = m.data();
                    let body = md.body.to_lowercase();
                    (reply.sender.is_empty() || md.sender == reply.sender)
                        && (body == needle || body.starts_with(&needle))
                })
            })
        };
        if let Some(pos) = find(self) {
            self.list.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
            self.flash_later(pos);
            return;
        }
        // Not loaded: paginate back, bounded.
        if self.mock_start.get() > 0 {
            let mut tries = 0;
            while tries < 3 && self.mock_start.get() > 0 {
                self.paginate_mock();
                tries += 1;
                if let Some(pos) = find(self) {
                    self.list.scroll_to(pos, gtk::ListScrollFlags::NONE, None);
                    self.flash_later(pos);
                    return;
                }
            }
        }
        self.toast("The original message isn't loaded");
    }

    fn toast(&self, text: &str) {
        if let Some(state) = self.state.upgrade() {
            state.flash_toast(text);
        }
    }

    /// Ctrl+Shift+↑/↓: move the message selection.
    pub fn select_step(&self, delta: i32) {
        let positions: Vec<u32> = (0..self.store.n_items())
            .filter(|i| self.message_at(*i).is_some())
            .collect();
        if positions.is_empty() {
            return;
        }
        let next = match self.selected.get() {
            None => {
                if delta < 0 {
                    *positions.last().unwrap()
                } else {
                    positions[0]
                }
            }
            Some(current) => {
                let idx = positions
                    .iter()
                    .position(|p| *p == current)
                    .unwrap_or(positions.len() - 1) as i32;
                let next = (idx + delta).clamp(0, positions.len() as i32 - 1) as usize;
                positions[next]
            }
        };
        self.selected.set(Some(next));
        self.for_each_row(|row| {
            if row.imp().index.get() == next {
                row.add_css_class("selected");
            } else {
                row.remove_css_class("selected");
            }
        });
        self.list.scroll_to(next, gtk::ListScrollFlags::NONE, None);
    }

    /// Flash a row once the scroll has allocated it (rows are created lazily).
    fn flash_later(&self, pos: u32) {
        // Rows are created lazily by the scroll; retry once after the first
        // allocation so the highlight lands on the real row.
        for delay in [90u64, 350] {
            let weak_state = self.state.upgrade().map(|s| Rc::downgrade(&s));
            glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
                if let Some(state) = weak_state.as_ref().and_then(|w| w.upgrade())
                    && let Some(pane) = state.chat.borrow().clone()
                {
                    pane.flash_row(pos);
                }
            });
        }
    }

    fn rebuild_mock(&self) {
        let messages = self.mock_messages.borrow();
        let start = self.mock_start.get().min(messages.len());
        let tail = &messages[start..];
        let unread = self.mock_unread.get();
        let total = messages.len();
        let first_unread = if unread > 0 && (unread as usize) <= total {
            Some(total - unread as usize)
        } else {
            None
        };
        let local_unread = first_unread
            .and_then(|idx| idx.checked_sub(start))
            .map(|_| unread)
            .unwrap_or(0);
        let items = build_timeline(tail.to_vec(), local_unread);
        self.store.remove_all();
        self.store.extend_from_slice(&items);
    }

    fn paginate_mock(&self) {
        let start = self.mock_start.get();
        if start == 0 {
            return;
        }
        let anchor = self.distance_from_bottom();
        let new_start = start.saturating_sub(MOCK_PAGE);
        self.mock_start.set(new_start);
        self.rebuild_mock();
        let scroller = self.scroller.clone();
        glib::idle_add_local_once(move || {
            let adj2 = scroller.vadjustment();
            let value = (adj2.upper() - adj2.page_size() - anchor).max(0.0);
            adj2.set_value(value);
        });
        if new_start == 0 {
            self.toast("Beginning of the conversation");
        }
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

    /// Screenshot/bench helper: the last voice note's media id.
    pub fn last_voice_id(&self) -> Option<String> {
        for i in (0..self.store.n_items()).rev() {
            let Some(item) = self
                .store
                .item(i)
                .and_then(|o| o.downcast::<TimelineItem>().ok())
            else {
                continue;
            };
            let data = item.data();
            let Some(message) = &data.message else {
                continue;
            };
            let md = message.data();
            if md.media == MediaKind::Voice
                && let Some(id) = md.media_id.clone()
            {
                return Some(id);
            }
        }
        None
    }

    /// Screenshot/bench helper: scroll to the last voice note.
    pub fn scroll_to_last_voice(&self) {
        for i in (0..self.store.n_items()).rev() {
            let Some(item) = self
                .store
                .item(i)
                .and_then(|o| o.downcast::<TimelineItem>().ok())
            else {
                continue;
            };
            if item.data().message.as_ref().is_some_and(|m| {
                let md = m.data();
                md.media == MediaKind::Voice && md.media_id.is_some()
            }) {
                self.list.scroll_to(i, gtk::ListScrollFlags::NONE, None);
                return;
            }
        }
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
    let mut prev_ts: Option<i64> = None;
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
            prev_ts = None;
        }
        if Some(i) == first_unread_idx {
            items.push(TimelineItem::divider_accent("New messages"));
            prev_sender = None;
            prev_ts = None;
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
            prev_ts = None;
            continue;
        }
        let first = prev_sender.as_deref() != Some(d.sender.as_str())
            || prev_ts.is_none_or(|ts| !within_group_window(ts, d.ts));
        let last = match messages.get(i + 1) {
            Some(n) => {
                let nd = n.data();
                nd.sender != d.sender
                    || util::day_key(nd.ts) != day
                    || nd.is_me != d.is_me
                    || !within_group_window(d.ts, nd.ts)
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
        prev_ts = Some(d.ts);
    }
    if mock_read_marker_at_end() {
        // QA fixture: the server's fully-read marker sits at the newest event
        // (with only a hidden delivery report after it in a live room). The
        // divider must not render at the bottom with nothing below.
        items.push(TimelineItem::divider_accent("New messages"));
    }
    items
}

/// `BOOPLET_MOCK_CASE=read-marker-at-end` reproduces the live "New messages at
/// the bottom of the timeline" state in the mock backend.
fn mock_read_marker_at_end() -> bool {
    std::env::var("BOOPLET_MOCK_CASE").is_ok_and(|v| v == "read-marker-at-end")
}

// Keep gdk imported for the context-menu gesture wiring that follows in a later pass.
#[allow(dead_code)]
fn _keep(_: gdk::ModifierType, _: gio::ListStore) {}

#[cfg(test)]
mod tests {
    use super::unread_layout;

    /// `rows(i)` is true for a row that carries visible content; false for a
    /// divider and for the hidden delivery-report slots live rooms end with.
    fn layout(rows: &[bool], marker: Option<u32>, floor: Option<u32>) -> (bool, Option<u32>) {
        let out = unread_layout(rows.len() as u32, marker, floor, |i| rows[i as usize]);
        (out.server_marker, out.moved_to)
    }

    /// The reported live bug: the marker sits in front of a trailing hidden
    /// `com.beeper.message_send_status`, so "New messages" was the last visible
    /// row with nothing below it.
    #[test]
    fn read_marker_with_only_hidden_rows_after_it_is_not_drawn() {
        let rows = [true, true, false, false]; // msg, msg, marker, hidden
        assert_eq!(layout(&rows, Some(2), None), (false, None));
    }

    #[test]
    fn read_marker_before_a_visible_message_is_drawn() {
        let rows = [true, true, false, true]; // msg, msg, marker, msg
        assert_eq!(layout(&rows, Some(2), None), (true, None));
        // A marker at the very end of the vector has nothing after it either.
        assert_eq!(layout(&rows[..3], Some(2), None), (false, None));
    }

    /// Local (never-sent) read position: the stale server marker disappears
    /// and the divider follows the first row the user has not seen.
    #[test]
    fn local_read_floor_relocates_the_divider() {
        let rows = [true, true, false, true, true];
        assert_eq!(layout(&rows, Some(2), Some(3)), (false, Some(4)));
        // Reading to the newest row leaves no divider at all.
        assert_eq!(layout(&rows, Some(2), Some(4)), (false, None));
        // The old server marker is suppressed even when messages follow it.
        assert_eq!(layout(&rows, Some(0), Some(1)), (false, Some(3)));
    }

    /// The floor survives a store rebuild (mock back-pagination regenerates
    /// every TimelineItem; live edits replace rows), so the divider cannot
    /// reappear just because the widget pointer changed.
    #[test]
    fn read_floor_is_stable_across_row_rebuilds() {
        use crate::model::{MessageObject, MsgData, TimelineItem};

        let mut data = MsgData::text("Them", "hello", 1_700_000_000, false);
        data.id = 42;
        let first = TimelineItem::message(
            MessageObject::new(data.clone()),
            true,
            true,
            0,
            String::new(),
            true,
        );
        let floor = super::read_floor_of(&first).expect("message floor");

        let rebuilt = TimelineItem::message(
            MessageObject::new(data.clone()),
            true,
            true,
            0,
            String::new(),
            true,
        );
        assert!(super::read_floor_matches(&floor, &rebuilt));

        let mut moved = data;
        moved.ts += 1;
        let different = TimelineItem::message(
            MessageObject::new(moved),
            true,
            true,
            0,
            String::new(),
            true,
        );
        assert!(!super::read_floor_matches(&floor, &different));
    }
}
