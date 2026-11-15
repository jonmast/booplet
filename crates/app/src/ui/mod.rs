//! Window assembly: boot/onboarding/shell, live event pump, shortcuts, theme.

pub mod accounts;
pub mod blur;
pub mod chat;
pub mod compact;
pub mod composer;
pub mod emoji;
pub mod inbox;
pub mod info;
pub mod onboarding;
pub mod quick;
pub mod spacebar;
pub mod viewer;
pub mod voice;
pub mod wizard;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use gtk::gdk::prelude::*;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::backend::make_backend;
use crate::live::proto::BackendEvent;
use crate::model::{ChatSummary, Network};
use crate::paint::{self, Glyph};
use crate::state::{AppState, Space};
use crate::ui::chat::ChatPane;
use crate::ui::compact::CompactShell;
use crate::ui::inbox::InboxPane;
use crate::ui::onboarding::Onboarding;
use crate::ui::quick::QuickSwitcher;
use crate::ui::spacebar::Spacebar;

const BASE_CSS: &str = include_str!("../style.css");
const LIGHT_CSS: &str = include_str!("../theme_light.css");
const DARK_CSS: &str = include_str!("../theme_dark.css");

thread_local! {
    static PROVIDER: gtk::CssProvider = gtk::CssProvider::new();
    /// Keeps the app state alive for the process lifetime; widgets hold weak
    /// references so onboarding can exist before the shell is built.
    static APP_STATE: RefCell<Option<Rc<AppState>>> = const { RefCell::new(None) };
}

pub fn install_css(display: &gdk::Display) {
    PROVIDER.with(|p| {
        gtk::style_context_add_provider_for_display(
            display,
            p,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
}

pub fn apply_theme(dark: bool) {
    paint::set_dark(dark);
    let theme = if dark { DARK_CSS } else { LIGHT_CSS };
    let css = format!("{theme}\n{BASE_CSS}");
    PROVIDER.with(|p| p.load_from_string(&css));
}

pub fn build(app: &adw::Application) -> Rc<AppState> {
    let backend = make_backend();
    let state = AppState::new(backend);

    let style_manager = adw::StyleManager::default();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("beeper")
        .default_width(1340)
        .default_height(860)
        .build();
    // A side window reopens the shape it was left in. QA can force a size.
    if let Ok(size) = std::env::var("BEEPER_WINDOW_SIZE") {
        if let Some((w, h)) = size
            .split_once('x')
            .and_then(|(w, h)| Some((w.trim().parse::<i32>().ok()?, h.trim().parse::<i32>().ok()?)))
        {
            window.set_default_size(w, h);
        }
    } else if let Some((w, h)) = crate::ui::compact::saved_window_size() {
        window.set_default_size(w, h);
    }
    window.add_css_class("bp-window");
    *state.window.borrow_mut() = Some(window.clone().upcast());

    APP_STATE.with(|s| *s.borrow_mut() = Some(state.clone()));
    let root = gtk::Stack::new();
    root.set_transition_type(gtk::StackTransitionType::Crossfade);
    root.set_transition_duration(180);
    let boot = boot_page();
    root.add_named(&boot, Some("boot"));
    root.set_visible_child_name("boot");
    window.set_content(Some(&root));
    *state.root_stack.borrow_mut() = Some(root.clone());

    // theme
    match std::env::var("BEEPER_THEME").as_deref() {
        Ok("dark") => style_manager.set_color_scheme(adw::ColorScheme::ForceDark),
        Ok("light") => style_manager.set_color_scheme(adw::ColorScheme::ForceLight),
        _ => style_manager.set_color_scheme(adw::ColorScheme::Default),
    }
    apply_theme(style_manager.is_dark());
    let weak_theme = Rc::downgrade(&state);
    style_manager.connect_dark_notify(move |sm| {
        apply_theme(sm.is_dark());
        if let Some(state) = weak_theme.upgrade() {
            state.refresh();
            if let Some(chatpane) = &*state.chat.borrow() {
                chatpane.redraw_badges();
            }
        }
    });

    if state.backend.is_live() {
        *state.events.borrow_mut() = state.backend.take_events();
        let weak = Rc::downgrade(&state);
        glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            let Some(state) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            pump_events(&state)
        });
    } else {
        install_shell(&state);
        if let Some(r) = &*state.root_stack.borrow() {
            r.set_visible_child_name("main");
        }
        state.refresh_counts();
        schedule_preview(&state);
    }

    window.present();

    if std::env::var("BEEPER_BENCH").is_ok() {
        // The bench hook lives in main.rs; nothing else to do here.
    }
    state
}

fn boot_page() -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    page.set_valign(gtk::Align::Center);
    page.set_halign(gtk::Align::Center);
    page.add_css_class("bp-boot");
    let spinner = gtk::Spinner::new();
    spinner.set_size_request(28, 28);
    spinner.start();
    let label = gtk::Label::new(Some("Opening Beeper…"));
    label.add_css_class("bp-boot-label");
    page.append(&spinner);
    page.append(&label);
    page
}

