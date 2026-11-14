//! Add / reconnect network wizard.
//!
//! A generic renderer for bridgev2's provisioning step machine: flow choice →
//! `user_input` forms (phone, password, 2FA), `display_and_wait` (native QR,
//! pairing codes, emoji), `cookies` (paste-only fallback: this build has no
//! embedded webview), `complete` and errors. The 30-minute process timeout is
//! enforced by [`beeper_lite_core::provision::LoginSession`].

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;

use gtk::prelude::*;

use beeper_lite_core::provision::{
    self, DisplayKind, LoginFlow, LoginSession, ProvisionStep, Provisioning, StepType,
    WIZARD_NETWORKS,
};

use crate::model::Network;
use crate::paint::{self, Glyph};
use crate::state::AppState;

struct WizardState {
    state: Rc<AppState>,
    window: gtk::Window,
    title: gtk::Label,
    content: gtk::Box,
    back: gtk::Button,
    provisioner: Rc<dyn Provisioning>,
    session: RefCell<Option<LoginSession>>,
    network_key: RefCell<Option<String>>,
    existing_login: RefCell<Option<String>>,
    timer: RefCell<Option<gtk::glib::SourceId>>,
    poll_tick: Cell<u32>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<WizardState>>> = const { RefCell::new(None) };
}

pub fn open(state: &Rc<AppState>, network: Option<Network>, existing_login: Option<String>) {
    if let Some(current) = CURRENT.with(|c| c.borrow().clone()) {
        current.window.present();
        if let Some(key) = network {
            current.start_for_network(bridge_key(key));
        } else {
            current.show_networks();
        }
        return;
    }
    let Some(provisioner) = state.backend.provisioner() else {
        state.flash_toast("Network login is disabled in this read-only build");
        return;
    };

    let window = gtk::Window::builder()
        .title("Add account")
        .default_width(600)
        .default_height(680)
        .build();
    window.add_css_class("bp-wizard-window");
    if let Some(parent) = &*state.window.borrow() {
        window.set_transient_for(Some(parent));
    }

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    header.add_css_class("bp-wizard-head");
    let back = paint::icon_button(Glyph::ChevronLeft, 16, "Back");
    back.add_css_class("bp-wizard-back");
    back.set_visible(false);
    let title = gtk::Label::new(Some("Add an account"));
    title.add_css_class("bp-wizard-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    let close = paint::icon_button(Glyph::Close, 16, "Close");
    header.append(&back);
    header.append(&title);
    header.append(&close);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.add_css_class("bp-wizard-body");
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&content));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&header);
    root.append(&scroller);
    window.set_child(Some(&root));

    let wizard = Rc::new(WizardState {
        state: state.clone(),
        window: window.clone(),
        title,
        content: content.clone(),
        back: back.clone(),
        provisioner,
        session: RefCell::new(None),
        network_key: RefCell::new(None),
        existing_login: RefCell::new(existing_login),
        timer: RefCell::new(None),
        poll_tick: Cell::new(0),
    });
    *state.wizard.borrow_mut() = Some(window.clone());
    CURRENT.with(|c| *c.borrow_mut() = Some(wizard.clone()));

    {
        let weak = Rc::downgrade(&wizard);
        close.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
    }
    {
        let weak = Rc::downgrade(&wizard);
        back.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.go_back();
            }
        });
    }
    {
        let weak = Rc::downgrade(&wizard);
        let weak_state = Rc::downgrade(state);
        window.connect_close_request(move |_| {
            if let Some(w) = weak.upgrade() {
                w.stop_timer();
                w.cancel_session();
            }
            if let Some(state) = weak_state.upgrade() {
                *state.wizard.borrow_mut() = None;
            }
            CURRENT.with(|c| c.borrow_mut().take());
            gtk::glib::Propagation::Proceed
        });
    }

    if let Some(network) = network {
        wizard.start_for_network(bridge_key(network));
    } else {
        wizard.show_networks();
    }
    window.present();
}

fn bridge_key(network: Network) -> &'static str {
    match network {
        Network::IMessage => "imessage",
        Network::Sms => "gmessages",
        Network::WhatsApp => "whatsapp",
        Network::Signal => "signal",
        Network::Telegram => "telegram",
        Network::Discord => "discord",
        Network::Other => "slack",
    }
}

