//! Emoji picker + `:shortcode:` completion popup.
//!
//! Both widgets are plain `GtkPopover`s anchored by the composer. They share a
//! [`beeper_lite_core::emoji::Store`] (recents, skin tone) and the same ranking code, so a
//! pick in either place shows up in the other.
//!
//! The picker is a searchable, category-filtered flow grid. The completion
//! popup is a compact list (glyph + shortcode) that stays out of the text
//! view's way: the text view keeps keyboard focus while it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use beeper_lite_core::emoji::{self, Emoji, Group, SkinTone, Store};

// ---------------------------------------------------------------------------
// Picker
// ---------------------------------------------------------------------------

pub struct EmojiPicker {
    /// Inline panel above the composer. A popover turned out to be unreliable
    /// here: the 370 px-tall surface is dismissed by the compositor in the
    /// software-rendered Wayland session, and popovers also do not fit the
    /// narrow side window well. A revealer always works and never covers the
    /// input.
    pub revealer: gtk::Revealer,
    store: Rc<Store>,
    body: gtk::Box,
    search: gtk::SearchEntry,
    grid: gtk::FlowBox,
    scroll: gtk::ScrolledWindow,
    stack: gtk::Stack,
    empty: gtk::Label,
    cats: gtk::Box,
    tone_label: gtk::Label,
    results: RefCell<Vec<&'static Emoji>>,
    cells: RefCell<Vec<gtk::Button>>,
    selected: Cell<usize>,
    active_group: Cell<Option<Group>>,
    group_buttons: RefCell<Vec<(Group, gtk::ToggleButton)>>,
    on_pick: RefCell<Option<Box<dyn Fn(&'static Emoji)>>>,
    /// Weak self-reference for the grid-cell click handlers (no Rc cycle).
    me: RefCell<std::rc::Weak<EmojiPicker>>,
}

impl EmojiPicker {
    pub fn new(store: Rc<Store>) -> Rc<Self> {
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        body.add_css_class("bp-emojibody");
        body.set_halign(gtk::Align::Start);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search emoji"));
        search.set_hexpand(true);
        search.set_can_focus(true);
        search.add_css_class("bp-emojisearch");

        let tone_label = gtk::Label::new(Some(tone_glyph(SkinTone::Default)));
        tone_label.add_css_class("bp-emojitone-glyph");
        let tone_btn = gtk::MenuButton::new();
        tone_btn.set_child(Some(&tone_label));
        tone_btn.set_tooltip_text(Some("Skin tone"));
        tone_btn.add_css_class("bp-emojitone");
        let tone_popover = gtk::Popover::new();
        tone_popover.add_css_class("bp-emojitone-pop");
        let tone_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        tone_box.add_css_class("bp-emojitones");

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        head.append(&search);
        head.append(&tone_btn);

        // Category rail: one glyph per group, scrollable so 400 px still fits.
        let cats = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        cats.add_css_class("bp-emojicats");
        let cat_scroll = gtk::ScrolledWindow::new();
        cat_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        cat_scroll.set_min_content_height(28);
        cat_scroll.set_max_content_height(28);
        cat_scroll.set_child(Some(&cats));
        cat_scroll.add_css_class("bp-emojicats-scroll");

        let grid = gtk::FlowBox::new();
        grid.set_homogeneous(true);
        grid.set_selection_mode(gtk::SelectionMode::None);
        grid.set_activate_on_single_click(true);
        grid.set_column_spacing(2);
        grid.set_row_spacing(2);
        grid.set_valign(gtk::Align::Start);
        grid.add_css_class("bp-emojigrid");

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_min_content_height(220);
        scroll.set_max_content_height(300);
        scroll.set_child(Some(&grid));
        scroll.add_css_class("bp-emojiscroll");

        let empty = gtk::Label::new(Some("No emoji found"));
        empty.add_css_class("bp-emojiempty");
        empty.set_visible(false);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.add_named(&scroll, Some("grid"));
        stack.add_named(&empty, Some("empty"));
        stack.set_visible_child_name("grid");

        body.append(&head);
        body.append(&cat_scroll);
        body.append(&stack);

        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::SlideUp);
        revealer.set_transition_duration(140);
        revealer.set_reveal_child(false);
        revealer.set_child(Some(&body));
        revealer.add_css_class("bp-emojipanel");