fn pump_events(state: &Rc<AppState>) -> glib::ControlFlow {
    let mut chats_dirty = false;
    let mut updates: Vec<crate::model::ChatData> = Vec::new();
    let mut received_any = false;
    let mut disconnected = false;

    {
        let events = state.events.borrow();
        let Some(rx) = events.as_ref() else {
            return glib::ControlFlow::Break;
        };
        loop {
            match rx.try_recv() {
                Ok(event) => {
                    received_any = true;
                    match event {
                        BackendEvent::NeedsLogin { message } => {
                            show_onboarding(state, message);
                        }
                        BackendEvent::SessionReady {
                            account_name,
                            accounts,
                        } => {
                            crate::util::trace("session ready");
                            state.set_accounts(accounts, account_name);
                            install_shell(state);
                            if let Some(root) = &*state.root_stack.borrow() {
                                root.set_visible_child_name("main");
                            }
                            state.refresh_counts();
                            schedule_preview(state);
                        }
                        BackendEvent::Chats(diffs) => {
                            if !state.shell_first_batch.replace(true) {
                                crate::util::trace("first inbox batch applied");
                            }
                            state.apply_chat_diffs(diffs);
                            chats_dirty = true;
                        }
                        BackendEvent::ChatUpdates(mut data) => {
                            updates.append(&mut data);
                        }
                        BackendEvent::Accounts(accounts) => {
                            state.set_accounts(accounts, String::new());
                            if let Some(spacebar) = &*state.spacebar.borrow() {
                                spacebar.rebuild_networks();
                            }
                            state.refresh_counts();
                        }
                        BackendEvent::Timeline(_) => {
                            // Timeline events travel on the chat pane's own
                            // channel; this is only a safety net.
                        }
                        BackendEvent::MediaReady { key, bytes } => {
                            state.texture_requests.borrow_mut().remove(&key);
                            let texture = decode_texture(&bytes);
                            crate::live::media_trace(format_args!(
                                "ui texture key={key} bytes={} ok={}",
                                bytes.len(),
                                texture.is_some()
                            ));
                            let cache = if key.starts_with("media:") {
                                state.media_textures.clone()
                            } else {
                                state.textures.clone()
                            };
                            if let Some(texture) = texture {
                                cache.borrow_mut().insert(key, texture);
                            } else {
                                cache.borrow_mut().mark_failed(key);
                            }
                            queue_redraw(state);
                        }
                        BackendEvent::MediaFailed { key } => {
                            state.texture_requests.borrow_mut().remove(&key);
                            let cache = if key.starts_with("media:") {
                                state.media_textures.clone()
                            } else {
                                state.textures.clone()
                            };
                            cache.borrow_mut().mark_failed(key);
                            queue_redraw(state);
                        }
                        BackendEvent::MediaFileReady { key, path } => {
                            state.note_media_file(key, path);
                        }
                        BackendEvent::Toast(text) => state.flash_toast(text),
                        BackendEvent::SyncWarning(text) => {
                            eprintln!("beeper-lite: {text}");
                            if state.shell_installed.get() {
                                state.flash_toast(text);
                            }
                        }
                        BackendEvent::Auth(event) => {
                            if let Some(onboarding) = &*state.onboarding.borrow() {
                                onboarding.handle(event);
                            }
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
    }

    if !updates.is_empty() {
        state.apply_chat_updates(updates);
        chats_dirty = true;
    }
    if chats_dirty {
        state.refresh_counts();
    }
    if disconnected && !received_any {
        return glib::ControlFlow::Break;
    }
    glib::ControlFlow::Continue
}

fn decode_texture(bytes: &[u8]) -> Option<gtk::cairo::ImageSurface> {
    let bytes = glib::Bytes::from(bytes);
    let texture = match gdk::Texture::from_bytes(&bytes) {
        Ok(texture) => texture,
        Err(e) => {
            crate::live::media_trace(format_args!("gdk texture failed: {e}"));
            return None;
        }
    };
    let (w, h) = (texture.width(), texture.height());
    if w <= 0 || h <= 0 {
        return None;
    }
    let stride = w * 4;
    let mut data = vec![0u8; (stride as usize) * (h as usize)];
    texture.download(&mut data, stride as usize);
    gtk::cairo::ImageSurface::create_for_data(data, gtk::cairo::Format::ARgb32, w, h, stride).ok()
}

fn queue_redraw(state: &Rc<AppState>) {
    // GTK4 caches a render node per widget and `queue_draw()` only invalidates
    // the widget it is called on: children keep their cached nodes. Media
    // textures arrive *after* a row has painted its placeholder, so queueing
    // the list (or the pane) alone would leave the image invisible until the
    // row happens to be reallocated (scroll, resize, chat switch). Walk the
    // visible tree so a decoded texture paints immediately.
    fn walk(widget: &gtk::Widget) {
        widget.queue_draw();
        let mut child = widget.first_child();
        while let Some(next) = child {
            walk(&next);
            child = next.next_sibling();
        }
    }
    if let Some(inbox) = &*state.inbox.borrow() {
        walk(inbox.root.upcast_ref());
    }
    if let Some(chat) = &*state.chat.borrow() {
        walk(chat.root.upcast_ref());
    }
}

fn show_onboarding(state: &Rc<AppState>, message: Option<String>) {
    let Some(onboarding) = state.onboarding.borrow().clone().or_else(|| {
        let auth = state.backend.auth()?;
        Some(Onboarding::new(auth))
    }) else {
        return;
    };
    if let Some(root) = &*state.root_stack.borrow() {
        if onboarding.root.parent().is_none() {
            root.add_named(&onboarding.root, Some("auth"));
        }
        root.set_visible_child_name("auth");
    }
    if let Some(message) = message {
        onboarding.show_error(&message);
    }
    if let Ok(step) = std::env::var("BEEPER_AUTH_PREVIEW") {
        onboarding.preview_step(&step);
    }
    *state.onboarding.borrow_mut() = Some(onboarding);
}

// ---------------------------------------------------------------------------
// The main shell (built immediately for the mock, after SessionReady for live)
// ---------------------------------------------------------------------------

fn install_shell(state: &Rc<AppState>) {
    if state.shell_installed.get() {
        return;
    }
    state.shell_installed.set(true);

    let style_manager = adw::StyleManager::default();

    // ---- header bar ------------------------------------------------------
    let header = adw::HeaderBar::new();
    header.set_show_title(false);
    header.add_css_class("bp-header");

    let rail_toggle = paint::icon_button(Glyph::Menu, 18, "Toggle spacebar  ·  Ctrl+S");
    let rail_revealer_holder: Rc<RefCell<Option<gtk::Revealer>>> = Rc::new(RefCell::new(None));

    let brand = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    brand.add_css_class("bp-brand");
    let mark = gtk::DrawingArea::new();
    mark.set_content_width(22);
    mark.set_content_height(22);
    mark.set_valign(gtk::Align::Center);
    mark.set_draw_func(|_a, cr, w, h| {
        let s = w.min(h) as f64;
        cr.save();
        let g = gtk::cairo::LinearGradient::new(0.0, 0.0, s, s);
        let a = crate::util::parse_hex("#6a5bf7");
        let b = crate::util::parse_hex("#b16bf0");
        g.add_color_stop_rgba(0.0, a.0, a.1, a.2, 1.0);
        g.add_color_stop_rgba(1.0, b.0, b.1, b.2, 1.0);
        let _ = cr.set_source(&g);
        paint::round_rect(cr, 0.0, 0.0, s, s, s * 0.32);
        let _ = cr.fill();
        cr.restore();
        cr.save();
        cr.translate(s / 2.0 - 7.0, s / 2.0 - 7.0);
        paint::glyph(cr, Glyph::Spark, 14.0, (1.0, 1.0, 1.0), 1.0);
        cr.restore();
    });
    let word = gtk::Label::new(None);
    word.set_markup("<span weight=\"bold\">beeper</span> <span alpha=\"55%\">lite</span>");
    word.add_css_class("bp-wordmark");
    brand.append(&rail_toggle);
    brand.append(&mark);
    brand.append(&word);
    header.pack_start(&brand);

    let quick_btn = gtk::Button::new();
    quick_btn.add_css_class("bp-quickbtn");
    let qb = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    qb.append(&paint::icon(Glyph::Search, 14, paint::INK, 1.0));
    let ql = gtk::Label::new(Some("Search chats"));
    ql.add_css_class("bp-quickbtn-label");
    qb.append(&ql);
    let keycap = gtk::Label::new(Some("Ctrl K"));
    keycap.add_css_class("bp-key");
    qb.append(&keycap);
    quick_btn.set_child(Some(&qb));
    header.pack_end(&quick_btn);

    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(false);
    let menu_btn = paint::icon_button(Glyph::Sliders, 18, "Appearance & settings");
    let menu = gtk::Popover::new();
    menu.set_parent(&menu_btn);
    menu.set_has_arrow(false);
    menu.add_css_class("bp-menu");
    let menu_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu_box.add_css_class("bp-menubox");

    let appearance = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    appearance.add_css_class("bp-menuro");
    let appearance_label = gtk::Label::new(Some("Dark mode"));
    appearance_label.set_xalign(0.0);
    appearance_label.set_hexpand(true);
    appearance_label.add_css_class("bp-menulabel");
    let dark_switch = gtk::Switch::new();
    dark_switch.set_active(style_manager.is_dark());
    dark_switch.set_valign(gtk::Align::Center);
    appearance.append(&appearance_label);
    appearance.append(&dark_switch);
    menu_box.append(&appearance);

    let hint = gtk::Label::new(Some("Follows the system unless you switch it."));
    hint.add_css_class("bp-menuhint");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    menu_box.append(&hint);

    menu_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let accounts_btn = gtk::Button::with_label("Accounts & networks");
    accounts_btn.add_css_class("bp-menubtn");
    menu_box.append(&accounts_btn);
    {
        let weak = Rc::downgrade(state);
        accounts_btn.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                crate::ui::accounts::open(&state);
            }
        });
    }

    let about = gtk::Label::new(Some(if state.backend.is_live() {
        "Connected to your Beeper account. Read-only test build: nothing is sent."
    } else {
        "Running on MockBackend — 1,000 sample chats, no account connected."
    }));
    about.add_css_class("bp-menuhint");
    about.set_xalign(0.0);
    about.set_wrap(true);
    about.set_max_width_chars(30);
    menu_box.append(&about);

    let quit_btn = gtk::Button::with_label("Quit beeper-lite");
    quit_btn.add_css_class("bp-menubtn");
    menu_box.append(&quit_btn);

    menu.set_child(Some(&menu_box));

    let m = menu.clone();
    menu_btn.connect_clicked(move |btn| {
        let rect = gtk::gdk::Rectangle::new(0, btn.height(), btn.width(), 0);
        m.set_pointing_to(Some(&rect));
        m.popup();
    });

    {
        let sm = style_manager.clone();
        let guard = Rc::new(std::cell::Cell::new(false));
        let g = guard.clone();
        let sw = dark_switch.clone();
        sm.connect_dark_notify(move |sm| {
            g.set(true);
            sw.set_active(sm.is_dark());
            g.set(false);
        });
        let sm = style_manager.clone();
        dark_switch.connect_notify_local(Some("active"), move |sw, _| {
            if guard.get() {
                return;
            }
            sm.set_color_scheme(if sw.is_active() {
                adw::ColorScheme::ForceDark
            } else {
                adw::ColorScheme::ForceLight
            });
        });
    }

    {
        let w = state.window.borrow().clone();
        quit_btn.connect_clicked(move |_| {
            if let Some(w) = &w {
                w.close();
            }
        });
    }

    header.pack_end(&menu_btn);

    // ---- panes -----------------------------------------------------------
    let spacebar = Spacebar::new(state);
    let inbox = InboxPane::new(state);
    let chat = ChatPane::new(state);
    *state.spacebar.borrow_mut() = Some(spacebar.clone());
    *state.inbox.borrow_mut() = Some(inbox.clone());
    *state.chat.borrow_mut() = Some(chat.clone());

    // ---- chat + Chat Info side panel ------------------------------------
    let info_split = adw::OverlaySplitView::new();
    info_split.set_sidebar(Some(&chat.info.root));
    info_split.set_content(Some(&chat.root));
    info_split.set_show_sidebar(false);
    info_split.set_sidebar_position(gtk::PackType::End);
    info_split.set_min_sidebar_width(286.0);
    info_split.set_max_sidebar_width(330.0);
    info_split.set_enable_show_gesture(false);
    info_split.add_css_class("bp-infosplit");
    *state.info_split.borrow_mut() = Some(info_split.clone());

    let rail_revealer = gtk::Revealer::new();
    rail_revealer.set_transition_type(gtk::RevealerTransitionType::SlideRight);
    rail_revealer.set_transition_duration(160);
    rail_revealer.set_child(Some(&spacebar.root));
    rail_revealer.set_reveal_child(true);
    *rail_revealer_holder.borrow_mut() = Some(rail_revealer.clone());

    // Chat and the compact recent list share one stack; in the desktop layout
    // it always shows the chat, in compact mode it doubles as the empty state.
    let chat_stack = gtk::Stack::new();
    chat_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    chat_stack.set_transition_duration(120);
    chat_stack.add_named(&info_split, Some("chat"));
    chat_stack.set_visible_child_name("chat");
    chat_stack.set_hexpand(true);
    chat_stack.set_vexpand(true);
    chat_stack.set_halign(gtk::Align::Fill);
    chat_stack.set_valign(gtk::Align::Fill);

    // Desktop splitter: inbox defaults to 360 px, drags between 260 and 480
    // (spec §12.2). A plain button is used as the drag target so the handle is
    // reliably hit-testable in every theme; InboxPane caps its own width.
    let split = gtk::Button::new();
    split.add_css_class("bp-split");
    split.set_size_request(6, -1);
    split.set_vexpand(true);
    split.set_can_focus(false);
    split.set_cursor_from_name(Some("ew-resize"));
    split.set_tooltip_text(Some("Drag to resize the chat list (double-click resets)"));
    {
        let start = Rc::new(std::cell::Cell::new(0i32));
        let before = start.clone();
        let inbox_w = inbox.clone();
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(move |_, _, _| before.set(inbox_w.width()));
        let inbox_drag = inbox.clone();
        drag.connect_drag_update(move |_, offset, _| {
            inbox_drag.set_width(start.get() + offset as i32);
        });
        split.add_controller(drag);
        let inbox_reset = inbox.clone();
        let click = gtk::GestureClick::new();
        click.connect_released(move |_, n_press, _, _| {
            if n_press >= 2 {
                inbox_reset.set_width(360);
            }
        });
        split.add_controller(click);
        // Wheel over the handle is a second, keyboard-free resize affordance
        // (and the only one exercisable by the headless virtual pointer).
        let inbox_scroll = inbox.clone();
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(move |_, _, dy| {
            let step = if dy > 0.0 { 24 } else { -24 };
            inbox_scroll.set_width(inbox_scroll.width() + step);
            glib::Propagation::Stop
        });
        split.add_controller(scroll);
    }
    let inbox_wrap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    inbox_wrap.add_css_class("bp-inboxwrap");
    inbox_wrap.append(&inbox.root);
    inbox_wrap.append(&split);

    let quick = QuickSwitcher::new(state);
    let window_ref = state.window.borrow().clone().expect("window exists");
    let compact = CompactShell::new(
        state,
        &window_ref,
        &header,
        &rail_revealer,
        &inbox_wrap,
        &chat_stack,
        &chat,
        &quick,
    );
    *state.compact.borrow_mut() = Some(compact.clone());

    let main = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    main.add_css_class("bp-main");
    main.append(&compact.strip);
    main.append(&rail_revealer);
    main.append(&inbox_wrap);
    main.append(&chat_stack);

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&main));
    overlay.add_overlay(&quick.root);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.add_css_class("bp-content");
    content.append(&compact.header_wrap);
    content.append(&overlay);

    let toast = gtk::Label::new(None);
    toast.add_css_class("bp-toast");
    toast.set_halign(gtk::Align::Center);
    toast.set_valign(gtk::Align::End);
    toast.set_margin_bottom(96);
    let toast_revealer = gtk::Revealer::new();
    toast_revealer.set_transition_type(gtk::RevealerTransitionType::SlideUp);
    toast_revealer.set_transition_duration(180);
    toast_revealer.set_child(Some(&toast));
    toast_revealer.set_halign(gtk::Align::Center);
    toast_revealer.set_valign(gtk::Align::End);
    toast_revealer.set_margin_bottom(96);
    toast_revealer.set_can_target(false);
    overlay.add_overlay(&toast_revealer);
    *state.toast.borrow_mut() = Some(toast.clone());

    let toast_gen = Rc::new(std::cell::Cell::new(0u64));
    let tr = toast_revealer.clone();
    let generation = toast_gen.clone();
    toast.connect_notify_local(Some("label"), move |_, _| {
        tr.set_reveal_child(true);
        let g = generation.get() + 1;
        generation.set(g);
        let tr = tr.clone();
        let gen2 = generation.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1900), move || {
            if gen2.get() == g {
                tr.set_reveal_child(false);
            }
        });
    });

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    toolbar.add_css_class("bp-toolbar");

    if let Some(root) = &*state.root_stack.borrow() {
        root.add_named(&toolbar, Some("main"));
    }

    // ---- wiring ----------------------------------------------------------
    let q = quick.clone();
    inbox.search_btn.connect_clicked(move |_| q.show());
    let q2 = quick.clone();
    quick_btn.connect_clicked(move |_| q2.show());

    let rr = rail_revealer.clone();
    rail_toggle.connect_clicked(move |_| {
        let next = !rr.reveals_child();
        rr.set_reveal_child(next);
    });

    let weak_state = Rc::downgrade(state);
    chat.back_btn.connect_clicked(move |_| {
        if let Some(state) = weak_state.upgrade() {
            state.close_chat();
        }
    });

    let weak_state = Rc::downgrade(state);
    inbox.list_view().connect_activate(move |_, _| {
        if let Some(state) = weak_state.upgrade() {
            if let Some(chat) = &*state.chat.borrow() {
                chat.focus_composer();
            }
        }
    });

    // ---- shortcuts -------------------------------------------------------
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let s = state.clone();
    let q = quick.clone();
    let rr = rail_revealer.clone();
    let cmp = compact.clone();
    let theme_toggle = {
        let sm = style_manager.clone();
        move || {
            let dark = !sm.is_dark();
            sm.set_color_scheme(if dark {
                adw::ColorScheme::ForceDark
            } else {
                adw::ColorScheme::ForceLight
            });
        }
    };
    keys.connect_key_pressed(move |_, key, _, mods| {
        let ctrl = mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gtk::gdk::ModifierType::SHIFT_MASK);
        let alt = mods.contains(gtk::gdk::ModifierType::ALT_MASK);
        if std::env::var_os("BEEPER_KEYS_TRACE").is_some() {
            eprintln!(
                "KEYS key={key:?} ctrl={ctrl} shift={shift} alt={alt} quick={}",
                q.is_visible()
            );
        }
        // Alt+↑/↓ walk unread chats; every other Alt chord is left alone.
        if alt && !ctrl {
            match key {
                gtk::gdk::Key::Up => {
                    cmp.jump_unread(false);
                    return glib::Propagation::Stop;
                }
                gtk::gdk::Key::Down => {
                    cmp.jump_unread(true);
                    return glib::Propagation::Stop;
                }
                _ => return glib::Propagation::Proceed,
            }
        }
        if alt {
            return glib::Propagation::Proceed;
        }
        // Ctrl+Tab / Ctrl+Shift+Tab cycle the MRU list (Tab arrives as
        // ISO_Left_Tab when Shift is held on some layouts).
        if ctrl && matches!(key, gtk::gdk::Key::Tab | gtk::gdk::Key::ISO_Left_Tab) {
            if q.is_visible() {
                return glib::Propagation::Proceed;
            }
            cmp.cycle_recent(!shift);
            return glib::Propagation::Stop;
        }
        // The switcher is an overlay; drive it from the window so Return and
        // the arrows work no matter which inner widget holds focus.
        if q.is_visible() {
            match key {
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    q.commit();
                    return glib::Propagation::Stop;
                }
                gtk::gdk::Key::Down => {
                    q.move_selection(1);
                    return glib::Propagation::Stop;
                }
                gtk::gdk::Key::Up => {
                    q.move_selection(-1);
                    return glib::Propagation::Stop;
                }
                _ => {}
            }
        }
        match (key, ctrl, shift) {
            (gtk::gdk::Key::k, true, _) | (gtk::gdk::Key::K, true, _) => {
                if std::env::var_os("BEEPER_KEYS_TRACE").is_some() {
                    eprintln!("KEYS ctrl+k toggle");
                }
                q.toggle();
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::m, true, true) | (gtk::gdk::Key::M, true, true) => {
                if std::env::var_os("BEEPER_KEYS_TRACE").is_some() {
                    eprintln!("KEYS ctrl+shift+m toggle compact");
                }
                cmp.toggle_manual();
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::semicolon, true, _) => {
                let next = if s.space.get() == Space::Archive {
                    Space::Inbox
                } else {
                    Space::Archive
                };
                s.set_space(next);
                glib::Propagation::Stop
            }
            // Message actions: reply to the last message, move the keyboard
            // message selection.
            (gtk::gdk::Key::r, true, true) | (gtk::gdk::Key::R, true, true) => {
                if let Some(pane) = &*s.chat.borrow() {
                    pane.reply_to_last();
                }
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::Up, true, true) => {
                if let Some(pane) = &*s.chat.borrow() {
                    pane.select_step(-1);
                }
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::Down, true, true) => {
                if let Some(pane) = &*s.chat.borrow() {
                    pane.select_step(1);
                }
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::e, true, false) | (gtk::gdk::Key::E, true, false) => {
                s.archive_current();
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::u, true, _) | (gtk::gdk::Key::U, true, _) => {
                for i in 0..s.sort_model.n_items() {
                    if let Some(chat) = s
                        .sort_model
                        .item(i)
                        .and_then(|o| o.downcast::<ChatSummary>().ok())
                    {
                        if chat.data().unread > 0 {
                            s.open_chat(&chat);
                            if let Some(pane) = &*s.chat.borrow() {
                                pane.focus_composer();
                            }
                            break;
                        }
                    }
                }
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::s, true, _) | (gtk::gdk::Key::S, true, _) => {
                rr.set_reveal_child(!rr.reveals_child());
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::n, true, _) | (gtk::gdk::Key::N, true, _) => {
                s.flash_toast(if s.backend.is_live() {
                    "New chats are disabled in the read-only build"
                } else {
                    "New chat picker lands with the real backend"
                });
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::slash, true, _) => {
                s.flash_toast("Ctrl K quick switch · Ctrl ; archive · Ctrl E archive chat");
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::d, true, true) | (gtk::gdk::Key::D, true, true) => {
                theme_toggle();
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::comma, true, false) | (gtk::gdk::Key::comma, true, true) => {
                crate::ui::accounts::open(&s);
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::i, true, _) | (gtk::gdk::Key::I, true, _) => {
                if let Some(split) = &*s.info_split.borrow() {
                    let show = !split.shows_sidebar();
                    split.set_show_sidebar(show);
                    if show
                        && let Some(chat) = s.current_chat.borrow().clone()
                        && let Some(pane) = &*s.chat.borrow()
                    {
                        pane.info.refresh(&chat);
                    }
                }
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_0, true, false) => {
                // Keyboard path to the inbox list (Up/Down/Enter then work).
                if let Some(inbox) = &*s.inbox.borrow() {
                    inbox.focus_list();
                }
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_1, true, false) => {
                s.set_network(Some(Network::ALL[0]));
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_2, true, false) => {
                s.set_network(Some(Network::ALL[1]));
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_3, true, false) => {
                s.set_network(Some(Network::ALL[2]));
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_4, true, false) => {
                s.set_network(Some(Network::ALL[3]));
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_5, true, false) => {
                s.set_network(Some(Network::ALL[4]));
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::_6, true, false) => {
                s.set_network(Some(Network::ALL[5]));
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::Escape, _, _) => {
                if q.is_visible() {
                    q.hide();
                    if let Some(chat) = &*s.chat.borrow() {
                        chat.focus_composer();
                    }
                    glib::Propagation::Stop
                } else if let Some(split) = &*s.info_split.borrow()
                    && split.shows_sidebar()
                {
                    split.set_show_sidebar(false);
                    glib::Propagation::Stop
                } else if cmp.is_compact() && s.current_chat.borrow().is_some() {
                    // Single-pane convention: Esc toggles between the chat and
                    // the chat list without forgetting the open chat.
                    if cmp.is_showing_list() {
                        cmp.back_to_chat();
                    } else {
                        cmp.show_recent();
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
            _ => glib::Propagation::Proceed,
        }
    });
    if let Some(window) = &*state.window.borrow() {
        window.add_controller(keys);
    }
    let _ = theme_toggle;
}