fn network_for_key(key: &str) -> Network {
    Network::from_bridge_id(key)
}

impl WizardState {
    fn clear_content(&self) {
        while let Some(child) = self.content.first_child() {
            self.content.remove(&child);
        }
    }

    fn set_title(&self, text: &str) {
        self.title.set_label(text);
    }

    fn show_networks(self: &Rc<Self>) {
        self.stop_timer();
        self.cancel_session();
        *self.session.borrow_mut() = None;
        *self.network_key.borrow_mut() = None;
        *self.existing_login.borrow_mut() = None;
        self.back.set_visible(false);
        self.set_title("Add an account");
        self.clear_content();

        let intro = gtk::Label::new(Some(
            "Connect a chat network. Beeper links it as a device, so you keep using the app on your phone.",
        ));
        intro.add_css_class("bp-wizard-intro");
        intro.set_wrap(true);
        intro.set_max_width_chars(56);
        intro.set_xalign(0.0);
        self.content.append(&intro);

        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        list.add_css_class("bp-network-list");
        for key in WIZARD_NETWORKS {
            let network = network_for_key(key);
            let row = gtk::Button::new();
            row.add_css_class("bp-network-row");
            let inner = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let badge = paint::network_badge(network, 28, None);
            let texts = gtk::Box::new(gtk::Orientation::Vertical, 1);
            texts.set_hexpand(true);
            let name = gtk::Label::new(Some(&provision::network_label(key)));
            name.add_css_class("bp-network-name");
            name.set_xalign(0.0);
            let blurb = gtk::Label::new(Some(network_blurb(key)));
            blurb.add_css_class("bp-network-blurb");
            blurb.set_xalign(0.0);
            blurb.set_ellipsize(gtk::pango::EllipsizeMode::End);
            texts.append(&name);
            texts.append(&blurb);
            inner.append(&badge);
            inner.append(&texts);
            let chevron = paint::icon_themed(Glyph::ChevronRight, 14);
            inner.append(&chevron);
            row.set_child(Some(&inner));
            let weak = Rc::downgrade(self);
            let key = key.to_string();
            row.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.start_for_network(&key);
                }
            });
            list.append(&row);
        }
        self.content.append(&list);
    }

    fn start_for_network(self: &Rc<Self>, key: &str) {
        self.stop_timer();
        self.cancel_session();
        *self.session.borrow_mut() = None;
        *self.network_key.borrow_mut() = Some(key.to_owned());
        self.back.set_visible(true);
        self.set_title(&format!("Connect {}", provision::network_label(key)));
        match self.provisioner.flows(key) {
            Ok(flows) if flows.is_empty() => {
                self.show_error("This bridge offers no login methods.");
            }
            Ok(flows) if flows.len() == 1 => {
                let flow = flows[0].clone();
                self.start_flow(key, &flow.id);
            }
            Ok(flows) => self.show_flows(key, flows),
            Err(err) => self.show_error(&format!("{err}")),
        }
    }

    fn show_flows(self: &Rc<Self>, key: &str, flows: Vec<LoginFlow>) {
        self.clear_content();
        self.set_title(&format!("Connect {}", provision::network_label(key)));
        let intro = gtk::Label::new(Some("Choose how you want to link this account."));
        intro.add_css_class("bp-wizard-intro");
        intro.set_xalign(0.0);
        self.content.append(&intro);
        for flow in flows {
            let card = gtk::Button::new();
            card.add_css_class("bp-flow-card");
            let boxed = gtk::Box::new(gtk::Orientation::Vertical, 3);
            let name = gtk::Label::new(Some(flow.display_name()));
            name.add_css_class("bp-flow-name");
            name.set_xalign(0.0);
            let desc = gtk::Label::new(Some(&flow.description));
            desc.add_css_class("bp-flow-desc");
            desc.set_xalign(0.0);
            desc.set_wrap(true);
            desc.set_max_width_chars(48);
            boxed.append(&name);
            if !flow.description.is_empty() {
                boxed.append(&desc);
            }
            card.set_child(Some(&boxed));
            let weak = Rc::downgrade(self);
            let key = key.to_string();
            let flow_id = flow.id.clone();
            card.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.start_flow(&key, &flow_id);
                }
            });
            self.content.append(&card);
        }
    }

    fn start_flow(self: &Rc<Self>, key: &str, flow: &str) {
        let existing = self.existing_login.borrow().clone();
        match LoginSession::start(self.provisioner.as_ref(), key, flow, existing.as_deref()) {
            Ok(session) => {
                *self.session.borrow_mut() = Some(session);
                self.poll_tick.set(0);
                self.render_step();
                self.start_timer();
            }
            Err(err) => self.show_error(&format!("{err}")),
        }
    }

    fn start_timer(self: &Rc<Self>) {
        self.stop_timer();
        let weak = Rc::downgrade(self);
        let id = gtk::glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
            let Some(w) = weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            if w.session.borrow().is_none() {
                return gtk::glib::ControlFlow::Break;
            }
            {
                let mut session = w.session.borrow_mut();
                let Some(s) = session.as_mut() else {
                    return gtk::glib::ControlFlow::Break;
                };
                if s.status.is_terminal() {
                    return gtk::glib::ControlFlow::Break;
                }
                if s.timed_out() {
                    s.expire(Instant::now());
                }
            }
            let should_poll = w
                .session
                .borrow()
                .as_ref()
                .is_some_and(|s| s.step.step_type == StepType::DisplayAndWait);
            let terminal = w
                .session
                .borrow()
                .as_ref()
                .is_some_and(|s| s.status.is_terminal());
            if terminal {
                w.render_step();
                return gtk::glib::ControlFlow::Break;
            }
            if should_poll {
                w.poll_tick.set(w.poll_tick.get() + 1);
                if w.poll_tick.get() % 2 == 0 {
                    let polled = {
                        let mut session = w.session.borrow_mut();
                        let Some(s) = session.as_mut() else {
                            return gtk::glib::ControlFlow::Break;
                        };
                        match s.poll(w.provisioner.as_ref()) {
                            Ok(_) => {
                                s.status.is_terminal()
                                    || s.step.step_type != StepType::DisplayAndWait
                            }
                            Err(err) => {
                                let _ = err;
                                true
                            }
                        }
                    };
                    if polled {
                        w.render_step();
                    } else {
                        w.update_expiry();
                    }
                } else {
                    w.update_expiry();
                }
            }
            gtk::glib::ControlFlow::Continue
        });
        *self.timer.borrow_mut() = Some(id);
    }

    fn stop_timer(&self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
    }

    fn cancel_session(&self) {
        if let Some(session) = self.session.borrow_mut().as_mut()
            && !session.status.is_terminal()
        {
            let _ = session.cancel(self.provisioner.as_ref());
        }
    }

    fn update_expiry(&self) {
        let session = self.session.borrow();
        let Some(session) = session.as_ref() else {
            return;
        };
        let remaining = session.remaining_at(Instant::now()).as_secs();
        // The expiry hint is the last child of the step body, class bp-expiry.
        let mut child = self.content.last_child();
        while let Some(c) = child {
            if c.has_css_class("bp-expiry")
                && let Some(label) = c.downcast_ref::<gtk::Label>()
            {
                label.set_label(&format!(
                    "This login expires in {:02}:{:02}",
                    remaining / 60,
                    remaining % 60
                ));
                break;
            }
            child = c.prev_sibling();
        }
    }

    fn go_back(self: &Rc<Self>) {
        let has_history = self
            .session
            .borrow()
            .as_ref()
            .is_some_and(|s| !s.history.is_empty());
        if has_history {
            {
                let mut session = self.session.borrow_mut();
                if let Some(s) = session.as_mut() {
                    let _ = s.back(self.provisioner.as_ref());
                }
            }
            self.render_step();
            return;
        }
        let key = self.network_key.borrow().clone();
        let has_flows = key
            .as_deref()
            .and_then(|k| self.provisioner.flows(k).ok())
            .is_some_and(|f| f.len() > 1);
        if has_flows {
            if let Some(key) = key {
                self.start_for_network(&key);
            }
        } else {
            self.show_networks();
        }
    }

    fn render_step(self: &Rc<Self>) {
        let step = match self.session.borrow().as_ref() {
            Some(s) => s.step.clone(),
            None => return,
        };
        self.clear_content();
        self.set_title(&format!(
            "Connect {}",
            provision::network_label(
                self.network_key
                    .borrow()
                    .as_deref()
                    .unwrap_or(step.step_id.as_str())
            )
        ));

        if step.error.is_some() || step.step_type == StepType::Complete && step.complete.is_none() {
            self.show_error(
                &step
                    .error
                    .as_ref()
                    .map(|e| e.message.clone())
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "The bridge rejected this login.".into()),
            );
            return;
        }

        match step.step_type {
            StepType::UserInput => self.render_user_input(&step),
            StepType::DisplayAndWait => self.render_display(&step),
            StepType::Cookies => self.render_cookies(&step),
            StepType::Complete => self.render_complete(&step),
            StepType::Webauthn => self
                .show_error("Passkey logins are not supported in this build. Try another method."),
            StepType::ClientHttp => {
                self.show_error("This bridge needs a browser hand-off, which is not supported yet.")
            }
        }
    }

    fn header_block(self: &Rc<Self>, eyebrow: &str, title: &str, instructions: &str) {
        let kicker = gtk::Label::new(Some(eyebrow));
        kicker.add_css_class("bp-wizard-kicker");
        kicker.set_xalign(0.0);
        let heading = gtk::Label::new(Some(title));
        heading.add_css_class("bp-wizard-heading");
        heading.set_xalign(0.0);
        heading.set_wrap(true);
        let body = gtk::Label::new(Some(instructions));
        body.add_css_class("bp-wizard-instructions");
        body.set_xalign(0.0);
        body.set_wrap(true);
        body.set_max_width_chars(54);
        self.content.append(&kicker);
        self.content.append(&heading);
        if !instructions.is_empty() {
            self.content.append(&body);
        }
    }

    fn expiry_hint(self: &Rc<Self>) {
        let remaining = self
            .session
            .borrow()
            .as_ref()
            .map(|s| s.remaining_at(Instant::now()).as_secs())
            .unwrap_or(0);
        let label = gtk::Label::new(Some(&format!(
            "This login expires in {:02}:{:02}",
            remaining / 60,
            remaining % 60
        )));
        label.add_css_class("bp-expiry");
        label.set_xalign(0.0);
        self.content.append(&label);
    }

    fn render_user_input(self: &Rc<Self>, step: &ProvisionStep) {
        let Some(input) = step.user_input.clone() else {
            self.show_error("The bridge sent an empty form.");
            return;
        };
        self.header_block(
            "STEP · SIGN IN",
            input
                .fields
                .first()
                .map(|f| f.effective_label())
                .as_deref()
                .unwrap_or("Your details"),
            &step.instructions,
        );
        let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
        form.add_css_class("bp-form");
        let mut entries: Vec<(String, gtk::Entry)> = Vec::new();
        for field in &input.fields {
            let label = gtk::Label::new(Some(&field.effective_label()));
            label.add_css_class("bp-field-label");
            label.set_xalign(0.0);
            form.append(&label);
            let entry = gtk::Entry::new();
            if field.is_password() {
                entry.set_visibility(false);
                entry.set_input_purpose(gtk::InputPurpose::Password);
            } else if field.is_phone() {
                entry.set_input_purpose(gtk::InputPurpose::Phone);
            } else if field.is_email() {
                entry.set_input_purpose(gtk::InputPurpose::Email);
            } else if field.is_numeric_code() {
                entry.set_input_purpose(gtk::InputPurpose::Digits);
                entry.set_max_length(8);
            }
            entry.add_css_class("bp-field");
            entry.set_placeholder_text(Some(if field.placeholder.is_empty() {
                " "
            } else {
                &field.placeholder
            }));
            if !field.initial_value.is_empty() {
                entry.set_text(&field.initial_value);
            }
            form.append(&entry);
            if field.is_numeric_code() {
                let hint =
                    gtk::Label::new(Some("Digits only · sent to your phone or authenticator"));
                hint.add_css_class("bp-field-hint");
                hint.set_xalign(0.0);
                form.append(&hint);
            }
            entries.push((field.id.clone(), entry));
        }
        self.content.append(&form);

        let submit = gtk::Button::with_label("Continue");
        submit.add_css_class("bp-wizard-primary");
        submit.set_halign(gtk::Align::Fill);
        submit.set_margin_top(14);
        self.content.append(&submit);
        let cancel = gtk::Button::with_label("Cancel");
        cancel.add_css_class("bp-wizard-secondary");
        self.content.append(&cancel);
        self.expiry_hint();

        {
            let weak = Rc::downgrade(self);
            let entries = entries.clone();
            submit.connect_clicked(move |_| {
                let Some(w) = weak.upgrade() else {
                    return;
                };
                let mut values = BTreeMap::new();
                for (id, entry) in &entries {
                    values.insert(id.clone(), entry.text().to_string());
                }
                let result = {
                    let mut session = w.session.borrow_mut();
                    let Some(s) = session.as_mut() else {
                        return;
                    };
                    s.submit(w.provisioner.as_ref(), &values).map(|_| ())
                };
                if let Err(err) = result {
                    w.inline_error(&format!("{err}"));
                } else {
                    w.render_step();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            cancel.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.close();
                }
            });
        }
        if let Some((_, first)) = entries.first() {
            first.grab_focus();
        }
    }

    fn render_display(self: &Rc<Self>, step: &ProvisionStep) {
        let Some(display) = step.display_and_wait.clone() else {
            self.show_error("The bridge sent an empty display step.");
            return;
        };
        self.header_block(
            "STEP · LINK DEVICE",
            "Waiting for your phone",
            &step.instructions,
        );
        match display.display_type {
            DisplayKind::Qr => {
                let Some(payload) = display.qr_payload() else {
                    self.show_error("The bridge sent an empty QR code.");
                    return;
                };
                let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
                card.add_css_class("bp-qr-card");
                card.set_halign(gtk::Align::Center);
                let area = gtk::DrawingArea::new();
                area.set_content_width(248);
                area.set_content_height(248);
                let payload = payload.to_owned();
                area.set_draw_func(move |_a, cr, w, h| {
                    draw_qr(cr, w, h, &payload);
                });
                card.append(&area);
                self.content.append(&card);
                let hint = gtk::Label::new(Some(
                    "Point your phone's camera at this code. It refreshes automatically.",
                ));
                hint.add_css_class("bp-wizard-hint");
                hint.set_wrap(true);
                hint.set_xalign(0.5);
                self.content.append(&hint);
            }
            DisplayKind::Code => {
                let code = display.pairing_code().unwrap_or_default();
                let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
                card.add_css_class("bp-pair-card");
                let label = gtk::Label::new(Some(&spaced_code(code)));
                label.add_css_class("bp-pair-code");
                let sub = gtk::Label::new(Some(
                    "Open the app on your phone → Linked devices → Link with phone number, then type this code.",
                ));
                sub.add_css_class("bp-wizard-hint");
                sub.set_wrap(true);
                sub.set_xalign(0.5);
                card.append(&label);
                card.append(&sub);
                let copy = gtk::Button::with_label("Copy code");
                copy.add_css_class("bp-wizard-secondary");
                copy.set_halign(gtk::Align::Center);
                let code_c = code.to_owned();
                copy.connect_clicked(move |_| {
                    if let Some(display) = gtk::gdk::Display::default() {
                        display.clipboard().set_text(&code_c);
                    }
                });
                card.append(&copy);
                self.content.append(&card);
            }
            DisplayKind::Emoji => {
                let label = gtk::Label::new(Some(display.emoji().unwrap_or("🔐")));
                label.add_css_class("bp-emoji-code");
                label.set_halign(gtk::Align::Center);
                self.content.append(&label);
            }
            DisplayKind::Nothing => {
                let spinner = gtk::Spinner::new();
                spinner.set_size_request(26, 26);
                spinner.start();
                spinner.set_halign(gtk::Align::Center);
                self.content.append(&spinner);
            }
        }
        let waiting = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        waiting.add_css_class("bp-waiting");
        waiting.set_halign(gtk::Align::Center);
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(14, 14);
        spinner.start();
        let label = gtk::Label::new(Some("Waiting for your phone…"));
        label.add_css_class("bp-waiting-label");
        waiting.append(&spinner);
        waiting.append(&label);
        self.content.append(&waiting);

        let cancel = gtk::Button::with_label("Cancel");
        cancel.add_css_class("bp-wizard-secondary");
        cancel.set_margin_top(12);
        self.content.append(&cancel);
        self.expiry_hint();
        let weak = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
        });
    }

    fn render_cookies(self: &Rc<Self>, step: &ProvisionStep) {
        let Some(cookies) = step.cookies.clone() else {
            self.show_error("The bridge sent an empty cookie step.");
            return;
        };
        self.header_block(
            "STEP · BROWSER SESSION",
            "Sign in with cookies",
            &step.instructions,
        );
        let warning = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        warning.add_css_class("bp-cookie-warning");
        let icon = paint::icon_themed(Glyph::Info, 16);
        let text = gtk::Label::new(Some(
            "Web login is not supported yet in this build — paste the cookies instead.",
        ));
        text.set_wrap(true);
        text.set_xalign(0.0);
        text.set_hexpand(true);
        warning.append(&icon);
        warning.append(&text);
        self.content.append(&warning);

        let url = gtk::Label::new(Some(&cookies.url));
        url.add_css_class("bp-cookie-url");
        url.set_selectable(true);
        url.set_xalign(0.0);
        self.content.append(&url);

        let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
        form.add_css_class("bp-form");
        let mut entries: Vec<(String, gtk::Entry)> = Vec::new();
        for field in &cookies.fields {
            let label = gtk::Label::new(Some(field.display_name()));
            label.add_css_class("bp-field-label");
            label.set_xalign(0.0);
            form.append(&label);
            let entry = gtk::Entry::new();
            entry.add_css_class("bp-field");
            entry.set_placeholder_text(Some(&format!("{} value", field.kind())));
            form.append(&entry);
            entries.push((field.id.clone(), entry));
        }
        self.content.append(&form);

        let paste_label = gtk::Label::new(Some("Paste a Cookie header (name=value; name=value)"));
        paste_label.add_css_class("bp-field-label");
        paste_label.set_xalign(0.0);
        self.content.append(&paste_label);
        let paste = gtk::TextView::new();
        paste.add_css_class("bp-cookie-paste");
        paste.set_wrap_mode(gtk::WrapMode::WordChar);
        paste.set_size_request(-1, 84);
        let paste_scroll = gtk::ScrolledWindow::new();
        paste_scroll.set_child(Some(&paste));
        paste_scroll.add_css_class("bp-cookie-paste-scroll");
        self.content.append(&paste_scroll);
        let apply = gtk::Button::with_label("Fill from pasted header");
        apply.add_css_class("bp-wizard-secondary");
        apply.set_halign(gtk::Align::Start);
        self.content.append(&apply);

        {
            let entries = entries.clone();
            let paste = paste.clone();
            apply.connect_clicked(move |_| {
                let buffer = paste.buffer();
                let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
                let map = parse_cookie_header(&text);
                for (id, entry) in &entries {
                    if let Some(value) = map.get(id) {
                        entry.set_text(value);
                    }
                }
            });
        }

        let submit = gtk::Button::with_label("Continue");
        submit.add_css_class("bp-wizard-primary");
        submit.set_margin_top(14);
        self.content.append(&submit);
        let cancel = gtk::Button::with_label("Cancel");
        cancel.add_css_class("bp-wizard-secondary");
        self.content.append(&cancel);
        self.expiry_hint();

        {
            let weak = Rc::downgrade(self);
            let entries = entries.clone();
            submit.connect_clicked(move |_| {
                let Some(w) = weak.upgrade() else {
                    return;
                };
                let mut values = BTreeMap::new();
                for (id, entry) in &entries {
                    values.insert(id.clone(), entry.text().to_string());
                }
                let result = {
                    let mut session = w.session.borrow_mut();
                    let Some(s) = session.as_mut() else {
                        return;
                    };
                    s.submit(w.provisioner.as_ref(), &values).map(|_| ())
                };
                if let Err(err) = result {
                    w.inline_error(&format!("{err}"));
                } else {
                    w.render_step();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            cancel.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.close();
                }
            });
        }
    }

    fn render_complete(self: &Rc<Self>, step: &ProvisionStep) {
        self.stop_timer();
        self.clear_content();
        let network = self
            .network_key
            .borrow()
            .as_deref()
            .map(provision::network_label)
            .unwrap_or_else(|| "Network".into());
        self.set_title(&format!("{network} connected"));
        let done = gtk::Box::new(gtk::Orientation::Vertical, 10);
        done.add_css_class("bp-wizard-done");
        done.set_valign(gtk::Align::Center);
        let halo = gtk::Box::new(gtk::Orientation::Vertical, 0);
        halo.add_css_class("bp-done-halo");
        halo.set_halign(gtk::Align::Center);
        let check = paint::icon(Glyph::Check, 34, (1.0, 1.0, 1.0), 1.0);
        check.set_halign(gtk::Align::Center);
        check.set_valign(gtk::Align::Center);
        halo.append(&check);
        let heading = gtk::Label::new(Some(&format!("{network} is connected")));
        heading.add_css_class("bp-wizard-heading");
        heading.set_halign(gtk::Align::Center);
        let sub = gtk::Label::new(Some(
            "Your chats will appear in the inbox as the bridge imports them.",
        ));
        sub.add_css_class("bp-wizard-instructions");
        sub.set_wrap(true);
        sub.set_justify(gtk::Justification::Center);
        done.append(&halo);
        done.append(&heading);
        done.append(&sub);
        if let Some(complete) = &step.complete
            && !complete.remote_id.is_empty()
        {
            let id = gtk::Label::new(Some(&complete.remote_id));
            id.add_css_class("bp-wizard-hint");
            id.set_halign(gtk::Align::Center);
            done.append(&id);
        }
        let finish = gtk::Button::with_label("Done");
        finish.add_css_class("bp-wizard-primary");
        finish.set_halign(gtk::Align::Center);
        finish.set_margin_top(12);
        done.append(&finish);
        self.content.append(&done);

        let network_key = self.network_key.borrow().clone();
        {
            let weak = Rc::downgrade(self);
            finish.connect_clicked(move |_| {
                let Some(w) = weak.upgrade() else {
                    return;
                };
                if let Some(key) = &network_key {
                    let network = network_for_key(key);
                    let label = provision::network_label(key);
                    w.state.add_connected_account(network, &label);
                }
                w.close();
            });
        }
    }

    fn show_error(self: &Rc<Self>, message: &str) {
        self.stop_timer();
        self.clear_content();
        let boxed = gtk::Box::new(gtk::Orientation::Vertical, 10);
        boxed.add_css_class("bp-wizard-error");
        let icon = paint::icon_themed(Glyph::Info, 28);
        icon.set_halign(gtk::Align::Center);
        let title = gtk::Label::new(Some("Couldn't connect"));
        title.add_css_class("bp-wizard-heading");
        title.set_halign(gtk::Align::Center);
        let body = gtk::Label::new(Some(message));
        body.add_css_class("bp-wizard-instructions");
        body.set_wrap(true);
        body.set_justify(gtk::Justification::Center);
        body.set_max_width_chars(48);
        body.set_halign(gtk::Align::Center);
        boxed.append(&icon);
        boxed.append(&title);
        boxed.append(&body);

        let retry = gtk::Button::with_label("Try again");
        retry.add_css_class("bp-wizard-primary");
        retry.set_halign(gtk::Align::Center);
        retry.set_margin_top(10);
        let close = gtk::Button::with_label("Close");
        close.add_css_class("bp-wizard-secondary");
        close.set_halign(gtk::Align::Center);
        boxed.append(&retry);
        boxed.append(&close);
        self.content.append(&boxed);

        {
            let weak = Rc::downgrade(self);
            retry.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    if let Some(key) = w.network_key.borrow().clone() {
                        w.start_for_network(&key);
                    } else {
                        w.show_networks();
                    }
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            close.connect_clicked(move |_| {
                if let Some(w) = weak.upgrade() {
                    w.close();
                }
            });
        }
    }

    fn inline_error(self: &Rc<Self>, message: &str) {
        let label = gtk::Label::new(Some(message));
        label.add_css_class("bp-wizard-error-inline");
        label.set_wrap(true);
        label.set_xalign(0.0);
        self.content.append(&label);
    }

    fn close(self: &Rc<Self>) {
        self.stop_timer();
        self.cancel_session();
        *self.state.wizard.borrow_mut() = None;
        self.window.destroy();
        CURRENT.with(|c| c.borrow_mut().take());
    }
}

