//! Quick switcher (Ctrl+K): modal search over every chat.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::model::ChatSummary;
use crate::paint::{self, Glyph};
use crate::state::AppState;
use crate::util;

pub struct QuickSwitcher {
    pub root: gtk::Box,
    entry: gtk::SearchEntry,
    list: gtk::ListView,
    model: gtk::FilterListModel,
    empty: gtk::Label,
    state: Rc<AppState>,
    visible: RefCell<bool>,
}

impl QuickSwitcher {
    pub fn new(state: &Rc<AppState>) -> Rc<QuickSwitcher> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("bp-scrim");
        root.set_visible(false);
        root.set_halign(gtk::Align::Fill);
        root.set_valign(gtk::Align::Fill);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
        card.add_css_class("bp-quickcard");
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Start);
        card.set_margin_top(84);
        card.set_width_request(620);

        let entry = gtk::SearchEntry::new();
        entry.add_css_class("bp-quickentry");
        entry.set_placeholder_text(Some("Search chats and people…"));
        entry.set_margin_top(6);
        entry.set_margin_bottom(6);
        entry.set_margin_start(6);
        entry.set_margin_end(6);

        // Use the live incremental model, not a snapshot, so Ctrl+K sees rooms
        // that arrived after startup. Hidden infrastructure rooms never match.
        let filter = gtk::CustomFilter::new(|obj| {
            obj.downcast_ref::<ChatSummary>()
                .map(|c| !c.data().hidden)
                .unwrap_or(false)
        });
        let filter_model =
            gtk::FilterListModel::new(Some(state.store.clone()), Some(filter.clone()));
        let sorter = gtk::CustomSorter::new(|a, b| {
            let (Some(a), Some(b)) = (
                a.downcast_ref::<ChatSummary>(),
                b.downcast_ref::<ChatSummary>(),
            ) else {
                return gtk::Ordering::Equal;
            };
            match b.data().ts.cmp(&a.data().ts) {
                std::cmp::Ordering::Less => gtk::Ordering::Smaller,
                std::cmp::Ordering::Equal => gtk::Ordering::Equal,
                std::cmp::Ordering::Greater => gtk::Ordering::Larger,
            }
        });
        let sorted = gtk::SortListModel::new(Some(filter_model.clone()), Some(sorter));

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.set_margin_top(5);
            row.set_margin_bottom(5);
            row.set_margin_start(10);
            row.set_margin_end(10);
            row.add_css_class("bp-quickrow");

            let avatar = paint::chat_avatar(String::new(), 0, true, false, Vec::new(), 28, false);
            avatar.add_css_class("quick-avatar");

            let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
            texts.set_hexpand(true);
            let name = gtk::Label::new(None);
            name.set_xalign(0.0);
            name.add_css_class("bp-quickname");
            let meta = gtk::Label::new(None);
            meta.set_xalign(0.0);
            meta.add_css_class("bp-quickmeta");
            texts.append(&name);
            texts.append(&meta);

            let time = gtk::Label::new(None);
            time.add_css_class("bp-time");

            row.append(&avatar);
            row.append(&texts);
            row.append(&time);
            item.set_child(Some(&row));
        });

        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let Some(row) = item.child().and_then(|c| c.downcast::<gtk::Box>().ok()) else {
                return;
            };
            let Some(chat) = item.item().and_then(|o| o.downcast::<ChatSummary>().ok()) else {
                return;
            };
            let d = chat.data();
            if let Some(avatar) = row
                .first_child()
                .and_then(|c| c.downcast::<gtk::DrawingArea>().ok())
            {
                let label = d.avatar_label.clone();
                let seed = d.avatar_seed;
                let is_dm = d.is_dm;
                let phone = d.avatar_phone;
                let members = d.member_names.clone();
                avatar.set_draw_func(move |_a, cr, w, h| {
                    paint::draw_chat_avatar(
                        cr,
                        w.min(h) as f64,
                        &label,
                        seed,
                        is_dm,
                        phone,
                        &members,
                        false,
                    );
                });
            }
            if let Some(texts) = row
                .first_child()
                .and_then(|c| c.next_sibling())
                .and_then(|c| c.downcast::<gtk::Box>().ok())
            {
                if let Some(name) = texts
                    .first_child()
                    .and_then(|c| c.downcast::<gtk::Label>().ok())
                {
                    name.set_label(&d.name);
                }
                if let Some(meta) = texts
                    .first_child()
                    .and_then(|c| c.next_sibling())
                    .and_then(|c| c.downcast::<gtk::Label>().ok())
                {
                    meta.set_label(&format!(
                        "{} · {}",
                        d.network.label(),
                        if d.is_dm {
                            "direct".to_string()
                        } else {
                            format!("{} people", d.members)
                        }
                    ));
                }
            }
            if let Some(time) = row
                .last_child()
                .and_then(|c| c.downcast::<gtk::Label>().ok())
            {
                time.set_label(&util::relative_time(d.ts, util::now_secs()));
            }
        });

        let selection = gtk::NoSelection::new(Some(sorted));
        let list = gtk::ListView::new(Some(selection), Some(factory));
        list.add_css_class("bp-quicklist");
        list.set_single_click_activate(true);

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_child(Some(&list));
        scroll.set_max_content_height(420);
        scroll.set_propagate_natural_height(true);
        scroll.set_vexpand(false);

        let empty = gtk::Label::new(Some("No chats match that."));
        empty.add_css_class("bp-empty-sub");
        empty.set_margin_top(18);
        empty.set_margin_bottom(18);
        empty.set_visible(false);

        card.append(&entry);
        let divider = gtk::Separator::new(gtk::Orientation::Horizontal);
        divider.add_css_class("bp-quicksep");
        card.append(&divider);
        card.append(&scroll);
        card.append(&empty);

        root.append(&card);

        let quick = Rc::new(QuickSwitcher {
            root,
            entry: entry.clone(),
            list: list.clone(),
            model: filter_model,
            empty,
            state: state.clone(),
            visible: RefCell::new(false),
        });

        // search text → filter
        let f = filter.clone();
        let quick_e = entry.clone();
        let empty = quick.empty.clone();
        let model2 = quick.model.clone();
        entry.connect_search_changed(move |_| {
            let text = quick_e.text().to_string();
            f.set_filter_func(move |obj| {
                let Some(chat) = obj.downcast_ref::<ChatSummary>() else {
                    return false;
                };
                let d = chat.data();
                if d.hidden {
                    return false;
                }
                if text.is_empty() {
                    return true;
                }
                let q = text.to_lowercase();
                d.name.to_lowercase().contains(&q)
                    || d.preview.to_lowercase().contains(&q)
                    || d.network.label().to_lowercase().contains(&q)
            });
            f.changed(gtk::FilterChange::Different);
            empty.set_visible(model2.n_items() == 0);
        });

        // activation opens the chat
        let weak = Rc::downgrade(&quick);
        list.connect_activate(move |lv, pos| {
            if let Some(obj) = lv.model().and_then(|m| m.item(pos)) {
                if let Some(chat) = obj.downcast_ref::<ChatSummary>() {
                    if let Some(quick) = weak.upgrade() {
                        quick.hide();
                        quick.state.open_chat(chat);
                        if let Some(chat_pane) = &*quick.state.chat.borrow() {
                            chat_pane.focus_composer();
                        }
                    }
                }
            }
        });

        // Enter picks the first hit
        let weak = Rc::downgrade(&quick);
        entry.connect_activate(move |_| {
            if let Some(quick) = weak.upgrade() {
                let n = quick.list.model().map(|m| m.n_items()).unwrap_or(0);
                if n > 0 {
                    if let Some(obj) = quick.list.model().and_then(|m| m.item(0)) {
                        if let Some(chat) = obj.downcast_ref::<ChatSummary>() {
                            let chat = chat.clone();
                            quick.hide();
                            quick.state.open_chat(&chat);
                            if let Some(chat_pane) = &*quick.state.chat.borrow() {
                                chat_pane.focus_composer();
                            }
                        }
                    }
                }
            }
        });

        // moving selection with the arrow keys is handled by the entry → list focus
        let weak = Rc::downgrade(&quick);
        let key = gtk::EventControllerKey::new();
        key.connect_key_pressed(move |_, keyval, _, _| {
            let Some(quick) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match keyval {
                gtk::gdk::Key::Escape => {
                    quick.hide();
                    if let Some(chat) = &*quick.state.chat.borrow() {
                        chat.focus_composer();
                    }
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Down => {
                    quick.list.grab_focus();
                    quick
                        .list
                        .activate_action("list.move-cursor", Some(&(1i32).to_variant()))
                        .ok();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        entry.add_controller(key);

        // clicking the backdrop closes
        let weak = Rc::downgrade(&quick);
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            if let Some(quick) = weak.upgrade() {
                quick.hide();
            }
        });
        quick.root.add_controller(click);

        quick
    }

    pub fn is_visible(&self) -> bool {
        *self.visible.borrow()
    }

    pub fn show(&self) {
        *self.visible.borrow_mut() = true;
        self.root.set_visible(true);
        self.entry.set_text("");
        self.entry.grab_focus();
        if let Some(card) = self.root.first_child() {
            card.set_opacity(0.0);
            let card2 = card.clone();
            glib::idle_add_local_once(move || {
                card2.set_opacity(1.0);
            });
        }
        self.root.set_opacity(0.0);
        let root = self.root.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(16), move || {
            root.set_opacity(1.0);
        });
    }

    pub fn hide(&self) {
        *self.visible.borrow_mut() = false;
        self.root.set_visible(false);
    }

    pub fn toggle(&self) {
        if self.is_visible() {
            self.hide();
        } else {
            self.show();
        }
    }
}

#[allow(dead_code)]
fn _keep(_: Glyph) {}
