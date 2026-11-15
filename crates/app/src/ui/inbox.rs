//! Inbox pane: header, filter chips, favourites strip and the virtualized chat list.

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model::{ChatSummary, Network, SendStatus};
use crate::paint::{self, Glyph};
use crate::state::{AppState, FilterKind, Space};
use crate::util;

// ---------------------------------------------------------------------------
// Inbox row
// ---------------------------------------------------------------------------

mod row_imp {
    use super::*;

    pub struct Parts {
        pub avatar: gtk::DrawingArea,
        pub badge: gtk::DrawingArea,
        pub name: gtk::Label,
        pub preview: gtk::Label,
        pub time: gtk::Label,
        pub pill: gtk::Label,
        pub dot: gtk::Label,
        pub ticks: gtk::Label,
        pub pin: gtk::DrawingArea,
        pub mute: gtk::DrawingArea,
        pub actions: gtk::Box,
        pub archive_btn: gtk::Button,
        pub archive_icon: gtk::DrawingArea,
        pub unarchive_icon: gtk::DrawingArea,
        pub pin_btn: gtk::Button,
        pub unread_bar: gtk::Box,
    }

    #[derive(Default)]
    pub struct InboxRow {
        pub parts: OnceCell<Parts>,
        pub chat: RefCell<Option<ChatSummary>>,
        pub state: RefCell<Option<std::rc::Weak<AppState>>>,
        pub archive_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub pin_handler: RefCell<Option<glib::SignalHandlerId>>,
        pub changed_handler: RefCell<Option<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for InboxRow {
        const NAME: &'static str = "BpInboxRow";
        type Type = super::InboxRow;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for InboxRow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_orientation(gtk::Orientation::Horizontal);
            obj.set_spacing(11);
            obj.add_css_class("bp-row");
            obj.set_halign(gtk::Align::Fill);

            let avatar = paint::chat_avatar(String::new(), 0, true, false, Vec::new(), 42, true);
            let avatar_overlay = gtk::Overlay::new();
            avatar_overlay.set_child(Some(&avatar));
            avatar_overlay.set_valign(gtk::Align::Center);
            let badge = paint::network_badge(Network::Sms, 15, Some(paint::surface()));
            badge.set_halign(gtk::Align::End);
            badge.set_valign(gtk::Align::End);
            avatar_overlay.add_overlay(&badge);
            avatar_overlay.set_valign(gtk::Align::Center);

            let name = gtk::Label::new(None);
            name.set_xalign(0.0);
            name.set_hexpand(true);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name.set_single_line_mode(true);
            name.add_css_class("bp-name");

            let pin = paint::icon_themed(Glyph::Bookmark, 12);
            let mute = paint::icon_themed(Glyph::BellOff, 12);
            pin.set_visible(false);
            mute.set_visible(false);

            let time = gtk::Label::new(None);
            time.add_css_class("bp-time");
            time.set_valign(gtk::Align::Center);

            let top = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            top.append(&name);
            top.append(&pin);
            top.append(&mute);
            top.append(&time);

            let preview = gtk::Label::new(None);
            preview.set_xalign(0.0);
            preview.set_hexpand(true);
            preview.set_ellipsize(gtk::pango::EllipsizeMode::End);
            preview.set_single_line_mode(true);
            preview.add_css_class("bp-preview");

            let ticks = gtk::Label::new(None);
            ticks.add_css_class("bp-tick");
            ticks.set_visible(false);

            let dot = gtk::Label::new(Some("●"));
            dot.add_css_class("bp-dot");
            dot.set_visible(false);
            dot.set_valign(gtk::Align::Center);

            let pill = gtk::Label::new(None);
            pill.add_css_class("bp-pill");
            pill.set_visible(false);
            pill.set_valign(gtk::Align::Center);

            let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 5);
            bottom.append(&preview);
            bottom.append(&ticks);
            bottom.append(&dot);
            bottom.append(&pill);

            let content = gtk::Box::new(gtk::Orientation::Vertical, 3);
            content.set_hexpand(true);
            content.set_valign(gtk::Align::Center);
            content.append(&top);
            content.append(&bottom);

            let main = gtk::Box::new(gtk::Orientation::Horizontal, 11);
            main.append(&avatar_overlay);
            main.append(&content);

            // hover actions overlay
            let archive_icon = paint::icon_themed(Glyph::Archive, 17);
            let unarchive_icon = paint::icon_themed(Glyph::Inbox, 17);
            let archive_btn = gtk::Button::new();
            archive_btn.add_css_class("bp-rowaction");
            archive_btn.set_child(Some(&archive_icon));
            archive_btn.set_tooltip_text(Some("Archive"));