pub(crate) fn open_first_chat(state: &Rc<AppState>) {
    let mut opening: Option<ChatSummary> = None;
    for i in 0..state.sort_model.n_items() {
        if let Some(chat) = state
            .sort_model
            .item(i)
            .and_then(|o| o.downcast::<ChatSummary>().ok())
        {
            let unread = chat.data().unread;
            if opening.is_none() {
                opening = Some(chat.clone());
            }
            if unread > 0 {
                opening = Some(chat);
                break;
            }
        }
    }
    if let Some(chat) = opening {
        let weak_state = Rc::downgrade(state);
        glib::idle_add_local_once(move || {
            if let Some(state) = weak_state.upgrade() {
                state.open_chat(&chat);
            }
        });
    }
}

/// Screenshot / dev hook (mirrors `BEEPER_AUTH_PREVIEW`).
pub fn schedule_preview(state: &Rc<AppState>) {
    let Ok(key) = std::env::var("BEEPER_PREVIEW") else {
        return;
    };
    if key == "bench-media" || key.is_empty() {
        return;
    }
    let weak = Rc::downgrade(state);
    glib::timeout_add_local_once(std::time::Duration::from_millis(850), move || {
        if let Some(state) = weak.upgrade() {
            preview(&state, &key);
        }
    });
}

