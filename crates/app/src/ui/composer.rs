//! Composer: auto-growing text view, Enter-to-send, reply bar, network hint.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::model::Network;
use crate::paint::{self, Glyph};

pub struct Composer {
    pub root: gtk::Box,
    pub text: gtk::TextView,
    send_btn: gtk::Button,
    placeholder: gtk::Label,
    hint: gtk::Label,
    badge_holder: gtk::Box,
    reply_bar: gtk::Box,
    reply_sender: gtk::Label,
    reply_excerpt: gtk::Label,
    tip: gtk::Label,
    read_only: Rc<Cell<bool>>,
    compact: Rc<Cell<bool>>,
    on_send: RefCell<Option<Box<dyn Fn(String)>>>,
    pub on_typing: RefCell<Option<Box<dyn Fn()>>>,
}

impl Composer {
    pub fn new() -> Rc<Composer> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("bp-composer-area");

        // reply / edit bar
        let reply_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        reply_bar.add_css_class("bp-replybar");
        reply_bar.set_visible(false);
        let reply_accent = gtk::Box::new(gtk::Orientation::Vertical, 0);
        reply_accent.set_width_request(3);
        reply_accent.add_css_class("bp-replybar-accent");
        let reply_texts = gtk::Box::new(gtk::Orientation::Vertical, 1);
        reply_texts.set_hexpand(true);
        let reply_sender = gtk::Label::new(None);
        reply_sender.set_xalign(0.0);
        reply_sender.add_css_class("bp-replybar-sender");
        let reply_excerpt = gtk::Label::new(None);
        reply_excerpt.set_xalign(0.0);
        reply_excerpt.set_ellipsize(gtk::pango::EllipsizeMode::End);
        reply_excerpt.add_css_class("bp-replybar-excerpt");
        reply_texts.append(&reply_sender);
        reply_texts.append(&reply_excerpt);
        let reply_close = paint::icon_button(Glyph::Close, 12, "Cancel reply");
        reply_bar.append(&reply_accent);
        reply_bar.append(&reply_texts);
        reply_bar.append(&reply_close);

        // composer shell
        let shell = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        shell.add_css_class("bp-composer");

        let attach = gtk::Button::new();
        attach.add_css_class("bp-compbtn");
        attach.set_child(Some(&paint::icon_themed(Glyph::Attach, 18)));
        attach.set_tooltip_text(Some("Attach a file"));
        attach.set_valign(gtk::Align::Center);

        let emoji = gtk::Button::new();
        emoji.add_css_class("bp-compbtn");
        emoji.set_child(Some(&paint::icon_themed(Glyph::Smile, 18)));
        emoji.set_tooltip_text(Some("Emoji & stickers"));
        emoji.set_valign(gtk::Align::Center);