            let pin_btn = gtk::Button::new();
            pin_btn.add_css_class("bp-rowaction");
            pin_btn.set_child(Some(&paint::icon_themed(Glyph::Bookmark, 17)));
            pin_btn.set_tooltip_text(Some("Pin"));

            let actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            actions.add_css_class("bp-rowactions");
            actions.append(&archive_btn);
            actions.append(&pin_btn);
            actions.set_halign(gtk::Align::End);
            actions.set_valign(gtk::Align::Center);
            actions.set_can_target(false);

            let overlay = gtk::Overlay::new();
            overlay.set_child(Some(&main));
            overlay.add_overlay(&actions);

            gtk::prelude::BoxExt::append(&*obj, &overlay);

            // reveal actions on hover without changing row width
            let motion = gtk::EventControllerMotion::new();
            let weak = obj.downgrade();
            motion.connect_enter(move |_, _, _| {
                if let Some(obj) = weak.upgrade() {
                    obj.add_css_class("hovered");
                    obj.imp().parts.get().unwrap().actions.set_can_target(true);
                }
            });
            let weak = obj.downgrade();
            motion.connect_leave(move |_| {
                if let Some(obj) = weak.upgrade() {
                    obj.remove_css_class("hovered");
                    obj.imp().parts.get().unwrap().actions.set_can_target(false);
                }
            });
            obj.add_controller(motion);

            // middle-click archives
            let click = gtk::GestureClick::new();
            click.set_button(2);
            let weak = obj.downgrade();
            click.connect_released(move |_, _, _, _| {
                if let Some(obj) = weak.upgrade() {
                    let imp = obj.imp();
                    let chat = imp.chat.borrow().clone();
                    let state = imp.state.borrow().as_ref().and_then(|w| w.upgrade());
                    if let (Some(chat), Some(state)) = (chat, state) {
                        state.toggle_archive(&chat);
                    }
                }
            });
            obj.add_controller(click);

            let unread_bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
            unread_bar.set_width_request(3);
            unread_bar.add_css_class("bp-unreadbar");
            unread_bar.set_visible(false);
            gtk::prelude::BoxExt::prepend(&*obj, &unread_bar);

            let _ = self.parts.set(Parts {
                avatar,
                badge,
                name,
                preview,
                time,
                pill,
                dot,
                ticks,
                pin,
                mute,
                actions,
                archive_btn,
                archive_icon,
                unarchive_icon,
                pin_btn,
                unread_bar,
            });
        }
    }

    impl WidgetImpl for InboxRow {}
    impl BoxImpl for InboxRow {}
}