fn media_chats(
    state: &Rc<AppState>,
) -> Vec<(ChatSummary, Vec<crate::model::GalleryItem>, Vec<String>)> {
    let mut out = Vec::new();
    for i in 0..state.store.n_items().min(90) {
        let Some(chat) = state
            .store
            .item(i)
            .and_then(|o| o.downcast::<ChatSummary>().ok())
        else {
            continue;
        };
        let messages = state.backend.messages(&chat.data().id);
        let items: Vec<_> = messages
            .iter()
            .filter_map(|m| m.data().gallery_item())
            .collect();
        if items.is_empty() {
            continue;
        }
        let voices: Vec<String> = messages
            .iter()
            .filter_map(|m| {
                let d = m.data();
                (d.media == crate::model::MediaKind::Voice)
                    .then(|| d.media_id.clone())
                    .flatten()
            })
            .collect();
        out.push((chat, items, voices));
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn preview(state: &Rc<AppState>, key: &str) {
    if key.starts_with("compact") && crate::ui::compact::preview(state, key) {
        return;
    }
    if key.starts_with("wizard-") {
        crate::ui::wizard::preview(state, key);
        return;
    }
    match key {
        "accounts" => crate::ui::accounts::open(state),
        "info" => {
            if let Some(chat) = open_media_chat(state, false) {
                state.open_chat(&chat);
                if let Some(split) = &*state.info_split.borrow() {
                    split.set_show_sidebar(true);
                }
                if let Some(pane) = &*state.chat.borrow() {
                    pane.info.refresh(&chat);
                }
            }
        }
        "viewer" => {
            if let Some(chat) = open_media_chat(state, false) {
                state.open_chat(&chat);
                if let Some((_, items, _)) = media_chats(state)
                    .into_iter()
                    .find(|(c, _, _)| c.data().id == chat.data().id)
                {
                    crate::ui::viewer::open(state, items, 0);
                }
            }
        }
        "gallery" => {
            if let Some(chat) = open_media_chat(state, true) {
                state.open_chat(&chat);
            }
        }
        "video" => {
            let entry = media_chats(state)
                .into_iter()
                .find(|(_, items, _)| items.iter().any(|i| i.video));
            if let Some((chat, items, _)) = entry {
                state.open_chat(&chat);
                let index = items.iter().position(|i| i.video).unwrap_or(0);
                crate::ui::viewer::open(state, items, index);
            }
        }
        "voice" => {
            let entry = media_chats(state)
                .into_iter()
                .find(|(_, _, voices)| !voices.is_empty());
            if let Some((chat, _, voices)) = entry {
                state.open_chat(&chat);
                let weak = Rc::downgrade(state);
                glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
                    let Some(state) = weak.upgrade() else {
                        return;
                    };
                    let id = state
                        .chat
                        .borrow()
                        .as_ref()
                        .and_then(|pane| pane.last_voice_id())
                        .or_else(|| voices.first().cloned());
                    if let Some(id) = id
                        && let Some(path) = state.media_file(&id)
                    {
                        state.voice.toggle(id, path, Some(20_000), Rc::new(|_| {}));
                        // Scroll after playback starts so the row binds with the
                        // live pause glyph and progress.
                        let weak2 = weak.clone();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(120),
                            move || {
                                if let Some(state) = weak2.upgrade()
                                    && let Some(pane) = &*state.chat.borrow()
                                {
                                    pane.scroll_to_last_voice();
                                }
                            },
                        );
                    }
                });
            }
        }
        _ => {}
    }
}

