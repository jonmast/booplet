//! Quick switcher (Ctrl+K): modal search over every chat.
//!
//! The same row factory and ranking model are reused by the compact layout's
//! inline recent list, so a narrow window and the overlay sheet always order
//! chats the same way: unread first, then recent, fuzzy search as you type.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::model::ChatSummary;
use crate::paint::{self, Glyph};
use crate::state::AppState;
use crate::switch::{self, Rank};
use crate::util;

// ---------------------------------------------------------------------------
// Shared ranking model
// ---------------------------------------------------------------------------

pub(crate) struct PickerModel {
    pub sorted: gtk::SortListModel,
    filter: gtk::CustomFilter,
    sorter: gtk::CustomSorter,
    pub query: Rc<RefCell<String>>,
}

pub(crate) fn rank_of(d: &crate::model::ChatData) -> Rank<'_> {
    Rank {
        id: &d.id,
        name: &d.name,
        members: &d.member_names,
        network: d.network.label(),
        ts: d.ts,
        unread: d.unread,
        archived: d.archived,
        low_priority: d.low_priority,
    }
}

/// Force rows to re-bind (used when the compact flag changes while the list is
/// already realized, so row layout follows the new width).
pub(crate) fn rebind_list(list: &gtk::ListView) {
    if let Some(model) = list.model() {
        list.set_model(None::<&gtk::SelectionModel>);
        list.set_model(Some(&model));
    }
}

/// Live model over the app's chat store. Hidden infrastructure rooms never
/// appear; everything else is reachable by name, preview or network.
pub(crate) fn picker_model(state: &Rc<AppState>) -> PickerModel {
    let query = Rc::new(RefCell::new(String::new()));

    let q = query.clone();
    let filter = gtk::CustomFilter::new(move |obj| {
        let Some(chat) = obj.downcast_ref::<ChatSummary>() else {
            return false;
        };
        let d = chat.data();
        if d.hidden {
            return false;
        }
        switch::matches(&q.borrow(), &rank_of(&d))
    });

    let sorter = gtk::CustomSorter::new({
        let q = query.clone();
        move |a, b| {
            let (Some(a), Some(b)) = (
                a.downcast_ref::<ChatSummary>(),
                b.downcast_ref::<ChatSummary>(),
            ) else {
                return gtk::Ordering::Equal;
            };
            match switch::compare(&rank_of(&a.data()), &rank_of(&b.data()), &q.borrow()) {
                std::cmp::Ordering::Less => gtk::Ordering::Smaller,
                std::cmp::Ordering::Equal => gtk::Ordering::Equal,
                std::cmp::Ordering::Greater => gtk::Ordering::Larger,
            }
        }
    });

    let filter_model = gtk::FilterListModel::new(Some(state.store.clone()), Some(filter.clone()));
    let sorted = gtk::SortListModel::new(Some(filter_model.clone()), Some(sorter.clone()));
    PickerModel {
        sorted,
        filter,
        sorter,
        query,
    }
}

impl PickerModel {
    pub fn set_query(&self, text: &str) {
        *self.query.borrow_mut() = text.to_string();
        self.filter.changed(gtk::FilterChange::Different);
        self.sorter.changed(gtk::SorterChange::Different);
    }

    pub fn is_empty(&self) -> bool {
        self.sorted.n_items() == 0
    }
}

// ---------------------------------------------------------------------------
// Shared row factory
// ---------------------------------------------------------------------------