        let this = Rc::new(EmojiPicker {
            revealer: revealer.clone(),
            body: body.clone(),
            store: store.clone(),
            search: search.clone(),
            grid: grid.clone(),
            scroll: scroll.clone(),
            stack,
            empty,
            cats: cats.clone(),
            tone_label: tone_label.clone(),
            results: RefCell::new(Vec::new()),
            cells: RefCell::new(Vec::new()),
            selected: Cell::new(0),
            active_group: Cell::new(None),
            group_buttons: RefCell::new(Vec::new()),
            on_pick: RefCell::new(None),
            me: RefCell::new(std::rc::Weak::new()),
        });
        *this.me.borrow_mut() = Rc::downgrade(&this);

        // Category buttons (glyph + tooltip; text labels cost too much width).
        let mut buttons = Vec::new();
        for group in Group::iter() {
            let btn = gtk::ToggleButton::new();
            btn.add_css_class("bp-emojicat");
            btn.set_tooltip_text(Some(emoji::group_label(group)));
            let glyph = gtk::Label::new(Some(emoji::group_glyph(group)));
            btn.set_child(Some(&glyph));
            let weak = Rc::downgrade(&this);
            btn.connect_toggled(move |b| {
                if !b.is_active() {
                    return;
                }
                if let Some(p) = weak.upgrade() {
                    p.show_group(group);
                }
            });
            cats.append(&btn);
            buttons.push((group, btn));
        }
        *this.group_buttons.borrow_mut() = buttons;

