//! Settings popout (`Ctrl+,` / rail gear): the Accounts screen.
//!
//! Connected logins are grouped by network, each with the remote profile name,
//! avatar, a chip for the full `com.beeper.bridge_state` vocabulary and the
//! bridge's `user_action` CTA (Reconnect / Restart / Open native).

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use libadwaita as adw;

use crate::model::{AccountData, AccountState, Network, UserAction};
use crate::paint::{self, Glyph};
use crate::state::AppState;
use crate::ui::wizard;

struct AccountsWindow {
    window: gtk::Window,
    body: gtk::Box,
    state: Rc<AppState>,
}

thread_local! {
    static CURRENT: RefCell<Option<AccountsWindow>> = const { RefCell::new(None) };
}

pub fn open(state: &Rc<AppState>) {
    if let Some(current) = CURRENT.with(|c| c.borrow().as_ref().map(|w| w.window.clone())) {
        current.present();
        refresh(&current);
        return;
    }

    let window = gtk::Window::builder()
        .title("Settings")
        .default_width(720)
        .default_height(660)
        .build();
    window.add_css_class("bp-settings-window");
    if let Some(parent) = &*state.window.borrow() {
        window.set_transient_for(Some(parent));
    }

    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);
    let title = gtk::Label::new(Some("Settings"));
    title.add_css_class("bp-settings-title");
    header.set_title_widget(Some(&title));
    let add = gtk::Button::with_label("+  Add account");
    add.add_css_class("bp-wizard-primary");
    add.add_css_class("bp-settings-add");
    header.pack_end(&add);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.add_css_class("bp-settings-body");
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&body));
    scroller.set_vexpand(true);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&header);
    content.append(&scroller);
    window.set_child(Some(&content));

    let account_state = state.clone();
    add.connect_clicked(move |_| {
        wizard::open(&account_state, None, None);
    });

    let keys = gtk::EventControllerKey::new();
    let weak_window = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            if let Some(window) = weak_window.upgrade() {
                window.close();
            }
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);

    let weak_state = Rc::downgrade(state);
    let win = window.downgrade();
    window.connect_close_request(move |_| {
        if let Some(state) = weak_state.upgrade() {
            *state.accounts_window.borrow_mut() = None;
        }
        if let Some(win) = win.upgrade() {
            CURRENT.with(|c| {
                if c.borrow().as_ref().is_some_and(|w| w.window == win) {
                    c.borrow_mut().take();
                }
            });
        }
        gtk::glib::Propagation::Proceed
    });

    *state.accounts_window.borrow_mut() = Some(window.clone());
    CURRENT.with(|c| {
        *c.borrow_mut() = Some(AccountsWindow {
            window: window.clone(),
            body: body.clone(),
            state: state.clone(),
        })
    });

    rebuild(&body, state);
    window.present();
}

/// Called when bridge state changes while the window is open.
pub fn refresh(window: &gtk::Window) {
    CURRENT.with(|c| {
        let borrowed = c.borrow();
        let Some(current) = borrowed.as_ref() else {
            return;
        };
        if current.window == *window {
            rebuild(&current.body, &current.state);
        }
    });
}

fn rebuild(body: &gtk::Box, state: &Rc<AppState>) {
    while let Some(child) = body.first_child() {
        body.remove(&child);
    }

    // ---- profile header --------------------------------------------------
    let profile = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    profile.add_css_class("bp-settings-profile");
    let name = state.account_name.borrow().clone();
    let avatar = paint::avatar(
        name.chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "?".into()),
        crate::util::hash64(&name),
        true,
        46,
    );
    profile.append(&avatar);
    let who = gtk::Box::new(gtk::Orientation::Vertical, 2);
    who.set_valign(gtk::Align::Center);
    let name_label = gtk::Label::new(Some(if name.is_empty() {
        "Beeper account"
    } else {
        &name
    }));
    name_label.add_css_class("bp-settings-name");
    name_label.set_xalign(0.0);
    let sub = gtk::Label::new(Some("Beeper · signed in"));
    sub.add_css_class("bp-settings-sub");
    sub.set_xalign(0.0);
    who.append(&name_label);
    who.append(&sub);
    profile.append(&who);
    body.append(&profile);

    let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    head.add_css_class("bp-settings-section");
    let title = gtk::Label::new(Some("Connected accounts"));
    title.add_css_class("bp-settings-section-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    let count = state.accounts.borrow().len();
    let count_label = gtk::Label::new(Some(&format!("{count}")));
    count_label.add_css_class("bp-settings-count");
    head.append(&title);
    head.append(&count_label);
    body.append(&head);

    let groups = state.accounts_by_network();
    if groups.is_empty() {
        let empty = gtk::Label::new(Some(
            "No bridge accounts yet. Add a network to bring your chats into one inbox.",
        ));
        empty.add_css_class("bp-settings-empty");
        empty.set_wrap(true);
        empty.set_max_width_chars(52);
        body.append(&empty);
    }

    for (network, accounts) in groups {
        let group = gtk::Box::new(gtk::Orientation::Vertical, 0);
        group.add_css_class("bp-account-group");
        let group_head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        group_head.add_css_class("bp-account-group-head");
        let badge = paint::network_badge(network, 18, None);
        let label = gtk::Label::new(Some(&group_title(network, &accounts)));
        label.add_css_class("bp-account-group-title");
        label.set_xalign(0.0);
        label.set_hexpand(true);
        group_head.append(&badge);
        group_head.append(&label);
        group.append(&group_head);

        for account in accounts {
            group.append(&account_row(state, &account));
        }
        body.append(&group);
    }

    let footer = gtk::Label::new(Some(
        "Provisioning is exercised against the mock bridge in this build. \
         Live logins are read-only and off by default.",
    ));
    footer.add_css_class("bp-settings-foot");
    footer.set_wrap(true);
    footer.set_max_width_chars(64);
    footer.set_xalign(0.0);
    body.append(&footer);
}

