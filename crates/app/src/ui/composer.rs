//! Composer: auto-growing text view, Enter-to-send, reply/edit bar, attachment
//! staging, emoji chooser, per-chat drafts.
//!
//! The text view lives in a `GtkScrolledWindow` with `propagate-natural-height`
//! and a maximum content height. Growing is then handled by GTK's own height
//! measurement (the old code called `set_height_request()` from inside the
//! buffer-changed signal, which could leave the text node allocated outside the
//! visible frame — QA saw a blank input on one build).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;

use crate::model::Network;
use crate::paint::{self, Glyph};
use crate::ui::emoji::{EmojiAutocomplete, EmojiPicker};
use beeper_lite_core::emoji as emoji_data;

/// Desktop cap for the growing input (~40 % of a 860 px chat pane, per spec).
pub const MAX_INPUT_HEIGHT_DESKTOP: i32 = 260;
/// Compact side-window cap (a whole line is expensive below 640 px wide).
pub const MAX_INPUT_HEIGHT_COMPACT: i32 = 104;

pub struct Composer {
    pub root: gtk::Box,
    pub text: gtk::TextView,
    scroller: gtk::ScrolledWindow,
    send_btn: gtk::Button,
    placeholder: gtk::Label,
    badge_holder: gtk::Box,
    reply_bar: gtk::Box,
    reply_sender: gtk::Label,
    reply_excerpt: gtk::Label,
    attach_btn: gtk::Button,
    pending: gtk::Box,
    pending_label: gtk::Label,
    tip: gtk::Label,
    /// Shared emoji dataset: picker grid and `:name:` completion agree on
    /// recents and skin tone.
    emoji_store: Rc<emoji_data::Store>,
    emoji_picker: Rc<EmojiPicker>,
    emoji_auto: Rc<EmojiAutocomplete>,
    read_only: Rc<Cell<bool>>,
    /// Per-chat capability: text may be composed (room_features).
    compose: Rc<Cell<bool>>,
    /// Per-chat capability: replies are supported by the network.
    reply_ok: Rc<Cell<bool>>,
    live_mode: Rc<Cell<bool>>,
    compact: Rc<Cell<bool>>,
    editing: Rc<Cell<bool>>,
    on_send: RefCell<Option<Box<dyn Fn(String)>>>,
    on_draft: RefCell<Option<Box<dyn Fn(String)>>>,
    on_up_empty: RefCell<Option<Box<dyn Fn()>>>,
    pub on_typing: RefCell<Option<Box<dyn Fn()>>>,
    /// Text captured when an edit started, so Esc can put it back.
    text_before_edit: RefCell<String>,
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
        let reply_close = paint::icon_button(Glyph::Close, 12, "Cancel  ·  Esc");
        reply_bar.append(&reply_accent);
        reply_bar.append(&reply_texts);
        reply_bar.append(&reply_close);

        // staged attachment chip (mock only; nothing is ever uploaded)
        let pending = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        pending.add_css_class("bp-pending");
        pending.set_visible(false);
        let pending_icon = paint::icon_themed(Glyph::Attach, 13);
        let pending_label = gtk::Label::new(None);
        pending_label.add_css_class("bp-pending-label");
        pending_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        pending_label.set_hexpand(true);
        pending_label.set_xalign(0.0);
        let pending_close = paint::icon_button(Glyph::Close, 11, "Remove attachment");
        pending.append(&pending_icon);
        pending.append(&pending_label);
        pending.append(&pending_close);

        // composer shell
        let shell = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        shell.add_css_class("bp-composer");

        let attach = gtk::Button::new();
        attach.add_css_class("bp-compbtn");
        attach.set_child(Some(&paint::icon_themed(Glyph::Attach, 18)));
        attach.set_tooltip_text(Some("Attach a file"));
        attach.set_valign(gtk::Align::Center);

        let emoji_btn = gtk::Button::new();
        emoji_btn.add_css_class("bp-compbtn");
        emoji_btn.set_child(Some(&paint::icon_themed(Glyph::Smile, 18)));
        emoji_btn.set_tooltip_text(Some("Emoji & stickers"));
        emoji_btn.set_valign(gtk::Align::Center);

        let text = gtk::TextView::new();
        text.set_wrap_mode(gtk::WrapMode::WordChar);
        text.set_accepts_tab(false);
        text.set_top_margin(7);
        text.set_bottom_margin(7);
        text.set_left_margin(2);
        text.set_right_margin(2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Fill);
        text.add_css_class("bp-input");