/// Find a chat with media; `need_run` requires two adjacent images so the
/// timeline renders its gallery grid.
fn open_media_chat(state: &Rc<AppState>, need_run: bool) -> Option<ChatSummary> {
    for (chat, _, _) in media_chats(state) {
        if !need_run {
            return Some(chat);
        }
        let messages = state.backend.messages(&chat.data().id);
        let mut run = 0;
        for m in &messages {
            if m.data().gallery_item().is_some() {
                run += 1;
                if run >= 2 {
                    return Some(chat);
                }
            } else {
                run = 0;
            }
        }
    }
    media_chats(state).into_iter().next().map(|(c, _, _)| c)
}

/// Open the viewer, play a voice note, close both, and report RSS at each
/// stage (used for the phase-4 memory number in docs/STATUS.md).
pub fn bench_media(state: &Rc<AppState>, app: &adw::Application) {
    let all = media_chats(state);
    let Some((chat, items, voices)) = all
        .iter()
        .find(|(_, _, v)| !v.is_empty())
        .cloned()
        .or_else(|| all.into_iter().next())
    else {
        eprintln!("BENCH media: no media chats");
        app.quit();
        return;
    };
    state.open_chat(&chat);
    let photo = items.iter().position(|i| !i.video).unwrap_or(0);

    // Let the newly opened chat finish painting before taking the baseline;
    // otherwise the timeline's own first-paint allocations look like a leak.
    let weak = Rc::downgrade(state);
    let app = app.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let baseline = read_rss_kb();
        crate::ui::viewer::open(&state, items, photo);
        let after_open = read_rss_kb();

        let voice_id = voices.first().cloned();
        let started = Rc::new(std::cell::Cell::new(false));
        if std::env::var("BEEPER_BENCH_NO_VOICE").is_ok() {
            eprintln!("BENCH media: voice skipped");
        } else if let Some(id) = &voice_id
            && let Some(path) = state.media_file(id)
        {
            started.set(true);
            state
                .voice
                .toggle(id.clone(), path, Some(18_000), Rc::new(|_| {}));
        }
        let peak = read_peak_kb();

        let weak2 = Rc::downgrade(&state);
        let app2 = app.clone();
        let started_flag = started.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(4200), move || {
            let Some(state) = weak2.upgrade() else {
                return;
            };
            let playing = read_rss_kb();
            state.voice.stop();
            let viewer = state.viewer.borrow().clone();
            if let Some(viewer) = viewer {
                viewer.close();
            }
            let weak3 = Rc::downgrade(&state);
            let app3 = app2.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(1800), move || {
                if let Some(_state) = weak3.upgrade() {
                    eprintln!(
                        "BENCH media: baseline_kb={baseline} after_viewer_kb={after_open} \
                         playing_kb={playing} peak_kb={peak} after_close_kb={} \
                         voice_started={} voice={:?}",
                        read_rss_kb(),
                        started_flag.get(),
                        voice_id
                    );
                    app3.quit();
                }
            });
        });
    });
}