pub(crate) fn chat_row_factory(state: &Rc<AppState>) -> gtk::SignalListItemFactory {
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

        let texts = gtk::Box::new(gtk::Orientation::Vertical, 1);
        texts.set_hexpand(true);
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.add_css_class("bp-quickname");
        let meta = gtk::Label::new(None);
        meta.set_xalign(0.0);
        meta.set_ellipsize(gtk::pango::EllipsizeMode::End);
        meta.add_css_class("bp-quickmeta");
        texts.append(&name);
        texts.append(&meta);

        let unread = gtk::Label::new(None);
        unread.add_css_class("bp-quickunread");
        unread.set_valign(gtk::Align::Center);
        unread.set_visible(false);

        let time = gtk::Label::new(None);
        time.add_css_class("bp-time");
        time.set_valign(gtk::Align::Center);

        row.append(&avatar);
        row.append(&texts);
        row.append(&unread);
        row.append(&time);
        item.set_child(Some(&row));
    });

    factory.connect_bind({
        let state = state.clone();
        move |_, item| {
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
            let compact = state.compact_mode.get();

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
                    name.set_tooltip_text(Some(&d.name));
                    name.set_css_classes(if d.unread > 0 {
                        &["bp-quickname", "unread"]
                    } else {
                        &["bp-quickname"]
                    });
                }
                if let Some(meta) = texts
                    .first_child()
                    .and_then(|c| c.next_sibling())
                    .and_then(|c| c.downcast::<gtk::Label>().ok())
                {
                    // In a narrow window the time column is hidden and folded
                    // into this line, leaving the name the full row width.
                    let when = if d.ts > 0 {
                        util::relative_time(d.ts, util::now_secs())
                    } else {
                        String::new()
                    };
                    let mut line = if compact && !when.is_empty() {
                        format!("{} · {}", d.network.label(), when)
                    } else if compact {
                        d.network.label().to_string()
                    } else {
                        format!(
                            "{} · {}",
                            d.network.label(),
                            if d.is_dm {
                                "direct".to_string()
                            } else {
                                format!("{} people", d.members)
                            }
                        )
                    };
                    if d.archived {
                        line.push_str(" · archived");
                    } else if d.low_priority {
                        line.push_str(" · low priority");
                    }
                    let current = state
                        .current_chat
                        .borrow()
                        .as_ref()
                        .is_some_and(|c| c.data().id == d.id);
                    if current {
                        line.push_str(" · open");
                    }
                    meta.set_label(&line);
                    meta.set_tooltip_text(Some(&line));
                }
            }
            if let Some(unread) = row
                .last_child()
                .and_then(|c| c.prev_sibling())
                .and_then(|c| c.downcast::<gtk::Label>().ok())
            {
                unread.set_label(&d.unread.to_string());
                unread.set_visible(d.unread > 0);
                unread.remove_css_class("muted");
                if d.muted {
                    unread.add_css_class("muted");
                }
            }
            if let Some(time) = row
                .last_child()
                .and_then(|c| c.downcast::<gtk::Label>().ok())
            {
                time.set_label(&if d.ts > 0 {
                    util::relative_time(d.ts, util::now_secs())
                } else {
                    String::new()
                });
                time.set_visible(!compact);
            }
        }
    });
    factory
}

// ---------------------------------------------------------------------------
// Overlay switcher
// ---------------------------------------------------------------------------

pub struct QuickSwitcher {
    pub root: gtk::Box,
    card: gtk::Box,
    entry: gtk::SearchEntry,
    list: gtk::ListView,
    selection: gtk::SingleSelection,
    model: PickerModel,
    scroll: gtk::ScrolledWindow,
    empty: gtk::Label,
    state: Rc<AppState>,
    visible: RefCell<bool>,
    compact: Cell<bool>,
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