        // Skin tone menu.
        for (tone, glyph) in [
            (SkinTone::Default, "🖐"),
            (SkinTone::Light, "🏻"),
            (SkinTone::MediumLight, "🏼"),
            (SkinTone::Medium, "🏽"),
            (SkinTone::MediumDark, "🏾"),
            (SkinTone::Dark, "🏿"),
        ] {
            let b = gtk::Button::with_label(glyph);
            b.add_css_class("bp-emojitone-cell");
            b.set_tooltip_text(Some(tone_name(tone)));
            let weak = Rc::downgrade(&this);
            let tpop = tone_popover.clone();
            b.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.store.set_tone(tone);
                    p.tone_label.set_label(tone_glyph(tone));
                    p.refresh();
                }
                tpop.popdown();
            });
            tone_box.append(&b);
        }
        tone_popover.set_child(Some(&tone_box));
        tone_btn.set_popover(Some(&tone_popover));

        let weak = Rc::downgrade(&this);
        search.connect_search_changed(move |s| {
            if let Some(p) = weak.upgrade() {
                let q = s.text();
                if q.trim().is_empty() {
                    p.refresh_group_buttons();
                } else {
                    p.active_group.set(None);
                    p.refresh_group_buttons();
                }
                p.refresh();
            }
        });

        // Up/Down + Enter/Tab + Esc inside the picker.
        let key = gtk::EventControllerKey::new();
        // Capture phase: GtkSearchEntry handles Escape/Tab itself otherwise.
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(&this);
        key.connect_key_pressed(move |_, keyval, _, _| {
            let Some(p) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            match keyval {
                gdk::Key::Down => {
                    p.move_selection(1);
                    glib::Propagation::Stop
                }
                gdk::Key::Up => {
                    p.move_selection(-1);
                    glib::Propagation::Stop
                }
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab => {
                    p.accept();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape => {
                    p.close();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        search.add_controller(key);

        this.refresh();
        this
    }

    pub fn set_on_pick(&self, f: impl Fn(&'static Emoji) + 'static) {
        *self.on_pick.borrow_mut() = Some(Box::new(f));
    }

    /// Show the panel above the composer and focus its search field.
    pub fn open(&self) {
        // The panel is capped at 430 px even on a wide window: a full-pane
        // grid would spread the cells far apart and look nothing like Slack's.
        // Base the width on the window (not the revealer: at open time it may
        // still report the pre-reveal allocation) and leave the composer's
        // horizontal padding on both sides.
        let win_w = self
            .revealer
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok())
            .map(|w| w.width())
            .filter(|w| *w > 0)
            .unwrap_or(430);
        let width = (win_w - 28).clamp(248, 430);
        self.body.set_size_request(width, -1);
        // 40 px per cell, not 34: a homogeneous GtkFlowBox sizes every cell to
        // its widest emoji (ZWJ sequences and flags are wider than a plain
        // smiley), and over-budgeting columns made the panel overflow a 400 px
        // window on the right.
        let cols = ((width - 20) / 40).clamp(5, 10);
        self.grid.set_min_children_per_line(cols as u32);
        self.grid.set_max_children_per_line(cols as u32);
        let win_h = self
            .revealer
            .root()
            .and_then(|r| r.downcast::<gtk::Window>().ok())
            .map(|w| w.height())
            .filter(|h| *h > 0)
            .unwrap_or(800);
        let max_h = (win_h / 3).clamp(170, 300);
        self.scroll.set_min_content_height(96.min(max_h));
        self.scroll.set_max_content_height(max_h);

        self.search.set_text("");
        self.active_group.set(None);
        self.refresh_group_buttons();
        self.refresh();
        self.revealer.set_reveal_child(true);
        let search = self.search.clone();
        glib::idle_add_local_once(move || {
            search.grab_focus();
        });
    }

    pub fn close(&self) {
        self.revealer.set_reveal_child(false);
    }

    pub fn is_open(&self) -> bool {
        self.revealer.reveals_child()
    }

    fn refresh(&self) {
        let q = self.search.text();
        if !q.trim().is_empty() {
            let hits = emoji::search(&q, &self.store.recents(), emoji::MAX_RESULTS);
            self.render(hits);
            return;
        }
        if let Some(group) = self.active_group.get() {
            // Groups are bounded (the default-tone list, not the variants).
            let list: Vec<&'static Emoji> = group.emojis().collect();
            self.render(list);
        } else {
            self.render(emoji::recents_and_popular(&self.store));
        }
    }

    fn show_group(&self, group: Group) {
        self.active_group.set(Some(group));
        self.search.set_text("");
        self.refresh_group_buttons();
        self.refresh();
    }

    fn refresh_group_buttons(&self) {
        let active = self.active_group.get();
        for (group, btn) in self.group_buttons.borrow().iter() {
            btn.set_active(active == Some(*group));
        }
    }

    fn render(&self, list: Vec<&'static Emoji>) {
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        self.cells.borrow_mut().clear();
        self.selected.set(0);

        if list.is_empty() {
            self.stack.set_visible_child_name("empty");
            self.empty.set_visible(true);
            *self.results.borrow_mut() = list;
            return;
        }
        self.stack.set_visible_child_name("grid");
        self.empty.set_visible(false);

        for e in &list {
            let display = self.store.toned(e);
            let b = gtk::Button::new();
            b.add_css_class("bp-emojicell");
            b.set_tooltip_text(Some(&format!(
                ":{}:",
                e.shortcode().unwrap_or_else(|| e.name())
            )));
            let label = gtk::Label::new(Some(display.as_str()));
            b.set_child(Some(&label));
            let e = *e;
            let weak = self.me.borrow().clone();
            b.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.accept_one(e);
                }
            });
            self.grid.insert(&b, -1);
            self.cells.borrow_mut().push(b);
        }
        *self.results.borrow_mut() = list;
        self.highlight(0, false);
    }

    fn accept(&self) {
        let i = self.selected.get();
        let e = self.results.borrow().get(i).copied();
        if let Some(e) = e {
            self.accept_one(e);
        }
    }

    fn accept_one(&self, e: &'static Emoji) {
        self.close();
        if let Some(f) = self.on_pick.borrow().as_ref() {
            f(e);
        }
    }

    fn move_selection(&self, delta: i32) {
        let len = self.results.borrow().len();
        if len == 0 {
            return;
        }
        let old = self.selected.get() as i32;
        let next = (old + delta).rem_euclid(len as i32) as usize;
        self.selected.set(next);
        self.highlight(next, true);
    }

    fn highlight(&self, index: usize, scroll: bool) {
        let cells = self.cells.borrow();
        for (i, cell) in cells.iter().enumerate() {
            if i == index {
                cell.add_css_class("selected");
            } else {
                cell.remove_css_class("selected");
            }
        }
        if !scroll {
            return;
        }
        let Some(cell) = cells.get(index) else {
            return;
        };
        // Keep the selected cell inside the viewport without stealing focus
        // from the search entry (which must keep receiving keystrokes).
        if let Some(parent) = self.grid.parent()
            && let Some(bounds) = cell.compute_bounds(&parent)
        {
            let adj = self.scroll.vadjustment();
            let y = bounds.y() as f64;
            let h = bounds.height() as f64;
            let page = adj.page_size();
            if y < adj.value() {
                adj.set_value(y);
            } else if y + h > adj.value() + page {
                adj.set_value((y + h - page).max(0.0));
            }
        }
    }
}