glib::wrapper! {
    pub struct InboxRow(ObjectSubclass<row_imp::InboxRow>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl InboxRow {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn parts(&self) -> &row_imp::Parts {
        self.imp().parts.get().expect("row parts")
    }

    pub fn bind(&self, chat: &ChatSummary, state: &Rc<AppState>) {
        let imp = self.imp();
        let parts = self.parts();
        let d = chat.data();
        let self_ref = self.clone();

        parts.name.set_label(&d.name);
        // A room with no real message has no time to show (it sorts last).
        parts.time.set_label(&if d.ts > 0 {
            util::relative_time(d.ts, util::now_secs())
        } else {
            String::new()
        });

        // preview markup (mentions highlighted)
        let preview_class = if d.draft {
            "bp-preview draft"
        } else {
            "bp-preview"
        };
        parts
            .preview
            .set_css_classes(&preview_class.split(' ').collect::<Vec<_>>());
        let markup = highlight_mentions(&d.preview);
        parts.preview.set_markup(&markup);

        // status ticks for our own last message
        let (tick_text, tick_class) = match d.send_status {
            SendStatus::None => ("", ""),
            SendStatus::Sending => ("⋯", "sending"),
            SendStatus::Sent => ("✓", "sent"),
            SendStatus::Delivered => ("✓✓", "delivered"),
            SendStatus::Read => ("✓✓", "read"),
            SendStatus::Failed => ("!", "failed"),
        };
        parts.ticks.set_label(tick_text);
        parts.ticks.set_css_classes(&["bp-tick", tick_class]);
        parts.ticks.set_visible(!tick_text.is_empty());

        // unread indicator. Muted chats never show a count pill: ux-spec §3.4
        // asks for a single quiet grey dot (mentions included) and no noise.
        parts.pill.set_visible(false);
        parts.dot.set_visible(false);
        parts.dot.remove_css_class("unread");
        parts.dot.remove_css_class("mention");
        parts.pill.remove_css_class("muted");
        if d.muted && d.unread > 0 {
            parts.dot.add_css_class("mention");
            parts.dot.set_visible(true);
        } else if d.unread > 1 {
            parts.pill.set_label(&d.unread.to_string());
            parts.pill.set_visible(true);
        } else if d.unread == 1 {
            parts.dot.add_css_class("unread");
            parts.dot.set_visible(true);
        } else if d.mention {
            parts.dot.add_css_class("mention");
            parts.dot.set_visible(true);
        }

        // state classes
        let mut classes = vec!["bp-row"];
        if d.unread > 0 {
            classes.push("unread");
        }
        if d.muted {
            classes.push("muted");
        }
        if d.pinned || d.favorite {
            classes.push("pinned");
        }
        if !d.is_dm {
            classes.push("group");
        }
        let selected = state
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| c.data().id == d.id)
            .unwrap_or(false);
        if selected {
            classes.push("selected");
        }
        self.set_css_classes(&classes);

        parts.pin.set_visible(d.pinned);
        parts.mute.set_visible(d.muted);
        parts.unread_bar.set_visible(d.unread > 0 && !d.muted);

        // avatar + network badge (real avatars load lazily; initials until then)
        let label = d.avatar_label.clone();
        let seed = d.avatar_seed;
        let is_dm = d.is_dm;
        let phone = d.avatar_phone;
        let members = d.member_names.clone();
        let avatar_key = d.avatar_url.as_ref().map(|mxc| {
            state.ensure_avatar(mxc, 42);
            format!("avatar:{mxc}@84")
        });
        let textures = state.textures.clone();
        parts.avatar.set_draw_func(move |_a, cr, w, h| {
            let s = w.min(h) as f64;
            if let Some(key) = &avatar_key
                && let Some(texture) = textures.borrow_mut().get(key)
            {
                paint::draw_texture_cover(cr, 0.0, 0.0, s, s, texture, s / 2.0);
                return;
            }
            paint::draw_chat_avatar(cr, s, &label, seed, is_dm, phone, &members, true);
        });

        let network = d.network;
        parts.badge.set_draw_func(move |_a, cr, w, h| {
            paint::draw_network_badge(cr, w.min(h) as f64, network, Some(paint::surface()), false);
        });

        // per-bind actions
        if let Some(id) = imp.archive_handler.borrow_mut().take() {
            parts.archive_btn.disconnect(id);
        }
        // Archive / Move to Inbox: the same affordance flips direction with the
        // row's space, so the Archive view is not a dead end.
        parts.archive_btn.set_child(Some(if d.archived {
            &parts.unarchive_icon
        } else {
            &parts.archive_icon
        }));
        parts.archive_btn.set_tooltip_text(Some(if d.archived {
            "Move to Inbox  ·  Ctrl+E"
        } else {
            "Archive  ·  Ctrl+E"
        }));
        let (chat_c, state_c) = (chat.clone(), state.clone());
        let id = parts.archive_btn.connect_clicked(move |_| {
            state_c.toggle_archive(&chat_c);
        });
        *imp.archive_handler.borrow_mut() = Some(id);

        // Hover actions are Inbox-only apart from the unarchive action.
        parts.pin_btn.set_visible(!d.archived);

        if let Some(id) = imp.pin_handler.borrow_mut().take() {
            parts.pin_btn.disconnect(id);
        }
        let (chat_p, state_p) = (chat.clone(), state.clone());
        let id = parts.pin_btn.connect_clicked(move |_| {
            state_p.toggle_pin(&chat_p);
        });
        *imp.pin_handler.borrow_mut() = Some(id);

        *imp.chat.borrow_mut() = Some(chat.clone());
        *imp.state.borrow_mut() = Some(Rc::downgrade(state));

        // Refresh in place when the row's chat data changes. ListView keeps a
        // widget with its item on reorder, so an items-changed signal alone can
        // leave stale labels after a send/mute/read change.
        if let Some(id) = imp.changed_handler.borrow_mut().take() {
            chat.disconnect(id);
        }
        let weak_row = self.downgrade();
        let chat_c = chat.clone();
        let state_c = state.clone();
        let id = chat.connect_local("changed", false, move |_| {
            if let Some(row) = weak_row.upgrade() {
                row.bind(&chat_c, &state_c);
            }
            None
        });
        *imp.changed_handler.borrow_mut() = Some(id);
        let _ = self_ref;
    }

    pub fn unbind(&self) {
        let imp = self.imp();
        if let Some(id) = imp.archive_handler.borrow_mut().take() {
            self.parts().archive_btn.disconnect(id);
        }
        if let Some(id) = imp.pin_handler.borrow_mut().take() {
            self.parts().pin_btn.disconnect(id);
        }
        if let Some(id) = imp.changed_handler.borrow_mut().take() {
            if let Some(chat) = imp.chat.borrow().as_ref() {
                chat.disconnect(id);
            }
        }
        *imp.chat.borrow_mut() = None;
    }
}

impl Default for InboxRow {
    fn default() -> Self {
        Self::new()
    }
}

fn highlight_mentions(text: &str) -> String {
    let escaped = glib::markup_escape_text(text);
    let s = escaped.replace(
        "@you",
        "<span weight=\"bold\" foreground=\"#8b8cf7\">@you</span>",
    );
    // single label, no wrapping: keep markup valid
    s.to_string()
}

// ---------------------------------------------------------------------------
// Fixed-width pane container
// ---------------------------------------------------------------------------

mod fixed_imp {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct FixedWidth {
        pub child: RefCell<Option<gtk::Widget>>,
        pub width: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FixedWidth {
        const NAME: &'static str = "BpFixedWidth";
        type Type = super::FixedWidth;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for FixedWidth {
        fn dispose(&self) {
            if let Some(child) = self.child.borrow_mut().take() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for FixedWidth {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                // Minimum *and* natural are the requested width: no child can
                // make the pane wider than this.
                let w = self.width.get();
                (w, w, -1, -1)
            } else if let Some(child) = self.child.borrow().as_ref() {
                child.measure(orientation, for_size)
            } else {
                (0, 0, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.child.borrow().as_ref() {
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    pub struct FixedWidth(ObjectSubclass<fixed_imp::FixedWidth>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl FixedWidth {
    fn new(width: i32, child: &impl IsA<gtk::Widget>) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().width.set(width);
        let child = child.clone().upcast::<gtk::Widget>();
        child.set_parent(&obj);
        obj.imp().child.replace(Some(child));
        obj
    }

    fn set_width(&self, width: i32) {
        self.imp().width.set(width);
        self.queue_resize();
    }

    fn width(&self) -> i32 {
        self.imp().width.get()
    }
}

// ---------------------------------------------------------------------------
// Inbox pane
// ---------------------------------------------------------------------------

pub struct InboxPane {
    pub root: gtk::Box,
    pub search_btn: gtk::Button,
    pub compose_btn: gtk::Button,
    /// Caps both the minimum and natural width (spec §12.2: 360 default,
    /// 260–480 via the splitter in the shell).
    fixed: FixedWidth,
    title: gtk::Label,
    net_icon: gtk::Box,
    clear_filter: gtk::Button,
    count: gtk::Label,
    chips: gtk::Box,
    favorites: gtk::Box,
    favorites_revealer: gtk::Revealer,
    list_view: gtk::ListView,
    selection: gtk::SingleSelection,
    scroller: gtk::ScrolledWindow,
    stack: gtk::Stack,
    model: gtk::SortListModel,
    state: Rc<AppState>,
    alert: gtk::Revealer,
    alert_label: gtk::Label,
    alert_action: gtk::Button,
    alert_close: gtk::Button,
    alert_account: RefCell<Option<crate::model::AccountData>>,
}

impl InboxPane {
    pub fn new(state: &Rc<AppState>) -> Rc<InboxPane> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("bp-inbox");
        // Spec §12.2: 360 px default. A fixed-width container caps the pane's
        // *natural* width as well as its minimum, so previews, the favourites
        // strip or a long attention banner can never grow the pane and squeeze
        // the chat.
        root.set_width_request(360);
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inner.set_vexpand(true);
        inner.set_hexpand(true);
        let fixed = FixedWidth::new(360, &inner);
        fixed.set_vexpand(true);
        root.append(&fixed);

        // ---- header ------------------------------------------------------
        let header = gtk::Box::new(gtk::Orientation::Vertical, 0);
        header.add_css_class("bp-inbox-header");

        let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title_row.set_margin_top(14);
        title_row.set_margin_bottom(10);
        title_row.set_margin_start(16);
        title_row.set_margin_end(12);

        let title = gtk::Label::new(Some("Inbox"));
        title.add_css_class("bp-pane-title");
        let chevron = paint::icon_themed(Glyph::ChevronDown, 14);

        // shown only while a network filter is active
        let net_icon = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        net_icon.set_valign(gtk::Align::Center);
        net_icon.set_visible(false);

        let clear_filter = paint::icon_button(Glyph::Close, 11, "Clear network filter");
        clear_filter.add_css_class("bp-clearfilter");
        clear_filter.set_visible(false);

        let count = gtk::Label::new(None);
        count.add_css_class("bp-count");

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let search_btn = paint::icon_button(Glyph::Search, 17, "Search  ·  Ctrl+K");
        let compose_btn = paint::icon_button(Glyph::Plus, 17, "New chat  ·  Ctrl+N");

        title_row.append(&net_icon);
        title_row.append(&title);
        title_row.append(&chevron);
        title_row.append(&clear_filter);
        title_row.append(&count);
        title_row.append(&spacer);
        title_row.append(&search_btn);
        title_row.append(&compose_btn);

        // filter chips
        let chips = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        chips.set_margin_start(14);
        chips.set_margin_end(14);
        chips.set_margin_bottom(10);
        chips.add_css_class("bp-chips");
        let chip_state = state.clone();
        let mut group: Option<gtk::ToggleButton> = None;
        for (kind, label) in [
            (FilterKind::All, "All"),
            (FilterKind::Unread, "Unread"),
            (FilterKind::Dms, "DMs"),
            (FilterKind::Groups, "Groups"),
        ] {
            let b = gtk::ToggleButton::with_label(label);
            b.add_css_class("bp-chip");
            if let Some(g) = &group {
                b.set_group(Some(g));
            } else {
                group = Some(b.clone());
                b.set_active(true);
            }
            let st = chip_state.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    st.set_kind(kind);
                }
            });
            chips.append(&b);
        }

        // favourites strip
        let favorites = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        favorites.set_margin_start(14);
        favorites.set_margin_end(14);
        favorites.set_margin_bottom(10);
        favorites.set_valign(gtk::Align::Center);
        let fav_scroll = gtk::ScrolledWindow::new();
        fav_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        fav_scroll.set_child(Some(&favorites));
        fav_scroll.set_propagate_natural_height(true);
        fav_scroll.set_has_frame(false);
        fav_scroll.add_css_class("bp-favscroll");
        let favorites_revealer = gtk::Revealer::new();
        favorites_revealer.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        favorites_revealer.set_transition_duration(180);
        favorites_revealer.set_child(Some(&fav_scroll));
        favorites_revealer.set_reveal_child(true);

        header.append(&title_row);
        header.append(&chips);
        header.append(&favorites_revealer);
        inner.append(&header);

        // ---- account attention banner ------------------------------------
        let alert_box = gtk::Box::new(gtk::Orientation::Horizontal, 9);
        alert_box.add_css_class("bp-alert");
        let alert_icon = paint::icon_themed(Glyph::Info, 15);
        alert_icon.set_valign(gtk::Align::Start);
        alert_icon.set_margin_top(2);
        let alert_label = gtk::Label::new(None);
        alert_label.add_css_class("bp-alert-text");
        alert_label.set_wrap(true);
        alert_label.set_xalign(0.0);
        alert_label.set_hexpand(true);
        // Wrap within the pane: do not report the unwrapped line as the label's
        // natural width, which used to inflate the whole inbox to ~634 px.
        alert_label.set_natural_wrap_mode(gtk::NaturalWrapMode::None);
        alert_label.set_max_width_chars(30);
        let alert_side = gtk::Box::new(gtk::Orientation::Vertical, 5);
        alert_side.set_valign(gtk::Align::Center);
        let alert_action = gtk::Button::with_label("Reconnect");
        alert_action.add_css_class("bp-alert-action");
        let alert_close = paint::icon_button(Glyph::Close, 11, "Dismiss");
        alert_close.add_css_class("bp-alert-close");
        alert_side.append(&alert_action);
        alert_box.append(&alert_icon);
        alert_box.append(&alert_label);
        alert_box.append(&alert_side);
        alert_box.append(&alert_close);
        let alert = gtk::Revealer::new();
        alert.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        alert.set_transition_duration(160);
        alert.set_child(Some(&alert_box));
        alert.set_reveal_child(false);
        inner.append(&alert);

        // ---- list --------------------------------------------------------
        let factory = gtk::SignalListItemFactory::new();
        let f_state = state.clone();
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = InboxRow::new();
            item.set_child(Some(&row));
        });
        let f_state2 = f_state.clone();
        factory.connect_bind(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(row) = item.child().and_then(|c| c.downcast::<InboxRow>().ok()) else {
                return;
            };
            let Some(chat) = item.item().and_then(|o| o.downcast::<ChatSummary>().ok()) else {
                return;
            };
            row.bind(&chat, &f_state2);
        });
        factory.connect_unbind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            if let Some(row) = item.child().and_then(|c| c.downcast::<InboxRow>().ok()) {
                row.unbind();
            }
        });

        // SingleSelection (not NoSelection): the list must own a focus row so
        // Up/Down/PageUp/PageDown/Home/End work and `activate` fires on Enter.
        // It is kept in sync with the open chat from `set_selected`.
        let selection = gtk::SingleSelection::new(Some(state.sort_model.clone()));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        let list_view = gtk::ListView::new(Some(selection.clone()), Some(factory));
        list_view.add_css_class("bp-list");
        list_view.set_single_click_activate(true);
        let lv_state = state.clone();
        list_view.connect_activate(move |lv, pos| {
            if let Some(obj) = lv.model().and_then(|m| m.item(pos)) {
                if let Some(chat) = obj.downcast_ref::<ChatSummary>() {
                    lv_state.open_chat(chat);
                }
            }
        });

        // Typing while the list has keyboard focus goes to the composer (the
        // list is reachable with Ctrl+0 / Tab; a click on a row leaves no caret
        // anywhere else). Arrows/PageUp/PageDown/Home/End/Enter stay with the
        // list.
        {
            let st = state.clone();
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            keys.connect_key_pressed(move |_, key, _, mods| {
                if mods.intersects(
                    gtk::gdk::ModifierType::CONTROL_MASK
                        | gtk::gdk::ModifierType::ALT_MASK
                        | gtk::gdk::ModifierType::SUPER_MASK,
                ) {
                    return glib::Propagation::Proceed;
                }
                let Some(chat) = st.chat.borrow().clone() else {
                    return glib::Propagation::Proceed;
                };
                if key == gtk::gdk::Key::BackSpace {
                    chat.composer.delete_last_char();
                    chat.composer.focus();
                    return glib::Propagation::Stop;
                }
                if let Some(ch) = key.to_unicode()
                    && !ch.is_control()
                {
                    chat.composer.focus();
                    chat.composer.insert_text(&ch.to_string());
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            list_view.add_controller(keys);
        }

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&list_view));
        scroller.set_vexpand(true);

        // empty state
        let empty = gtk::Box::new(gtk::Orientation::Vertical, 10);
        empty.set_valign(gtk::Align::Center);
        empty.set_halign(gtk::Align::Center);
        empty.add_css_class("bp-empty");
        let empty_icon = paint::icon(Glyph::Spark, 40, paint::INK, 0.75);
        empty_icon.set_halign(gtk::Align::Center);
        let empty_title = gtk::Label::new(Some("You're all caught up"));
        empty_title.add_css_class("bp-empty-title");
        let empty_sub = gtk::Label::new(Some("Nothing here needs your attention."));
        empty_sub.add_css_class("bp-empty-sub");
        empty.append(&empty_icon);
        empty.append(&empty_title);
        empty.append(&empty_sub);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(140);
        stack.add_named(&scroller, Some("list"));
        stack.add_named(&empty, Some("empty"));
        stack.set_vexpand(true);

        inner.append(&stack);

        let pane = Rc::new(InboxPane {
            root,
            search_btn,
            compose_btn,
            fixed: fixed.clone(),
            title,
            net_icon,
            clear_filter,
            count,
            chips,
            favorites,
            favorites_revealer,
            list_view,
            selection,
            scroller: scroller.clone(),
            stack,
            model: state.sort_model.clone(),
            state: state.clone(),
            alert,
            alert_label,
            alert_action,
            alert_close,
            alert_account: RefCell::new(None),
        });

        pane.rebuild_favorites();
        pane.refresh_alerts();

        {
            let weak_pane = Rc::downgrade(&pane);
            let weak_state = Rc::downgrade(state);
            pane.alert_action.connect_clicked(move |_| {
                let Some(pane) = weak_pane.upgrade() else {
                    return;
                };
                let Some(account) = pane.alert_account.borrow().clone() else {
                    return;
                };
                let Some(state) = weak_state.upgrade() else {
                    return;
                };
                match account.action() {
                    Some(crate::model::UserAction::Reconnect)
                        if state.backend.provisioner().is_some() =>
                    {
                        crate::ui::wizard::open(
                            &state,
                            Some(account.network),
                            Some(account.login_id.clone()),
                        );
                    }
                    Some(crate::model::UserAction::Restart) => {
                        state.flash_toast(if state.backend.is_live() {
                            "Restart is disabled in the read-only build"
                        } else {
                            "Bridge restart requested (mock)"
                        });
                    }
                    Some(crate::model::UserAction::OpenNative) => {
                        state.flash_toast(
                            "Open the native app on your phone to finish reconnecting",
                        );
                    }
                    _ => crate::ui::accounts::open(&state),
                }
            });
        }
        {
            let weak_pane = Rc::downgrade(&pane);
            let weak_state = Rc::downgrade(state);
            pane.alert_close.connect_clicked(move |_| {
                let Some(pane) = weak_pane.upgrade() else {
                    return;
                };
                let Some(account) = pane.alert_account.borrow().clone() else {
                    return;
                };
                if let Some(state) = weak_state.upgrade() {
                    state.dismiss_alert(&account);
                }
            });
        }

        {
            let st = state.clone();
            let pane_weak = Rc::downgrade(&pane);
            pane.clear_filter.connect_clicked(move |_| {
                st.set_network(None);
                if let Some(p) = pane_weak.upgrade() {
                    p.refresh_header();
                }
            });
        }
        pane.refresh_header();

        // keep the empty state honest: items_changed does not fire for a model
        // that was already empty when bound, and space/filter changes that leave
        // it at zero items produce no signal at all.
        let pane_weak = Rc::downgrade(&pane);
        pane.model.connect_items_changed(move |_, _, _, _| {
            if let Some(pane) = pane_weak.upgrade() {
                pane.update_empty();
            }
        });
        pane.update_empty();

        pane
    }

    /// Switch the list stack to the empty state whenever the filtered model has
    /// no rows. Called on bind, every items-changed and every space/filter change.
    pub fn update_empty(&self) {
        let empty = self.model.n_items() == 0;
        self.stack
            .set_visible_child_name(if empty { "empty" } else { "list" });
    }

    /// Show the inline banner for the account that most needs attention.
    pub fn refresh_alerts(&self) {
        if self.state.space.get() != Space::Inbox {
            self.alert.set_reveal_child(false);
            return;
        }
        let Some(account) = self.state.attention_account() else {
            self.alert.set_reveal_child(false);
            *self.alert_account.borrow_mut() = None;
            return;
        };
        let line = crate::ui::accounts::attention_line(&account);
        let markup = format!(
            "<b>{}</b>\n<span size=\"small\">{}</span>",
            gtk::glib::markup_escape_text(&line),
            gtk::glib::markup_escape_text(
                &account
                    .message
                    .clone()
                    .unwrap_or_else(|| account.state.description().to_owned())
            )
        );
        self.alert_label.set_markup(&markup);
        self.alert_action
            .set_label(account.action().map(|a| a.label()).unwrap_or("Details"));
        if let Some(child) = self.alert.child() {
            child.remove_css_class("error");
            child.remove_css_class("warn");
            child.add_css_class(if account.state.needs_attention() {
                "error"
            } else {
                "warn"
            });
        }
        *self.alert_account.borrow_mut() = Some(account);
        self.alert.set_reveal_child(true);
    }

    pub fn update_counts(&self, counts: &crate::state::Counts) {
        let space = self.state.space.get();
        let mut unread = match space {
            Space::Inbox => counts.inbox,
            Space::Archive => counts.archive,
            Space::LowPriority => counts.low,
        };
        if let Some(net) = self.state.network.get() {
            if let Some(idx) = Network::ALL.iter().position(|n| *n == net) {
                // The header count is the active space filtered down to the
                // selected network, not a separate total.
                unread = counts.network_for(space)[idx];
            }
        }
        if unread > 0 {
            self.count.set_label(&format!("{unread}"));
            self.count.set_visible(true);
        } else {
            self.count.set_visible(false);
        }
    }

    pub fn on_space_changed(&self, space: Space) {
        self.refresh_header();
        self.favorites_revealer
            .set_reveal_child(space == Space::Inbox);
        self.chips.set_visible(space == Space::Inbox);
        self.update_empty();
        self.rebuild_favorites();
    }

    pub fn set_network_filter(&self, _network: Option<Network>) {
        self.rebuild_favorites();
        self.refresh_header();
        self.update_empty();
    }

    /// Title area reflects both the space and the active network filter.
    fn refresh_header(&self) {
        let net = self.state.network.get();
        let space = self.state.space.get();
        while let Some(child) = self.net_icon.first_child() {
            self.net_icon.remove(&child);
        }
        if let Some(n) = net {
            let badge = paint::network_badge(n, 17, None);
            self.net_icon.append(&badge);
            self.net_icon.set_visible(true);
            self.clear_filter.set_visible(true);
            self.title.set_label(n.label());
            self.title.remove_css_class("bp-pane-title-wide");
        } else {
            self.net_icon.set_visible(false);
            self.clear_filter.set_visible(false);
            self.title.set_label(space.title());
        }
    }

    pub fn set_selected(&self, id: Option<String>) {
        // Keep the selection model in step with the open chat, then restyle the
        // live rows. Re-running the filter (the old behaviour) does not rebind
        // recycled rows, which left several rows carrying `.selected`.
        let mut position = gtk::INVALID_LIST_POSITION;
        if let Some(id) = id.as_deref() {
            for i in 0..self.model.n_items() {
                let is_it = self
                    .model
                    .item(i)
                    .and_then(|o| o.downcast::<ChatSummary>().ok())
                    .is_some_and(|c| c.data().id == id);
                if is_it {
                    position = i;
                    break;
                }
            }
        }
        if position == gtk::INVALID_LIST_POSITION {
            self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        } else {
            self.selection.set_selected(position);
        }
        self.restyle_selection();
    }

    /// Toggle `.selected` on the live rows without rebinding the model.
    fn restyle_selection(&self) {
        let current = self
            .state
            .current_chat
            .borrow()
            .as_ref()
            .map(|c| c.data().id.clone());
        fn walk(widget: &gtk::Widget, current: &Option<String>) {
            if let Some(row) = widget.downcast_ref::<InboxRow>() {
                let selected = row
                    .imp()
                    .chat
                    .borrow()
                    .as_ref()
                    .is_some_and(|c| Some(c.data().id.clone()) == *current);
                if selected {
                    row.add_css_class("selected");
                } else {
                    row.remove_css_class("selected");
                }
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                walk(&c, current);
                child = c.next_sibling();
            }
        }
        walk(self.list_view.upcast_ref::<gtk::Widget>(), &current);
    }

    /// Move the keyboard cursor and open the row on Enter (ListView does the
    /// former itself when focused; this is used by the shell shortcut).
    pub fn focus_list(&self) {
        self.list_view.grab_focus();
        if self.selection.selected() == gtk::INVALID_LIST_POSITION
            && let Some(current) = self.state.current_chat_snapshot()
            && let Some(i) = (0..self.model.n_items()).find(|i| {
                self.model
                    .item(*i)
                    .and_then(|o| o.downcast::<ChatSummary>().ok())
                    .is_some_and(|c| c.data().id == current.data().id)
            })
        {
            self.selection.set_selected(i);
        }
    }

    pub fn refresh_favorites(&self) {
        self.rebuild_favorites();
    }

    fn rebuild_favorites(&self) {
        while let Some(child) = self.favorites.first_child() {
            self.favorites.remove(&child);
        }
        if self.state.space.get() != Space::Inbox || self.state.network.get().is_some() {
            self.favorites.set_visible(false);
            return;
        }
        let mut favs: Vec<ChatSummary> = Vec::new();
        for i in 0..self.state.store.n_items() {
            if let Some(chat) = self
                .state
                .store
                .item(i)
                .and_then(|o| o.downcast::<ChatSummary>().ok())
            {
                let d = chat.data();
                if !d.hidden && (d.favorite || d.pinned) && !d.archived && !d.low_priority {
                    favs.push(chat.clone());
                }
            }
        }
        favs.sort_by_key(|c| -c.data().ts);
        favs.truncate(9);
        self.favorites.set_visible(!favs.is_empty());
        for chat in favs {
            let d = chat.data();
            let btn = gtk::Button::new();
            btn.add_css_class("bp-fav");
            btn.set_tooltip_text(Some(&d.name));
            let inner = gtk::Box::new(gtk::Orientation::Vertical, 4);
            inner.set_halign(gtk::Align::Center);
            let av = paint::chat_avatar(
                d.avatar_label.clone(),
                d.avatar_seed,
                d.is_dm,
                d.avatar_phone,
                d.member_names.clone(),
                40,
                false,
            );
            av.set_halign(gtk::Align::Center);
            let label = gtk::Label::new(Some(&d.name.split_whitespace().next().unwrap_or(&d.name)));
            label.add_css_class("bp-fav-name");
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(7);
            inner.append(&av);
            inner.append(&label);
            btn.set_child(Some(&inner));
            if d.unread > 0 {
                btn.add_css_class("unread");
            }
            let weak = Rc::downgrade(&self.state);
            let c = chat.clone();
            btn.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.open_chat(&c);
                }
            });
            self.favorites.append(&btn);
        }
    }

    /// Resize the pane from the shell's splitter. Clamped to the spec range so
    /// a drag can never squeeze the chat below its 300 px minimum.
    pub fn set_width(&self, width: i32) {
        let width = width.clamp(260, 480);
        self.root.set_width_request(width);
        self.fixed.set_width(width);
    }

    pub fn width(&self) -> i32 {
        self.fixed.width()
    }

    pub fn queue_draw(&self) {
        self.list_view.queue_draw();
    }

    pub fn list_view(&self) -> &gtk::ListView {
        &self.list_view
    }

    pub fn scroller(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }
}