        let model = picker_model(state);
        let factory = chat_row_factory(state);
        let selection = gtk::SingleSelection::new(Some(model.sorted.clone()));
        selection.set_autoselect(true);
        selection.set_can_unselect(false);
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory));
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
            card,
            entry: entry.clone(),
            list: list.clone(),
            selection,
            model,
            scroll,
            empty,
            state: state.clone(),
            visible: RefCell::new(false),
            compact: Cell::new(false),
        });

        let weak = Rc::downgrade(&quick);
        entry.connect_search_changed(move |_| {
            let Some(quick) = weak.upgrade() else {
                return;
            };
            quick.model.set_query(&quick.entry.text());
            quick.empty.set_visible(quick.model.is_empty());
            quick.list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
            quick.select_first();
        });

        // activation opens the chat
        let weak = Rc::downgrade(&quick);
        list.connect_activate(move |lv, pos| {
            if let Some(chat) = lv
                .model()
                .and_then(|m| m.item(pos))
                .and_then(|o| o.downcast::<ChatSummary>().ok())
                && let Some(quick) = weak.upgrade()
            {
                quick.open_chat(&chat);
            }
        });

        // The search entry's internal text widget consumes Return, so take
        // activation from the entry itself rather than the key controller.
        {
            let weak = Rc::downgrade(&quick);
            entry.connect_activate(move |_| {
                if std::env::var_os("BOOPLET_KEYS_TRACE").is_some() {
                    eprintln!("KEYS entry activate");
                }
                if let Some(quick) = weak.upgrade() {
                    quick.activate_selected();
                }
            });
        }

        // Keyboard: Enter opens the highlighted row, arrows move through the
        // list without leaving the entry, Esc closes. Capture on the whole
        // overlay so the search entry's internal text widget cannot swallow
        // Return or the arrow keys first.
        let weak = Rc::downgrade(&quick);
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        key.connect_key_pressed(move |_, keyval, _, _| {
            if std::env::var_os("BOOPLET_KEYS_TRACE").is_some() {
                eprintln!("KEYS switcher key={keyval:?}");
            }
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
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    quick.activate_selected();
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Down => {
                    quick.step_selection(1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Up => {
                    quick.step_selection(-1);
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        quick.root.add_controller(key);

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

    fn select_first(&self) {
        if self.model.sorted.n_items() > 0 {
            self.selection.set_selected(0);
            self.list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
        }
    }

    pub fn move_selection(&self, delta: i32) {
        self.step_selection(delta);
    }

    /// Open the highlighted row. Called by the entry's `activate`, the key
    /// controller, and the window-level shortcut fallback.
    pub fn commit(&self) {
        self.activate_selected();
    }

    fn step_selection(&self, delta: i32) {
        let n = self.model.sorted.n_items() as i32;
        if n == 0 {
            return;
        }
        let current = self.selection.selected();
        let start = if current == gtk::INVALID_LIST_POSITION {
            0
        } else {
            current as i32
        };
        let next = (start + delta).rem_euclid(n);
        self.selection.set_selected(next as u32);
        self.list
            .scroll_to(next as u32, gtk::ListScrollFlags::NONE, None);
    }

    fn activate_selected(&self) {
        let n = self.model.sorted.n_items();
        if n == 0 {
            return;
        }
        let pos = {
            let selected = self.selection.selected();
            if selected == gtk::INVALID_LIST_POSITION {
                0
            } else {
                selected.min(n - 1)
            }
        };
        if let Some(chat) = self
            .model
            .sorted
            .item(pos)
            .and_then(|o| o.downcast::<ChatSummary>().ok())
        {
            self.open_chat(&chat);
        }
    }

    fn open_chat(&self, chat: &ChatSummary) {
        self.hide();
        self.state.open_chat(chat);
        if let Some(chat_pane) = &*self.state.chat.borrow() {
            chat_pane.focus_composer();
        }
    }

    /// Full-width sheet in a side window; the familiar capped card on desktop.
    pub fn set_compact(&self, compact: bool) {
        self.compact.set(compact);
        if compact {
            self.card.set_width_request(-1);
            self.card.set_hexpand(true);
            self.card.set_halign(gtk::Align::Fill);
            self.card.set_valign(gtk::Align::Fill);
            self.card.set_vexpand(true);
            self.card.set_margin_top(8);
            self.card.set_margin_bottom(8);
            self.card.set_margin_start(8);
            self.card.set_margin_end(8);
            self.scroll.set_vexpand(true);
            self.scroll.set_max_content_height(-1);
            self.scroll.set_propagate_natural_height(false);
        } else {
            self.card.set_width_request(620);
            self.card.set_hexpand(false);
            self.card.set_halign(gtk::Align::Center);
            self.card.set_valign(gtk::Align::Start);
            self.card.set_vexpand(false);
            self.card.set_margin_top(84);
            self.card.set_margin_bottom(0);
            self.card.set_margin_start(0);
            self.card.set_margin_end(0);
            self.scroll.set_vexpand(false);
            self.scroll.set_max_content_height(420);
            self.scroll.set_propagate_natural_height(true);
        }
        self.empty.set_margin_top(if compact { 32 } else { 18 });
        if self.is_visible() {
            rebind_list(&self.list);
        }
    }

    pub fn is_visible(&self) -> bool {
        *self.visible.borrow()
    }

    pub fn show(&self) {
        if std::env::var_os("BOOPLET_KEYS_TRACE").is_some() {
            eprintln!(
                "KEYS switcher show compact={}",
                self.state.compact_mode.get()
            );
        }
        self.set_compact(self.state.compact_mode.get());
        *self.visible.borrow_mut() = true;
        self.root.set_visible(true);
        rebind_list(&self.list);
        self.entry.set_text("");
        self.model.set_query("");
        self.empty.set_visible(false);
        self.entry.grab_focus();
        self.select_first();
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
        if std::env::var_os("BOOPLET_KEYS_TRACE").is_some() {
            eprintln!("KEYS switcher hide");
        }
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