fn tone_glyph(tone: SkinTone) -> &'static str {
    match tone {
        SkinTone::Light => "🏻",
        SkinTone::MediumLight => "🏼",
        SkinTone::Medium => "🏽",
        SkinTone::MediumDark => "🏾",
        SkinTone::Dark => "🏿",
        _ => "🖐",
    }
}

fn tone_name(tone: SkinTone) -> &'static str {
    match tone {
        SkinTone::Light => "Light",
        SkinTone::MediumLight => "Medium light",
        SkinTone::Medium => "Medium",
        SkinTone::MediumDark => "Medium dark",
        SkinTone::Dark => "Dark",
        _ => "Default",
    }
}

// ---------------------------------------------------------------------------
// `:shortcode:` completion
// ---------------------------------------------------------------------------

pub struct EmojiAutocomplete {
    pub popover: gtk::Popover,
    /// Plain rows (no `GtkListBox`): a focusable list makes the popup take
    /// keyboard focus, and then the user's next keystroke never reaches the
    /// composer. With no focusable child the text view keeps the keyboard.
    list: gtk::Box,
    scroll: gtk::ScrolledWindow,
    store: Rc<Store>,
    matches: RefCell<Vec<&'static Emoji>>,
    rows: RefCell<Vec<gtk::Box>>,
    selected: Cell<usize>,
    on_accept: RefCell<Option<Box<dyn Fn(&'static Emoji)>>>,
    me: RefCell<std::rc::Weak<EmojiAutocomplete>>,
}

impl EmojiAutocomplete {
    pub fn new(store: Rc<Store>) -> Rc<Self> {
        let popover = gtk::Popover::new();
        popover.add_css_class("bp-emojiato");
        popover.set_autohide(false);
        popover.set_has_arrow(false);
        popover.set_position(gtk::PositionType::Top);
        popover.set_can_focus(false);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 1);
        list.set_can_focus(false);
        list.add_css_class("bp-emojiato-list");

        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(272);
        scroll.set_child(Some(&list));
        scroll.set_can_focus(false);
        popover.set_child(Some(&scroll));

        let this = Rc::new(EmojiAutocomplete {
            popover: popover.clone(),
            list: list.clone(),
            scroll,
            store,
            matches: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            selected: Cell::new(0),
            on_accept: RefCell::new(None),
            me: RefCell::new(std::rc::Weak::new()),
        });
        *this.me.borrow_mut() = Rc::downgrade(&this);
        this
    }

