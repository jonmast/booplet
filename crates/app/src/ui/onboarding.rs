//! Login + recovery-code onboarding, styled like the rest of the app.

use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;

use crate::live::auth::AuthFlow;
use crate::live::proto::AuthEvent;
use crate::paint::{self, Glyph};

pub struct Onboarding {
    pub root: gtk::Box,
    pub email: gtk::Entry,
    pub code: gtk::Entry,
    pub recovery: gtk::Entry,
    step: gtk::Stack,
    error: gtk::Label,
    spinner: gtk::Spinner,
    busy: gtk::Revealer,
    busy_label: gtk::Label,
    continue_btn: gtk::Button,
    code_btn: gtk::Button,
    recovery_btn: gtk::Button,
    skip_btn: gtk::Button,
    recovery_hint: gtk::Label,
    auth: Arc<AuthFlow>,
}

impl Onboarding {
    pub fn new(auth: Arc<AuthFlow>) -> Rc<Self> {
        let step = gtk::Stack::new();
        step.set_transition_type(gtk::StackTransitionType::SlideLeft);
        step.set_transition_duration(220);
        step.set_hexpand(true);

        let (email_page, email, continue_btn) = email_step();
        let (code_page, code, code_btn) = code_step();
        let (recovery_page, recovery, recovery_btn, skip_btn, recovery_hint) = recovery_step();
        step.add_named(&email_page, Some("email"));
        step.add_named(&code_page, Some("code"));
        step.add_named(&recovery_page, Some("recovery"));
        step.set_visible_child_name("email");

        let error = gtk::Label::new(None);
        error.add_css_class("bp-auth-error");
        error.set_wrap(true);
        error.set_xalign(0.0);
        error.set_visible(false);

        let spinner = gtk::Spinner::new();
        spinner.add_css_class("bp-auth-spinner");
        let busy_label = gtk::Label::new(Some("Working…"));
        busy_label.add_css_class("bp-auth-busy");
        let busy_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        busy_box.set_halign(gtk::Align::Center);
        busy_box.append(&spinner);
        busy_box.append(&busy_label);
        let busy = gtk::Revealer::new();
        busy.set_transition_type(gtk::RevealerTransitionType::SlideDown);
        busy.set_transition_duration(150);
        busy.set_child(Some(&busy_box));
        busy.set_reveal_child(false);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 14);
        card.add_css_class("bp-auth-card");
        card.set_valign(gtk::Align::Center);
        card.set_halign(gtk::Align::Center);
        card.append(&brand());
        card.append(&step);
        card.append(&error);
        card.append(&busy);
        let footer = gtk::Label::new(Some(
            "Read-only test build — no messages, receipts or typing will be sent.",
        ));
        footer.add_css_class("bp-auth-footer");
        footer.set_wrap(true);
        footer.set_max_width_chars(42);
        card.append(&footer);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("bp-auth");
        root.set_valign(gtk::Align::Center);
        root.set_halign(gtk::Align::Fill);
        root.append(&card);

