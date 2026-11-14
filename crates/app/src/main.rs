#![recursion_limit = "256"]

//! beeper-lite — desktop shell (app crate).
//!
//! The UI talks to `Backend` only; `MockBackend` stands in for `beeper-lite-core`
//! until the Matrix/Beeper layer is wired up.

mod backend;
mod live;
mod media_cache;
mod model;
mod paint;
mod state;
mod ui;
mod util;

use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

fn main() -> glib::ExitCode {
    util::trace_start();
    let app = adw::Application::builder()
        .application_id("io.github.beeperlite.BeeperLite")
        .build();

    app.connect_activate(|app| {
        if let Some(display) = gtk::gdk::Display::default() {
            ui::install_css(&display);
            ui::apply_theme(adw::StyleManager::default().is_dark());
        }
        let state = ui::build(app);

        if std::env::var("BEEPER_BENCH").is_ok() {
            ui::bench_scroll(&state);
            let app = app.clone();
            glib::timeout_add_seconds_local(5, move || {
                app.quit();
                glib::ControlFlow::Break
            });
        }
    });

    app.run()
}
