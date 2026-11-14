//! The Spacebar: spaces (Inbox / Archive / Low priority) and one icon per
//! network, with unread count badges and disconnected state.
//!
//! Network rows come from `state.accounts()` (live: `com.beeper.bridge_state`)
//! and can be rebuilt when that account data arrives after startup.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use gtk::prelude::*;

use crate::model::{AccountState, Network};
use crate::paint::{self, Glyph};
use crate::state::{AppState, Counts, Space};

pub struct Spacebar {
    pub root: gtk::Box,
    space_badges: RefCell<Vec<(Space, gtk::Label)>>,
    net_badges: RefCell<Vec<(Network, gtk::Label)>>,
    space_buttons: RefCell<Vec<(Space, gtk::Button, Rc<std::cell::Cell<bool>>)>>,
    net_buttons: RefCell<Vec<(Network, gtk::Button)>>,
    net_box: gtk::Box,
    state: Weak<AppState>,
}

impl Spacebar {
    pub fn new(state: &Rc<AppState>) -> Rc<Spacebar> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_width_request(72);
        root.add_css_class("bp-rail");
        root.set_valign(gtk::Align::Fill);

        // Compose (accent pill)
        let new_btn = gtk::Button::new();
        new_btn.add_css_class("bp-newchat");
        new_btn.set_child(Some(&paint::icon(Glyph::Plus, 18, (1.0, 1.0, 1.0), 1.0)));
        new_btn.set_tooltip_text(Some("New chat  ·  Ctrl+N"));
        new_btn.set_halign(gtk::Align::Center);
        new_btn.set_margin_top(8);
        new_btn.set_margin_bottom(12);
        root.append(&new_btn);