        let this = Rc::new(Onboarding {
            root,
            email: email.clone(),
            code: code.clone(),
            recovery: recovery.clone(),
            step,
            error,
            spinner,
            busy,
            busy_label,
            continue_btn: continue_btn.clone(),
            code_btn: code_btn.clone(),
            recovery_btn: recovery_btn.clone(),
            skip_btn: skip_btn.clone(),
            recovery_hint,
            auth,
        });
        this.bind_events();
        this
    }

    fn bind_events(self: &Rc<Self>) {
        let a = self.auth.clone();
        let entry = self.email.clone();
        self.continue_btn.connect_clicked(move |_| {
            a.request_code(entry.text().to_string());
        });
        let a = self.auth.clone();
        let entry = self.email.clone();
        self.email.connect_activate(move |_| {
            a.request_code(entry.text().to_string());
        });

        let a = self.auth.clone();
        let entry = self.code.clone();
        self.code_btn.connect_clicked(move |_| {
            a.submit_code(entry.text().to_string());
        });
        let a = self.auth.clone();
        let entry = self.code.clone();
        self.code.connect_activate(move |_| {
            a.submit_code(entry.text().to_string());
        });

        let a = self.auth.clone();
        let entry = self.recovery.clone();
        self.recovery_btn.connect_clicked(move |_| {
            a.submit_recovery(entry.text().to_string());
        });
        let a = self.auth.clone();
        let entry = self.recovery.clone();
        self.recovery.connect_activate(move |_| {
            a.submit_recovery(entry.text().to_string());
        });
        let a = self.auth.clone();
        self.skip_btn.connect_clicked(move |_| a.skip_recovery());
    }

    pub fn handle(&self, event: AuthEvent) {
        match event {
            AuthEvent::CodeSent => {
                self.set_busy(false, "");
                self.show_step("code");
                self.code.grab_focus();
            }
            AuthEvent::CodeRejected(retries) => {
                self.set_busy(false, "");
                self.show_error(&format!(
                    "That code was not accepted ({retries} tries left)."
                ));
                self.code.select_region(0, -1);
                self.code.grab_focus();
            }
            AuthEvent::CodeFailed(message) => {
                self.set_busy(false, "");
                self.show_error(&message);
            }
            AuthEvent::NeedsRecovery {
                recovery_enabled: _,
            } => {
                self.set_busy(false, "");
                self.show_step("recovery");
                self.recovery_hint.set_label(
                    "Enter your Beeper recovery code to unlock encrypted history. You can skip this step.",
                );
                self.recovery.grab_focus();
            }
            AuthEvent::RecoveryDone { message } => {
                self.set_busy(true, "Opening your inbox…");
                if let Some(message) = message {
                    self.error.remove_css_class("bp-auth-error");
                    self.error.add_css_class("bp-auth-note");
                    self.error.set_label(&message);
                    self.error.set_visible(true);
                }
            }
            AuthEvent::RecoveryFailed(message) => {
                self.set_busy(false, "");
                self.show_error(&message);
                self.recovery.grab_focus();
            }
            AuthEvent::Opening => self.set_busy(true, "Opening your inbox…"),
            AuthEvent::Error(message) => {
                self.set_busy(false, "");
                self.show_error(&message);
            }
        }
    }

    /// Development/screenshot helper: jump to a step without a live request.
    pub fn preview_step(&self, name: &str) {
        if name == "recovery" {
            self.recovery_hint
                .set_label("Enter your Beeper recovery code to unlock encrypted history.");
        }
        self.show_step(name);
    }

    pub fn show_error(&self, message: &str) {
        self.error.remove_css_class("bp-auth-note");
        self.error.add_css_class("bp-auth-error");
        self.error.set_label(message);
        self.error.set_visible(true);
    }

    fn show_step(&self, name: &str) {
        self.error.set_visible(false);
        self.step.set_visible_child_name(name);
        match name {
            "email" => {
                self.continue_btn.set_sensitive(true);
                self.email.grab_focus();
            }
            "code" => {
                self.code_btn.set_sensitive(true);
                self.code.grab_focus();
            }
            "recovery" => {
                self.recovery_btn.set_sensitive(true);
                self.recovery.grab_focus();
            }
            _ => {}
        }
    }

    fn set_busy(&self, busy: bool, label: &str) {
        self.busy.set_reveal_child(busy);
        if busy {
            self.spinner.start();
            if !label.is_empty() {
                self.busy_label.set_label(label);
            }
            self.continue_btn.set_sensitive(false);
            self.code_btn.set_sensitive(false);
            self.recovery_btn.set_sensitive(false);
        } else {
            self.spinner.stop();
            self.continue_btn.set_sensitive(true);
            self.code_btn.set_sensitive(true);
            self.recovery_btn.set_sensitive(true);
        }
    }
}

