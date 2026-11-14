//! Window assembly: chrome, spacebar + inbox + chat, quick switcher, shortcuts, theme.

pub mod chat;
pub mod composer;
pub mod inbox;
pub mod quick;
pub mod spacebar;

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use crate::backend::{Backend, mock_backend};
use crate::model::Network;
use crate::paint::{self, Glyph};
use crate::state::{AppState, Space};
use crate::ui::chat::ChatPane;
use crate::ui::inbox::InboxPane;
use crate::ui::quick::QuickSwitcher;
use crate::ui::spacebar::Spacebar;

const BASE_CSS: &str = include_str!("../style.css");
const LIGHT_CSS: &str = include_str!("../theme_light.css");
const DARK_CSS: &str = include_str!("../theme_dark.css");

thread_local! {
    static PROVIDER: gtk::CssProvider = gtk::CssProvider::new();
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
    let count = std::env::var("BEEPER_MOCK_CHATS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1000);
    let backend: Rc<dyn Backend> = mock_backend(count);
    let state = AppState::new(backend);

    let style_manager = adw::StyleManager::default();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("beeper")
        .default_width(1340)
        .default_height(860)
        .build();
    window.add_css_class("bp-window");
    *state.window.borrow_mut() = Some(window.clone().upcast());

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

    // App menu: appearance, mock-backend note, quit. No window controls: on
    // Wayland/Hyprland the compositor owns those and the header stays compact.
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

    let about = gtk::Label::new(Some(
        "Running on MockBackend — 1,000 sample chats, no account connected.",
    ));
    about.add_css_class("bp-menuhint");
    about.set_xalign(0.0);
    about.set_wrap(true);
    about.set_max_width_chars(30);
    menu_box.append(&about);

    let quit_btn = gtk::Button::with_label("Quit beeper-lite");
    quit_btn.add_css_class("bp-menubtn");
    menu_box.append(&quit_btn);

    menu.set_child(Some(&menu_box));

    let mb = menu_btn.clone();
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
        let w = window.clone();
        quit_btn.connect_clicked(move |_| w.close());
    }

    header.pack_end(&menu_btn);
    let _ = mb;
    // ---- panes -----------------------------------------------------------
    let spacebar = Spacebar::new(&state);
    let inbox = InboxPane::new(&state);
    let chat = ChatPane::new(&state);
    *state.spacebar.borrow_mut() = Some(spacebar.clone());
    *state.inbox.borrow_mut() = Some(inbox.clone());
    *state.chat.borrow_mut() = Some(chat.clone());

    let rail_revealer = gtk::Revealer::new();
    rail_revealer.set_transition_type(gtk::RevealerTransitionType::SlideRight);
    rail_revealer.set_transition_duration(160);
    rail_revealer.set_child(Some(&spacebar.root));
    rail_revealer.set_reveal_child(true);
    *rail_revealer_holder.borrow_mut() = Some(rail_revealer.clone());

    let main = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    main.add_css_class("bp-main");
    main.append(&rail_revealer);
    main.append(&inbox.root);
    main.append(&chat.root);

    // quick switcher overlay
    let quick = QuickSwitcher::new(&state);
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&main));
    overlay.add_overlay(&quick.root);

    // toast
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

    // reveal the toast whenever its text changes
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
    toolbar.set_content(Some(&overlay));
    toolbar.add_css_class("bp-toolbar");

    window.set_content(Some(&toolbar));

    // ---- theme -----------------------------------------------------------
    match std::env::var("BEEPER_THEME").as_deref() {
        Ok("dark") => style_manager.set_color_scheme(adw::ColorScheme::ForceDark),
        Ok("light") => style_manager.set_color_scheme(adw::ColorScheme::ForceLight),
        _ => style_manager.set_color_scheme(adw::ColorScheme::Default),
    }
    apply_theme(style_manager.is_dark());
    let weak_theme = Rc::downgrade(&state);
    style_manager.connect_dark_notify(move |sm| {
        apply_theme(sm.is_dark());
        // refresh badges so the ring colour matches the surface
        if let Some(state) = weak_theme.upgrade() {
            state.refresh();
            if let Some(chatpane) = &*state.chat.borrow() {
                chatpane.redraw_badges();
            }
        }
    });
    // ---- wiring ----------------------------------------------------------
    let q = quick.clone();
    inbox.search_btn.connect_clicked(move |_| q.show());
    let q2 = quick.clone();
    quick_btn.connect_clicked(move |_| q2.show());

    let weak_state = Rc::downgrade(&state);
    let rr = rail_revealer.clone();
    rail_toggle.connect_clicked(move |_| {
        let next = !rr.reveals_child();
        rr.set_reveal_child(next);
        if let Some(state) = weak_state.upgrade() {
            let _ = state;
        }
    });

    let weak_state = Rc::downgrade(&state);
    chat.back_btn.connect_clicked(move |_| {
        if let Some(state) = weak_state.upgrade() {
            state.close_chat();
        }
    });

    // clicking a chat in the list also focuses the composer, like Beeper
    let weak_state = Rc::downgrade(&state);
    inbox.list_view().connect_activate(move |_, _| {
        if let Some(state) = weak_state.upgrade() {
            if let Some(chat) = &*state.chat.borrow() {
                chat.focus_composer();
            }
        }
    });

    // ---- shortcuts -------------------------------------------------------
    // A capture-phase key controller: reliable, consumes the event, and wins
    // over GtkTextView's built-in bindings (Ctrl+; is the emoji chooser).
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let s = state.clone();
    let q = quick.clone();
    let rr = rail_revealer.clone();
    let app_menu = menu.clone();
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
        if alt {
            return glib::Propagation::Proceed;
        }
        match (key, ctrl, shift) {
            (gtk::gdk::Key::k, true, _) | (gtk::gdk::Key::K, true, _) => {
                q.toggle();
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
            (gtk::gdk::Key::e, true, false) | (gtk::gdk::Key::E, true, false) => {
                s.archive_current();
                glib::Propagation::Stop
            }
            (gtk::gdk::Key::u, true, _) | (gtk::gdk::Key::U, true, _) => {
                for i in 0..s.sort_model.n_items() {
                    if let Some(chat) = s
                        .sort_model
                        .item(i)
                        .and_then(|o| o.downcast::<crate::model::ChatSummary>().ok())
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
                s.flash_toast("New chat picker lands with the real backend");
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
            (gtk::gdk::Key::comma, true, _) => {
                app_menu.popup();
                glib::Propagation::Stop
            }
            // Ctrl+1…6 filter the inbox by network, like the rail icons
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
                } else {
                    glib::Propagation::Proceed
                }
            }
            _ => glib::Propagation::Proceed,
        }
    });
    window.add_controller(keys);
    let _ = theme_toggle;

    // initial counts + first paint
    state.refresh_counts();
    window.present();

    // open the most recent unread chat (else the most recent chat) so the
    // window is never half-empty and the unread divider is demonstrated.
    let mut opening: Option<crate::model::ChatSummary> = None;
    for i in 0..state.sort_model.n_items() {
        if let Some(chat) = state
            .sort_model
            .item(i)
            .and_then(|o| o.downcast::<crate::model::ChatSummary>().ok())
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
        let weak_state = Rc::downgrade(&state);
        glib::idle_add_local_once(move || {
            if let Some(state) = weak_state.upgrade() {
                state.open_chat(&chat);
            }
        });
    }

    let _ = Network::IMessage;

    state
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
            // let a few frames render the last rows before sampling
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