        let space_buttons = RefCell::new(Vec::new());
        let space_badges = RefCell::new(Vec::new());
        for (space, glyph, tip) in [
            (Space::Inbox, Glyph::Inbox, "Inbox  ·  Ctrl+;"),
            (Space::Archive, Glyph::Archive, "Archive  ·  Ctrl+;"),
            (Space::LowPriority, Glyph::Flag, "Low priority"),
        ] {
            let (btn, badge, active_flag) = rail_button(glyph, 21, tip);
            let weak = Rc::downgrade(state);
            btn.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.set_space(space);
                }
            });
            root.append(&btn);
            space_buttons.borrow_mut().push((space, btn, active_flag));
            space_badges.borrow_mut().push((space, badge));
        }

        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        sep.add_css_class("bp-rail-sep");
        sep.set_margin_top(12);
        sep.set_margin_bottom(12);
        root.append(&sep);

        let net_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&net_box);

        let spacer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        spacer.set_vexpand(true);
        root.append(&spacer);

        // bottom: settings + own avatar
        let settings = paint::icon_button(Glyph::Sliders, 19, "Accounts & settings  ·  Ctrl+,");
        settings.set_halign(gtk::Align::Center);
        {
            let weak = Rc::downgrade(state);
            settings.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    crate::ui::accounts::open(&state);
                }
            });
        }
        root.append(&settings);

        let account_name = state.account_name.borrow().clone();
        let me = gtk::Button::new();
        me.add_css_class("bp-me");
        me.set_tooltip_text(Some(&if account_name.is_empty() {
            "Beeper account".to_owned()
        } else {
            format!("{account_name}  ·  beeper account")
        }));
        let avatar = paint::avatar(
            account_name
                .chars()
                .next()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".into()),
            crate::util::hash64(&account_name),
            true,
            30,
        );
        me.set_child(Some(&avatar));
        {
            let weak = Rc::downgrade(state);
            me.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    crate::ui::accounts::open(&state);
                }
            });
        }
        me.set_halign(gtk::Align::Center);
        me.set_margin_top(4);
        me.set_margin_bottom(12);
        root.append(&me);

        let bar = Rc::new(Spacebar {
            root,
            space_badges,
            net_badges: RefCell::new(Vec::new()),
            space_buttons,
            net_buttons: RefCell::new(Vec::new()),
            net_box,
            state: Rc::downgrade(state),
        });
        bar.rebuild_networks();
        bar.set_active(Space::Inbox, None);
        bar
    }

    /// Rebuild only the network rows (used when `com.beeper.bridge_state`
    /// arrives after the shell is already on screen).
    pub fn rebuild_networks(&self) {
        while let Some(child) = self.net_box.first_child() {
            self.net_box.remove(&child);
        }
        self.net_badges.borrow_mut().clear();
        self.net_buttons.borrow_mut().clear();
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let accounts = state.accounts();
        for network in Network::ALL {
            if !accounts.iter().any(|a| a.network == network) {
                continue;
            }
            let state_now = state
                .network_state(network)
                .unwrap_or(AccountState::Connected);
            let disconnected = state_now.needs_attention();
            let connecting = state_now.is_pending();
            let subtitle = accounts
                .iter()
                .find(|a| a.network == network)
                .map(|a| a.display.clone())
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| network.account_label().to_owned());

            let btn = gtk::Button::new();
            btn.add_css_class("bp-railbtn");
            btn.set_tooltip_text(Some(&format!(
                "{}  ·  {}\n{}{}",
                network.label(),
                subtitle,
                state_now.chip_label(),
                if disconnected {
                    "  ·  click Accounts to reconnect"
                } else if connecting {
                    "  ·  working…"
                } else {
                    ""
                }
            )));
            let overlay = gtk::Overlay::new();
            let icon = if disconnected {
                let area = gtk::DrawingArea::new();
                area.set_content_width(26);
                area.set_content_height(26);
                area.set_can_target(false);
                area.set_draw_func(move |_a, cr, w, h| {
                    paint::draw_network_badge(cr, w.min(h) as f64, network, None, true);
                });
                area
            } else {
                paint::network_badge(network, 26, None)
            };
            overlay.set_child(Some(&icon));
            let badge = badge_label();
            overlay.add_overlay(&badge);
            btn.set_child(Some(&overlay));
            btn.set_halign(gtk::Align::Center);

            if connecting {
                btn.add_css_class("connecting");
            }

            let weak = self.state.clone();
            btn.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    s.set_network(Some(network));
                }
            });

            self.net_box.append(&btn);
            self.net_badges.borrow_mut().push((network, badge));
            self.net_buttons.borrow_mut().push((network, btn));
        }
        let state = self.state.upgrade();
        if let Some(s) = state {
            self.set_active(s.space.get(), s.network.get());
            self.update_counts(&s.counts());
        }
    }

    pub fn update_counts(&self, counts: &Counts) {
        for (space, badge) in self.space_badges.borrow().iter() {
            let n = match space {
                Space::Inbox => counts.inbox,
                Space::Archive => counts.archive,
                Space::LowPriority => counts.low,
            };
            set_badge(badge, n);
        }
        // A network badge breaks down the *active space* badge; it must never
        // add to it (the old counts summed the whole Inbox for every network and
        // could read 320 next to an Inbox badge of 289).
        let space = self
            .state
            .upgrade()
            .map(|s| s.space.get())
            .unwrap_or(Space::Inbox);
        let nets = counts.network_for(space);
        for (network, badge) in self.net_badges.borrow().iter() {
            let idx = Network::ALL.iter().position(|n| n == network).unwrap_or(0);
            set_badge(badge, nets[idx]);
        }
        for (network, btn) in self.net_buttons.borrow().iter() {
            let idx = Network::ALL.iter().position(|n| n == network).unwrap_or(0);
            let unread = nets[idx];
            let line = if unread > 0 {
                format!("{unread} unread in {}", space.title())
            } else {
                format!("all caught up in {}", space.title())
            };
            btn.set_tooltip_text(Some(&format!(
                "{}\n{}\n{}",
                network.label(),
                network.account_label(),
                line
            )));
        }
    }

    pub fn set_active(&self, space: Space, network: Option<Network>) {
        for (s, btn, flag) in self.space_buttons.borrow().iter() {
            let active = *s == space && network.is_none();
            if active {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
            flag.set(active);
        }
        for (n, btn) in self.net_buttons.borrow().iter() {
            if network == Some(*n) {
                btn.add_css_class("active");
            } else {
                btn.remove_css_class("active");
            }
        }
    }
}

fn badge_label() -> gtk::Label {
    let l = gtk::Label::new(None);
    l.add_css_class("bp-badge");
    l.set_halign(gtk::Align::End);
    l.set_valign(gtk::Align::Start);
    l.set_margin_top(0);
    l.set_visible(false);
    l.set_can_target(false);
    l
}

fn set_badge(label: &gtk::Label, count: u32) {
    if count == 0 {
        label.set_visible(false);
    } else {
        // Beeper shows the real unread-chat count on the space badge; the old
        // `99+` cap disagreed with the header count on the same screen.
        label.set_label(&count.to_string());
        label.set_visible(true);
    }
}

fn rail_button(
    glyph: Glyph,
    size: i32,
    tooltip: &str,
) -> (gtk::Button, gtk::Label, Rc<std::cell::Cell<bool>>) {
    let btn = gtk::Button::new();
    btn.add_css_class("bp-railbtn");
    btn.set_tooltip_text(Some(tooltip));
    let overlay = gtk::Overlay::new();
    let active = Rc::new(std::cell::Cell::new(false));
    let flag = active.clone();
    let icon = paint::icon_with(glyph, size, move || {
        if flag.get() {
            paint::accent()
        } else {
            paint::ink()
        }
    });
    overlay.set_child(Some(&icon));
    let badge = badge_label();
    overlay.add_overlay(&badge);
    btn.set_child(Some(&overlay));
    btn.set_halign(gtk::Align::Center);
    (btn, badge, active)
}