fn brand() -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
    row.set_halign(gtk::Align::Center);
    row.set_margin_bottom(6);
    let mark = gtk::DrawingArea::new();
    mark.set_content_width(34);
    mark.set_content_height(34);
    mark.set_draw_func(|_a, cr, w, h| {
        let s = w.min(h) as f64;
        let g = gtk::cairo::LinearGradient::new(0.0, 0.0, s, s);
        let a = crate::util::parse_hex("#6a5bf7");
        let b = crate::util::parse_hex("#b16bf0");
        g.add_color_stop_rgba(0.0, a.0, a.1, a.2, 1.0);
        g.add_color_stop_rgba(1.0, b.0, b.1, b.2, 1.0);
        let _ = cr.set_source(&g);
        paint::round_rect(cr, 0.0, 0.0, s, s, s * 0.32);
        let _ = cr.fill();
        cr.save();
        cr.translate(s / 2.0 - 10.0, s / 2.0 - 10.0);
        paint::glyph(cr, Glyph::Spark, 20.0, (1.0, 1.0, 1.0), 1.0);
        cr.restore();
    });
    let word = gtk::Label::new(None);
    word.set_markup("<span weight=\"bold\">beeper</span> <span alpha=\"55%\">lite</span>");
    word.add_css_class("bp-auth-brand");
    row.append(&mark);
    row.append(&word);
    row
}

fn centered(children: &[&gtk::Widget]) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_halign(gtk::Align::Fill);
    page.set_margin_top(4);
    for child in children {
        page.append(*child);
    }
    page
}

fn title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("bp-auth-title");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label
}

fn subtitle(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("bp-auth-sub");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_max_width_chars(40);
    label
}

fn entry(placeholder: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.add_css_class("bp-auth-entry");
    entry.set_height_request(38);
    entry
}

fn primary(label: &str, glyph: Glyph) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("bp-auth-btn");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    row.set_halign(gtk::Align::Center);
    let text = gtk::Label::new(Some(label));
    row.append(&paint::icon(glyph, 15, (1.0, 1.0, 1.0), 1.0));
    row.append(&text);
    button.set_child(Some(&row));
    button.set_height_request(38);
    button
}

fn email_step() -> (gtk::Box, gtk::Entry, gtk::Button) {
    let email = entry("you@example.com");
    email.set_input_purpose(gtk::InputPurpose::Email);
    let button = primary("Continue", Glyph::Send);
    let page = centered(&[
        title("Sign in to Beeper").upcast_ref(),
        subtitle(
            "Use the email address on your Beeper account. We'll send a six-digit code — no password.",
        )
        .upcast_ref(),
        email.upcast_ref(),
        button.upcast_ref(),
    ]);
    (page, email, button)
}

fn code_step() -> (gtk::Box, gtk::Entry, gtk::Button) {
    let code = entry("6-digit code");
    code.set_max_length(8);
    code.set_width_chars(8);
    code.set_input_purpose(gtk::InputPurpose::Digits);
    code.add_css_class("bp-auth-code");
    let button = primary("Sign in", Glyph::Check);
    let page = centered(&[
        title("Check your email").upcast_ref(),
        subtitle("Enter the six-digit code Beeper just sent you.").upcast_ref(),
        code.upcast_ref(),
        button.upcast_ref(),
    ]);
    (page, code, button)
}

fn recovery_step() -> (gtk::Box, gtk::Entry, gtk::Button, gtk::Button, gtk::Label) {
    let recovery = entry("Recovery code");
    recovery.set_visibility(false);
    recovery.set_input_purpose(gtk::InputPurpose::Password);
    recovery.add_css_class("bp-auth-code");
    let unlock = primary("Unlock", Glyph::Check);
    let skip = gtk::Button::with_label("Skip for now");
    skip.add_css_class("bp-auth-link");
    let hint = subtitle("Enter your Beeper recovery code to unlock encrypted history.");
    let page = centered(&[
        title("Unlock your messages").upcast_ref(),
        hint.upcast_ref(),
        recovery.upcast_ref(),
        unlock.upcast_ref(),
        skip.upcast_ref(),
    ]);
    (page, recovery, unlock, skip, hint)
}