        // Auto-grow without manual height requests: the scrolled window asks
        // for the text view's natural height, clipped by the max content
        // height, and scrolls internally past the cap.
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_min_content_height(30);
        scroller.set_max_content_height(MAX_INPUT_HEIGHT_DESKTOP);
        scroller.set_has_frame(false);
        scroller.set_kinetic_scrolling(false);
        scroller.set_overlay_scrolling(false);
        scroller.set_hexpand(true);
        scroller.add_css_class("bp-input-scroll");
        scroller.set_child(Some(&text));

        let placeholder = gtk::Label::new(Some("Write a message…"));
        placeholder.set_xalign(0.0);
        placeholder.set_halign(gtk::Align::Start);
        placeholder.set_valign(gtk::Align::Center);
        placeholder.set_margin_start(5);
        placeholder.add_css_class("bp-placeholder");
        placeholder.set_can_target(false);

        let badge_holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        badge_holder.set_valign(gtk::Align::End);
        badge_holder.set_margin_bottom(9);
        badge_holder.add_css_class("bp-composer-account");

        let text_overlay = gtk::Overlay::new();
        text_overlay.set_child(Some(&scroller));
        text_overlay.add_overlay(&placeholder);
        text_overlay.set_hexpand(true);
        text_overlay.set_valign(gtk::Align::Center);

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
        left_actions.append(&emoji_btn);
        let tip = gtk::Label::new(Some("Mock backend — nothing leaves this window"));
        tip.add_css_class("bp-composer-foot");
        tip.set_hexpand(true);
        tip.set_xalign(0.0);
        bottom.append(&left_actions);
        bottom.append(&tip);

        // The picker is an inline panel above the input: reliable in the
        // headless/software-rendered Wayland session and a natural fit at
        // 400 px, where a 370 px-tall popover covers the conversation.
        let emoji_store = Rc::new(emoji_data::Store::load());
        let emoji_picker = EmojiPicker::new(emoji_store.clone());
        let emoji_auto = EmojiAutocomplete::new(emoji_store.clone());
        emoji_auto.popover.set_parent(&root);

        root.append(&emoji_picker.revealer);
        root.append(&reply_bar);
        root.append(&pending);
        root.append(&shell);
        root.append(&bottom);

        let read_only = Rc::new(Cell::new(false));
        let compose = Rc::new(Cell::new(true));
        let reply_ok = Rc::new(Cell::new(true));
        let live_mode = Rc::new(Cell::new(false));
        let compact = Rc::new(Cell::new(false));
        let editing = Rc::new(Cell::new(false));

        let this = Rc::new(Composer {
            root,
            text: text.clone(),
            scroller,
            send_btn: send_btn.clone(),
            placeholder: placeholder.clone(),
            badge_holder,
            reply_bar: reply_bar.clone(),
            reply_sender,
            reply_excerpt,
            attach_btn: attach.clone(),
            pending: pending.clone(),
            pending_label,
            tip,
            emoji_store,
            emoji_picker: emoji_picker.clone(),
            emoji_auto: emoji_auto.clone(),
            read_only: read_only.clone(),
            compose: compose.clone(),
            reply_ok: reply_ok.clone(),
            live_mode: live_mode.clone(),
            compact: compact.clone(),
            editing: editing.clone(),
            on_send: RefCell::new(None),
            on_draft: RefCell::new(None),
            on_up_empty: RefCell::new(None),
            on_typing: RefCell::new(None),
            text_before_edit: RefCell::new(String::new()),
        });

        // live-update the send button and placeholder
        let buffer = text.buffer();
        let send = send_btn.clone();
        let ph = placeholder.clone();
        let ro = read_only.clone();
        let compose_ok = compose.clone();
        buffer.connect_changed(move |b| {
            let empty = b
                .text(&b.start_iter(), &b.end_iter(), false)
                .trim()
                .is_empty();
            send.set_sensitive(!empty && !ro.get() && compose_ok.get());
            if empty || ro.get() {
                send.add_css_class("is-empty");
            } else {
                send.remove_css_class("is-empty");
            }
            ph.set_visible(empty);
        });
        send_btn.add_css_class("is-empty");