fn network_blurb(key: &str) -> &'static str {
    match key {
        "whatsapp" => "Scan a QR code or link with a phone number",
        "signal" => "Link this desktop as a Signal device",
        "gmessages" => "Pair Google Messages from your Android phone",
        "imessage" => "Sign in with your Apple ID and 2FA",
        "telegram" => "Sign in with your phone number",
        "discord" => "Scan a QR code from the Discord app",
        "slack" => "Paste a browser session (web login not supported yet)",
        _ => "Link this account",
    }
}

fn spaced_code(code: &str) -> String {
    let compact: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    compact
        .as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_cookie_header(text: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for part in text.split([';', '\n']) {
        if let Some((name, value)) = part.split_once('=') {
            let name = name.trim();
            let value = value.trim();
            if !name.is_empty() && !value.is_empty() {
                out.insert(name.to_owned(), value.to_owned());
            }
        }
    }
    out
}

/// Native QR rendering with a white quiet zone; no image crate involved.
fn draw_qr(cr: &gtk::cairo::Context, w: i32, h: i32, payload: &str) {
    let (wf, hf) = (w as f64, h as f64);
    cr.set_source_rgb(1.0, 1.0, 1.0);
    paint::round_rect(cr, 0.0, 0.0, wf, hf, 14.0);
    let _ = cr.fill();
    let Ok(code) = qrcode::QrCode::new(payload.as_bytes()) else {
        return;
    };
    let modules = code.width();
    let quiet = 4usize;
    let total = (modules + quiet * 2) as f64;
    let cell = wf.min(hf) / total;
    let off_x = (wf - cell * total) / 2.0 + cell * quiet as f64;
    let off_y = (hf - cell * total) / 2.0 + cell * quiet as f64;
    cr.set_source_rgb(0.06, 0.055, 0.08);
    for (i, color) in code.to_colors().iter().enumerate() {
        if *color == qrcode::types::Color::Dark {
            let x = (i % modules) as f64;
            let y = (i / modules) as f64;
            cr.rectangle(off_x + x * cell, off_y + y * cell, cell + 0.2, cell + 0.2);
        }
    }
    let _ = cr.fill();
}

/// Dev/screenshot hook: jump straight to a specific wizard state.
pub fn preview(state: &Rc<AppState>, which: &str) {
    let (key, flow, advance): (&str, &str, usize) = match which {
        "wizard-whatsapp-qr" => ("whatsapp", "qr", 0),
        "wizard-whatsapp-pair" => ("whatsapp", "pairing", 1),
        "wizard-signal-qr" => ("signal", "default", 0),
        "wizard-gm-qr" => ("gmessages", "default", 0),
        "wizard-imessage-form" => ("imessage", "default", 0),
        "wizard-cookies" => ("slack", "default", 1),
        "wizard-complete" => ("signal", "default", 2),
        _ => ("whatsapp", "qr", 0),
    };
    open(state, Some(network_for_key(key)), None);
    let Some(w) = CURRENT.with(|c| c.borrow().clone()) else {
        return;
    };
    w.start_flow(key, flow);
    for _ in 0..advance {
        let mut session = w.session.borrow_mut();
        let Some(s) = session.as_mut() else {
            break;
        };
        if s.step.step_type == StepType::Complete {
            break;
        }
        let values = s
            .step
            .user_input
            .as_ref()
            .map(|input| {
                input
                    .fields
                    .iter()
                    .map(|f| {
                        let value = if f.is_phone() {
                            "+1 415 555 0100"
                        } else if f.is_email() {
                            "you@example.com"
                        } else if f.is_password() {
                            "correct-horse"
                        } else if f.is_numeric_code() {
                            "123456"
                        } else {
                            "demo"
                        };
                        (f.id.clone(), value.to_owned())
                    })
                    .collect()
            })
            .unwrap_or_default();
        if s.step.step_type == StepType::DisplayAndWait {
            let _ = s.poll(w.provisioner.as_ref());
            let _ = s.poll(w.provisioner.as_ref());
        } else {
            let _ = s.submit(w.provisioner.as_ref(), &values);
        }
    }
    w.render_step();
}