fn group_title(network: Network, accounts: &[AccountData]) -> String {
    let label = match network {
        Network::Sms => "Google Messages / SMS".to_owned(),
        Network::Other => "Other networks".to_owned(),
        other => other.label().to_owned(),
    };
    if accounts.len() > 1 {
        format!("{label}  ·  {} accounts", accounts.len())
    } else {
        label
    }
}

fn account_row(state: &Rc<AppState>, account: &AccountData) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.add_css_class("bp-account-row");

    let avatar = paint::chat_avatar(
        crate::util::initials(&account.display),
        crate::util::hash64(&account.display),
        true,
        crate::util::is_phone_like(&account.display),
        Vec::new(),
        36,
        false,
    );
    if let Some(mxc) = &account.avatar_url {
        state.ensure_avatar(mxc, 36);
        let key = format!("avatar:{mxc}@72");
        let textures = state.textures.clone();
        avatar.set_draw_func(move |_a, cr, w, h| {
            let s = w.min(h) as f64;
            if let Some(texture) = textures.borrow_mut().get(&key) {
                paint::draw_texture_cover(cr, 0.0, 0.0, s, s, texture, s / 2.0);
            } else {
                paint::draw_avatar(cr, s, "…", 0, true);
            }
        });
    }
    row.append(&avatar);

    let texts = gtk::Box::new(gtk::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.set_valign(gtk::Align::Center);
    let name = gtk::Label::new(Some(&account.display));
    name.add_css_class("bp-account-name");
    name.set_xalign(0.0);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let sub = gtk::Label::new(Some(&account.subtitle()));
    sub.add_css_class("bp-account-sub");
    sub.set_xalign(0.0);
    sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
    texts.append(&name);
    texts.append(&sub);

    let chip = gtk::Label::new(Some(account.state.chip_label()));
    chip.add_css_class("bp-statechip");
    chip.add_css_class(account.state.dot_class());
    chip.set_tooltip_text(Some(&format!(
        "{} · {}",
        account.raw_state,
        account.state.description()
    )));
    chip.set_valign(gtk::Align::Center);
    chip.set_halign(gtk::Align::Start);
    chip.set_hexpand(false);
    texts.append(&chip);
    row.append(&texts);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_valign(gtk::Align::Center);
    if let Some(action) = account.action() {
        let button = gtk::Button::with_label(action.label());
        button.add_css_class("bp-account-action");
        if action == UserAction::Reconnect {
            button.add_css_class("accent");
        }
        let state_c = state.clone();
        let account_c = account.clone();
        button.connect_clicked(move |_| match action {
            UserAction::Reconnect => {
                wizard::open(
                    &state_c,
                    Some(account_c.network),
                    Some(account_c.login_id.clone()),
                );
            }
            UserAction::Restart => {
                state_c.flash_toast(if state_c.backend.is_live() {
                    "Restart is disabled in the read-only build"
                } else {
                    "Bridge restart requested (mock)"
                });
            }
            UserAction::OpenNative => {
                state_c.flash_toast("Open the native app on your phone to finish reconnecting");
            }
        });
        actions.append(&button);
    }
    let gear = paint::icon_button(Glyph::Sliders, 15, "Account options");
    gear.add_css_class("bp-account-gear");
    let state_g = state.clone();
    let account_g = account.clone();
    gear.connect_clicked(move |_| {
        state_g.flash_toast(if account_g.state.needs_attention() {
            "Use Reconnect to sign this account in again"
        } else {
            "Notifications and per-account settings arrive with the live inbox"
        });
    });
    actions.append(&gear);
    row.append(&actions);
    row
}

/// A state summary line for the inbox banner / tooltips.
pub fn attention_line(account: &AccountData) -> String {
    match account.state {
        AccountState::BadCredentials => format!("{} needs to sign in again", account.display),
        AccountState::LoggedOut => format!("{} is logged out", account.display),
        AccountState::BridgeUnreachable => {
            format!(
                "{} is unreachable — Beeper's bridge is down",
                account.display
            )
        }
        AccountState::UnknownError => format!("{} hit an unexpected error", account.display),
        AccountState::TransientDisconnect => {
            format!("{} is temporarily disconnected", account.display)
        }
        _ => format!("{} needs attention", account.display),
    }
}