/// Debug helper: scroll the whole inbox once, then report RSS (see docs/STATUS.md).
pub fn bench_scroll(state: &Rc<AppState>) {
    let Some(inbox) = state.inbox.borrow().clone() else {
        return;
    };
    let scroller = inbox.scroller().clone();
    let start = std::time::Instant::now();
    let start_rss = read_rss_kb();
    let steps = Rc::new(std::cell::Cell::new(0u32));
    let cb = steps.clone();
    let done = Rc::new(std::cell::Cell::new(false));
    let finished = done.clone();
    eprintln!(
        "BENCH start chats={} rss_kb={}",
        state.sort_model.n_items(),
        start_rss
    );
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        if finished.get() {
            return glib::ControlFlow::Break;
        }
        let adj = scroller.vadjustment();
        let max = (adj.upper() - adj.page_size()).max(0.0);
        let step = (adj.page_size() * 0.5).max(120.0);
        let next = (adj.value() + step).min(max);
        adj.set_value(next);
        let n = cb.get() + 1;
        cb.set(n);
        if next >= max - 0.5 {
            finished.set(true);
            let steps = n;
            let started = start;
            glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                eprintln!(
                    "BENCH scroll complete: steps={} elapsed_ms={} rss_start_kb={} rss_kb={} peak_kb={}",
                    steps,
                    started.elapsed().as_millis(),
                    start_rss,
                    read_rss_kb(),
                    read_peak_kb()
                );
            });
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

pub fn read_peak_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).map(|v| v.to_string()))
        })
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}

pub fn read_rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).map(|v| v.to_string()))
        })
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}