    pub fn set_on_accept(&self, f: impl Fn(&'static Emoji) + 'static) {
        *self.on_accept.borrow_mut() = Some(Box::new(f));
    }

    pub fn is_open(&self) -> bool {
        self.popover.is_visible()
    }

    /// Update the list for `query`, opening the popup if there are hits.
    pub fn update(&self, query: &str, anchor_width: i32) -> bool {
        let hits = emoji::search(query, &self.store.recents(), 8);
        if hits.is_empty() {
            self.hide();
            return false;
        }
        self.fill(&hits, query);

        let width = (anchor_width - 8).clamp(220, 360);
        self.popover.set_size_request(width, -1);
        if !self.popover.is_visible() {
            self.popover.popup();
        }
        true
    }

    fn fill(&self, hits: &[&'static Emoji], query: &str) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.rows.borrow_mut().clear();
        for (index, e) in hits.iter().enumerate() {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            row.add_css_class("bp-emojiato-row");
            row.set_can_focus(false);

            let glyph = gtk::Label::new(Some(self.store.toned(e).as_str()));
            glyph.add_css_class("bp-emojiato-glyph");
            let code = gtk::Label::new(Some(&format!(":{}:", emoji::display_shortcode(e, query))));
            code.add_css_class("bp-emojiato-code");
            code.set_xalign(0.0);
            let name = gtk::Label::new(Some(e.name()));
            name.add_css_class("bp-emojiato-name");
            name.set_xalign(0.0);
            name.set_hexpand(true);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            row.append(&glyph);
            row.append(&code);
            row.append(&name);

            let click = gtk::GestureClick::new();
            click.set_button(1);
            let weak = self.me.borrow().clone();
            let picked = *e;
            click.connect_released(move |_, _, _, _| {
                if let Some(p) = weak.upgrade() {
                    p.accept_one(picked);
                }
            });
            row.add_controller(click);

            self.list.append(&row);
            self.rows.borrow_mut().push(row);
            let _ = index;
        }
        *self.matches.borrow_mut() = hits.to_vec();
        self.selected.set(0);
        self.highlight(0, false);
    }

    pub fn hide(&self) {
        if self.popover.is_visible() {
            self.popover.popdown();
        }
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        self.rows.borrow_mut().clear();
        self.matches.borrow_mut().clear();
        self.selected.set(0);
    }

    pub fn move_selection(&self, delta: i32) {
        let len = self.matches.borrow().len();
        if len == 0 {
            return;
        }
        let next = (self.selected.get() as i32 + delta).rem_euclid(len as i32) as usize;
        self.selected.set(next);
        self.highlight(next, true);
    }

    fn highlight(&self, index: usize, scroll: bool) {
        let rows = self.rows.borrow();
        for (i, row) in rows.iter().enumerate() {
            if i == index {
                row.add_css_class("selected");
            } else {
                row.remove_css_class("selected");
            }
        }
        if !scroll {
            return;
        }
        if let Some(row) = rows.get(index)
            && let Some(b) = row.compute_bounds(&self.list)
        {
            let adj = self.scroll.vadjustment();
            let y = b.y() as f64;
            if y < adj.value() {
                adj.set_value(y);
            } else if y + b.height() as f64 > adj.value() + adj.page_size() {
                adj.set_value((y + b.height() as f64 - adj.page_size()).max(0.0));
            }
        }
    }

    pub fn accept(&self) {
        let idx = self.selected.get();
        let e = self.matches.borrow().get(idx).copied();
        if let Some(e) = e {
            self.accept_one(e);
        }
    }

    fn accept_one(&self, e: &'static Emoji) {
        self.hide();
        if let Some(f) = self.on_accept.borrow().as_ref() {
            f(e);
        }
    }
}

impl Drop for EmojiAutocomplete {
    fn drop(&mut self) {
        self.popover.unparent();
    }
}