        // Enter sends, Shift+Enter inserts a newline, Esc cancels a reply/edit.
        // While the `:shortcode:` popup is open it owns Up/Down/Enter/Tab/Esc,
        // so Enter accepts an emoji instead of sending the message.
        let key = gtk::EventControllerKey::new();
        let this_send = this.clone();
        key.connect_key_pressed(move |_, keyval, _, state| {
            let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let alt = state.contains(gdk::ModifierType::ALT_MASK);
            let enter = keyval == gdk::Key::Return || keyval == gdk::Key::KP_Enter;
            let plain = !shift && !ctrl && !alt;
            if this_send.emoji_auto.is_open() {
                match keyval {
                    gdk::Key::Down if plain => {
                        this_send.emoji_auto.move_selection(1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Up if plain => {
                        this_send.emoji_auto.move_selection(-1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab if plain => {
                        this_send.emoji_auto.accept();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Escape if plain => {
                        this_send.emoji_auto.hide();
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }
            let empty = this_send.text().trim().is_empty();
            let up_empty = keyval == gdk::Key::Up && !shift && !ctrl && !alt && empty;
            if enter && !shift && !ctrl {
                this_send.submit();
                glib::Propagation::Stop
            } else if up_empty {
                // Beeper: ↑ in an empty composer edits your last message.
                if let Some(f) = this_send.on_up_empty.borrow().as_ref() {
                    f();
                }
                glib::Propagation::Stop
            } else if keyval == gdk::Key::Escape && this_send.reply_bar.get_visible() {
                this_send.cancel_reply();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        text.add_controller(key);

        // `:name:` completion follows both typing and cursor moves. Only a
        // buffer change may auto-convert a complete `:name:` (moving the caret
        // next to an existing token must not rewrite it).
        let this_emoji = Rc::downgrade(&this);
        buffer.connect_changed(move |_| {
            if let Some(p) = this_emoji.upgrade() {
                p.refresh_emoji_completion(true);
            }
        });
        let this_cursor = Rc::downgrade(&this);
        buffer.connect_notify_local(Some("cursor-position"), move |_, _| {
            if let Some(p) = this_cursor.upgrade() {
                p.refresh_emoji_completion(false);
            }
        });

        // Draft persistence: every buffer change is reported to the chat pane,
        // which keys it by chat id and updates the inbox preview.
        let this_draft = this.clone();
        buffer.connect_changed(move |_| {
            if let Some(f) = this_draft.on_draft.borrow().as_ref() {
                f(this_draft.text());
            }
            if let Some(f) = this_draft.on_typing.borrow().as_ref() {
                f();
            }
        });

        let this_btn = this.clone();
        send_btn.connect_clicked(move |_| this_btn.submit());

        // Clicking anywhere in the input row focuses the text view. GTK's
        // overlay + scrolled-window combination does not always focus the
        // nested GtkTextView on a click, which leaves typing with nowhere to go.
        let this_focus = this.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            this_focus.emoji_picker.close();
            this_focus.emoji_auto.hide();
            this_focus.focus();
        });
        text_overlay.add_controller(click);

        let this_close = this.clone();
        reply_close.connect_clicked(move |_| this_close.cancel_reply());

        // Emoji picker + `:shortcode:` completion (local insertion only; both
        // work in the read-only build). The picker is our own widget rather
        // than GtkEmojiChooser: GtkEmojiChooser is itself a popover, and the
        // old code nested it inside another popover, where GTK never allocated
        // it (the popover opened blank). We also need the same shortcode
        // dataset and recents as the completion popup.
        let this_pick = Rc::downgrade(&this);
        emoji_picker.set_on_pick(move |e| {
            if let Some(p) = this_pick.upgrade() {
                p.insert_picked_emoji(e);
            }
        });
        let picker = Rc::downgrade(&emoji_picker);
        let this_toggle = Rc::downgrade(&this);
        emoji_btn.connect_clicked(move |_| {
            if let Some(picker) = picker.upgrade() {
                if picker.is_open() {
                    picker.close();
                    // Focus goes back to the input when dismissing.
                    if let Some(p) = this_toggle.upgrade() {
                        p.focus();
                    }
                } else {
                    if let Some(p) = this_toggle.upgrade() {
                        p.emoji_auto.hide();
                    }
                    picker.open();
                }
            }
        });
        let this_accept = Rc::downgrade(&this);
        emoji_auto.set_on_accept(move |e| {
            if let Some(p) = this_accept.upgrade() {
                p.accept_emoji_completion(e);
            }
        });

        // Attach: a real file chooser. The mock stages the file as a chip; the
        // live read-only build disables the control entirely (nothing may be
        // uploaded, and there is no send path to attach it to).
        let this_attach = this.clone();
        attach.connect_clicked(move |btn| {
            if this_attach.read_only.get() {
                return;
            }
            let dialog = gtk::FileDialog::builder()
                .title("Attach a file")
                .modal(true)
                .build();
            let parent = btn.root().and_then(|r| r.downcast::<gtk::Window>().ok());
            let this = this_attach.clone();
            dialog.open(
                parent.as_ref(),
                None::<&gtk::gio::Cancellable>,
                move |res| {
                    if let Ok(file) = res
                        && let Some(path) = file.path()
                    {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file".to_string());
                        this.stage_attachment(&name);
                    }
                },
            );
        });
        let this_pending = this.clone();
        pending_close.connect_clicked(move |_| this_pending.clear_attachment());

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

    /// Called on every buffer change with the current (unsent) text.
    pub fn set_on_draft(&self, f: impl Fn(String) + 'static) {
        *self.on_draft.borrow_mut() = Some(Box::new(f));
    }

    /// Called when ↑ is pressed in an empty composer.
    pub fn set_on_up_empty(&self, f: impl Fn() + 'static) {
        *self.on_up_empty.borrow_mut() = Some(Box::new(f));
    }

    pub fn has_focus(&self) -> bool {
        self.text.has_focus()
    }

    /// Remove the last character (used when typing is routed here from a
    /// focused message label).
    pub fn delete_last_char(&self) {
        let buffer = self.text.buffer();
        let mut end = buffer.end_iter();
        let mut start = buffer.end_iter();
        if start.backward_char() {
            buffer.delete(&mut start, &mut end);
            let insert = buffer.end_iter();
            buffer.place_cursor(&insert);
        }
    }

    /// Read-only test build: the text view stays usable for copying/selection,
    /// but neither Enter nor the send button ever dispatches a message.
    pub fn set_read_only(&self, on: bool) {
        self.read_only.set(on);
        self.tip.set_label(if on {
            "Read-only build — sending is disabled"
        } else {
            "Mock backend — nothing leaves this window"
        });
        self.tip.remove_css_class("bp-composer-ro");
        if on {
            self.tip.add_css_class("bp-composer-ro");
        }
        self.tip.set_visible(!on && !self.compact.get());
        self.placeholder.set_label(if on {
            "Read-only build — sending is disabled"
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
        self.attach_btn.set_sensitive(!on);
        self.attach_btn.set_tooltip_text(Some(if on {
            "Read-only build — attachments are disabled"
        } else {
            "Attach a file"
        }));
        self.send_btn.set_sensitive(false);
        self.send_btn.add_css_class("is-empty");
        if on {
            self.clear_attachment();
        }
    }

    /// `com.beeper.room_features`: text and replies per chat. Disabling text
    /// keeps the view usable for copying but stops Enter/send.
    pub fn set_caps(&self, text: bool, reply: bool) {
        self.compose.set(text);
        self.reply_ok.set(reply);
        if !text {
            self.placeholder
                .set_label("This network doesn't support messages here");
            self.placeholder.set_visible(self.is_empty());
            self.send_btn.set_sensitive(false);
            self.send_btn.add_css_class("is-empty");
        } else if !self.read_only.get() {
            self.placeholder.set_label(if self.compact.get() {
                "Message…"
            } else {
                "Write a message…"
            });
        }
        if !reply {
            self.clear_reply();
        }
    }

    pub fn reply_supported(&self) -> bool {
        self.reply_ok.get()
    }

    /// Live account with sending enabled: the footer says so instead of the
    /// mock/read-only hint.
    pub fn set_live_mode(&self, live: bool) {
        self.live_mode.set(live);
        let text = if live {
            "Live account — sending enabled"
        } else if self.read_only.get() {
            "Read-only build — sending is disabled"
        } else {
            "Mock backend — nothing leaves this window"
        };
        self.tip.set_label(text);
        self.tip.set_visible(!self.compact.get());
    }

    /// Narrow-window tweaks: shorter placeholder, tighter padding, a lower
    /// input cap, and no mock/read-only footer (it costs a whole line in a
    /// 360 px side window).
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
        self.scroller.set_max_content_height(if on {
            MAX_INPUT_HEIGHT_COMPACT
        } else {
            MAX_INPUT_HEIGHT_DESKTOP
        });
    }

    pub fn submit(&self) {
        if self.read_only.get() || !self.compose.get() {
            return;
        }
        self.emoji_auto.hide();
        self.emoji_picker.close();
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
        self.clear_reply();
        self.clear_attachment();
        self.text.grab_focus();
    }

    pub fn text(&self) -> String {
        let b = self.text.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).to_string()
    }

    pub fn set_text(&self, text: &str) {
        self.emoji_auto.hide();
        self.text.buffer().set_text(text);
        let b = self.text.buffer();
        let end = b.end_iter();
        b.place_cursor(&end);
    }

    pub fn insert_text(&self, text: &str) {
        self.text.buffer().insert_at_cursor(text);
    }

    /// Emoji picked in the grid: insert at the caret, remember it.
    fn insert_picked_emoji(&self, emoji: &'static emoji_data::Emoji) {
        let toned = self.emoji_store.toned(emoji);
        self.emoji_store.push_recent(emoji);
        self.text.buffer().insert_at_cursor(toned.as_str());
        self.focus();
    }

    /// Emoji accepted from the `:shortcode:` popup: replace the active token
    /// (and add a trailing space) or insert at the caret if the token vanished.
    fn accept_emoji_completion(&self, emoji: &'static emoji_data::Emoji) {
        let text = self.text();
        let cursor = self.text.buffer().cursor_position() as usize;
        let toned = self.emoji_store.toned(emoji);
        self.emoji_store.push_recent(emoji);
        if let Some(t) = emoji_data::active_query(&text, cursor) {
            let (new, at) = emoji_data::apply_completion(&text, t.start, cursor, toned.as_str());
            self.set_text_at(&new, at);
        } else {
            self.text.buffer().insert_at_cursor(toned.as_str());
        }
        self.focus();
    }

    /// Drive the completion popup from the caret. `allow_convert` is false for
    /// pure cursor moves: a complete `:name:` already in the text must only be
    /// rewritten when the closing colon was just typed.
    fn refresh_emoji_completion(&self, allow_convert: bool) {
        let buffer = self.text.buffer();
        if buffer.has_selection() {
            self.emoji_auto.hide();
            return;
        }
        let text = self.text();
        let cursor = buffer.cursor_position() as usize;
        if let Some(t) = emoji_data::active_query(&text, cursor) {
            self.emoji_auto.update(t.query, self.root.width());
            return;
        }
        self.emoji_auto.hide();
        if allow_convert
            && let Some((start, end, name)) = emoji_data::complete_token(&text, cursor)
            && let Some(emoji) = emoji_data::lookup(name)
        {
            let toned = self.emoji_store.toned(emoji);
            self.emoji_store.push_recent(emoji);
            let (new, at) = emoji_data::apply_completion(&text, start, end, toned.as_str());
            self.set_text_at(&new, at);
        }
    }

    fn set_text_at(&self, text: &str, cursor: usize) {
        let buffer = self.text.buffer();
        buffer.set_text(text);
        let at = buffer.iter_at_offset(cursor.min(text.len()) as i32);
        buffer.place_cursor(&at);
    }

    pub fn is_empty(&self) -> bool {
        self.text().trim().is_empty()
    }

    pub fn clear(&self) {
        self.emoji_auto.hide();
        self.text.buffer().set_text("");
        self.clear_reply();
        self.clear_attachment();
        self.text.grab_focus();
    }

    pub fn show_reply(&self, sender: &str, excerpt: &str) {
        if !self.reply_ok.get() {
            return;
        }
        self.editing.set(false);
        self.reply_sender
            .set_label(&format!("Replying to {sender}"));
        self.reply_excerpt.set_label(excerpt);
        self.reply_bar.set_visible(true);
        self.text.grab_focus();
    }

    /// Editing an existing message: the body is put in the input and the bar
    /// explains what Enter will do. The previous draft text is restored if the
    /// user cancels.
    pub fn show_edit(&self, sender: &str, body: &str) {
        if !self.editing.get() {
            *self.text_before_edit.borrow_mut() = self.text();
        }
        self.editing.set(true);
        self.reply_sender
            .set_label(&format!("Editing your message to {sender}"));
        self.reply_excerpt.set_label(body);
        self.reply_bar.set_visible(true);
        self.set_text(body);
        self.text.grab_focus();
    }

    pub fn is_editing(&self) -> bool {
        self.editing.get()
    }

    pub fn clear_reply(&self) {
        self.reply_bar.set_visible(false);
        self.editing.set(false);
    }

    fn cancel_reply(&self) {
        if self.editing.get() {
            let previous = self.text_before_edit.borrow().clone();
            self.set_text(&previous);
        }
        self.clear_reply();
    }

    fn stage_attachment(&self, name: &str) {
        self.pending_label.set_label(name);
        self.pending.set_visible(true);
        self.pending.set_tooltip_text(Some(
            "Staged locally only — this build never uploads attachments",
        ));
    }

    fn clear_attachment(&self) {
        self.pending.set_visible(false);
        self.pending_label.set_label("");
    }

    pub fn focus(&self) {
        self.text.grab_focus();
    }
}