        let text = gtk::TextView::new();
        text.set_wrap_mode(gtk::WrapMode::WordChar);
        text.set_accepts_tab(false);
        text.set_top_margin(7);
        text.set_bottom_margin(7);
        text.set_left_margin(2);
        text.set_right_margin(2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        text.add_css_class("bp-input");

        let placeholder = gtk::Label::new(Some("Write a message…"));
        placeholder.set_xalign(0.0);
        placeholder.set_halign(gtk::Align::Start);
        placeholder.set_valign(gtk::Align::Start);
        placeholder.set_margin_start(4);
        placeholder.set_margin_top(16);
        placeholder.add_css_class("bp-placeholder");

        let badge_holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        badge_holder.set_valign(gtk::Align::End);
        badge_holder.set_margin_bottom(9);
        badge_holder.add_css_class("bp-composer-account");

        let hint = gtk::Label::new(Some("Enter to send · Shift+Enter for a new line"));
        hint.add_css_class("bp-composer-hint");
        hint.set_ellipsize(gtk::pango::EllipsizeMode::End);
        hint.set_visible(false);

        let text_overlay = gtk::Overlay::new();
        text_overlay.set_child(Some(&text));
        text_overlay.add_overlay(&placeholder);
        text_overlay.add_overlay(&hint);

        let send_btn = gtk::Button::new();
        send_btn.add_css_class("bp-sendbtn");
        send_btn.set_child(Some(&paint::icon(Glyph::Send, 18, (1.0, 1.0, 1.0), 1.0)));
        send_btn.set_tooltip_text(Some("Send  ·  Enter"));
        send_btn.set_valign(gtk::Align::End);
        send_btn.set_sensitive(false);

        shell.append(&text_overlay);
        shell.append(&badge_holder);
        shell.append(&send_btn);

        let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        bottom.set_margin_top(2);
        bottom.set_margin_start(2);
        let left_actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        left_actions.append(&attach);
        left_actions.append(&emoji);
        let tip = gtk::Label::new(Some("Mock backend — nothing leaves this window"));
        tip.add_css_class("bp-composer-foot");
        tip.set_hexpand(true);
        tip.set_xalign(0.0);
        bottom.append(&left_actions);
        bottom.append(&tip);

        root.append(&reply_bar);
        root.append(&shell);
        root.append(&bottom);

        let read_only = Rc::new(Cell::new(false));
        let compact = Rc::new(Cell::new(false));
        let this = Rc::new(Composer {
            root,
            text: text.clone(),
            send_btn: send_btn.clone(),
            placeholder: placeholder.clone(),
            hint,
            badge_holder,
            reply_bar: reply_bar.clone(),
            reply_sender,
            reply_excerpt,
            tip: tip.clone(),
            read_only: read_only.clone(),
            compact: compact.clone(),
            on_send: RefCell::new(None),
            on_typing: RefCell::new(None),
        });

        // live-update the send button and placeholder
        let buffer = text.buffer();
        let send = send_btn.clone();
        let ph = placeholder.clone();
        let tv = text.clone();
        let ro = read_only.clone();
        let cp = compact.clone();
        buffer.connect_changed(move |b| {
            let empty = b
                .text(&b.start_iter(), &b.end_iter(), false)
                .trim()
                .is_empty();
            send.set_sensitive(!empty && !ro.get());
            if empty || ro.get() {
                send.add_css_class("is-empty");
            } else {
                send.remove_css_class("is-empty");
            }
            ph.set_visible(empty);
            let lines = b.line_count().max(1);
            let cap = if cp.get() { 104 } else { 132 };
            let h = (lines * 20).clamp(24, cap) + 14;
            tv.set_height_request(h);
        });
        send_btn.add_css_class("is-empty");

        // Enter sends, Shift+Enter inserts a newline
        let key = gtk::EventControllerKey::new();
        let this_send = this.clone();
        key.connect_key_pressed(move |_, keyval, _, state| {
            let enter = keyval == gdk::Key::Return || keyval == gdk::Key::KP_Enter;
            if enter && !state.contains(gdk::ModifierType::SHIFT_MASK) {
                this_send.submit();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        text.add_controller(key);

        let this_btn = this.clone();
        send_btn.connect_clicked(move |_| this_btn.submit());

        let this_buf = this.clone();
        buffer.connect_changed(move |_| {
            if let Some(f) = this_buf.on_typing.borrow().as_ref() {
                f();
            }
        });

        let this_close = this.clone();
        reply_close.connect_clicked(move |_| this_close.clear_reply());
        this
    }

    pub fn set_network(&self, network: Option<Network>) {
        while let Some(child) = self.badge_holder.first_child() {
            self.badge_holder.remove(&child);
        }
        if let Some(net) = network {
            let b = paint::network_badge(net, 16, None);
            self.badge_holder.append(&b);
        }
    }

    pub fn set_on_send(&self, f: impl Fn(String) + 'static) {
        *self.on_send.borrow_mut() = Some(Box::new(f));
    }

    /// Read-only test build: the text view stays usable for copying/selection,
    /// but neither Enter nor the send button ever dispatches a message.
    pub fn set_read_only(&self, on: bool) {
        self.read_only.set(on);
        self.tip.set_label(if on {
            "Sending disabled in read-only test build"
        } else {
            "Mock backend — nothing leaves this window"
        });
        self.tip.remove_css_class("bp-composer-ro");
        if on {
            self.tip.add_css_class("bp-composer-ro");
        }
        self.tip.set_visible(!on && !self.compact.get());
        self.placeholder.set_label(if on {
            "Read-only test build — sending is disabled"
        } else if self.compact.get() {
            "Message…"
        } else {
            "Write a message…"
        });
        self.send_btn.set_tooltip_text(Some(if on {
            "Sending is disabled in this build"
        } else {
            "Send  ·  Enter"
        }));
        self.send_btn.set_sensitive(false);
        self.send_btn.add_css_class("is-empty");
    }

    /// Narrow-window tweaks: shorter placeholder, tighter padding, the mock/read-
    /// only footer is hidden (it costs a whole line in a 360 px side window).
    pub fn set_compact(&self, on: bool) {
        self.compact.set(on);
        if on {
            self.root.add_css_class("compact");
        } else {
            self.root.remove_css_class("compact");
        }
        self.tip.set_visible(!on && !self.read_only.get());
        self.placeholder.set_label(if self.read_only.get() {
            "Read-only test build"
        } else if on {
            "Message…"
        } else {
            "Write a message…"
        });
        let b = self.text.buffer();
        let lines = b.line_count().max(1);
        let h = (lines * 20).clamp(24, if on { 104 } else { 132 }) + 14;
        self.text.set_height_request(h);
    }

    pub fn submit(&self) {
        if self.read_only.get() {
            return;
        }
        let buffer = self.text.buffer();
        let text = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .trim()
            .to_string();
        if text.is_empty() {
            return;
        }
        if let Some(f) = self.on_send.borrow().as_ref() {
            f(text);
        }
        buffer.set_text("");
        self.text.grab_focus();
    }

    pub fn clear(&self) {
        self.text.buffer().set_text("");
        self.clear_reply();
        self.text.grab_focus();
    }

    pub fn show_reply(&self, sender: &str, excerpt: &str) {
        self.reply_sender.set_label(sender);
        self.reply_excerpt.set_label(excerpt);
        self.reply_bar.set_visible(true);
        self.text.grab_focus();
    }

    pub fn clear_reply(&self) {
        self.reply_bar.set_visible(false);
    }

    pub fn focus(&self) {
        self.text.grab_focus();
    }
}
