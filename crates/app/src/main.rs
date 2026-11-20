#![recursion_limit = "256"]

//! Booplet — desktop shell (app crate).
//!
//! The UI talks to `Backend` only; `MockBackend` stands in for `booplet-core`
//! until the Matrix/Beeper layer is wired up.

mod backend;
mod live;
mod media;
mod media_cache;
mod model;
mod paint;
mod state;
mod switch;
mod ui;
mod util;

use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

fn main() -> glib::ExitCode {
    // Out-of-process voice playback helper (see ui/voice.rs): keeps GStreamer
    // and its buffers out of the client's RSS.
    let args: Vec<String> = std::env::args().collect();
    if let Some(index) = args.iter().position(|a| a == "--voice-player")
        && let Some(path) = args.get(index + 1)
    {
        return glib::ExitCode::from(media::voice_player_main(path) as u8);
    }

    util::trace_start();
    // Adopt the pre-rename data/cache dirs and session secret before the
    // window, the backend or the settings store exists. Best-effort, and
    // explicitly here rather than in `Config::from_env`, so tests and headless
    // tooling can never trigger it.
    if let Ok(config) = booplet_core::config::Config::from_env() {
        booplet_core::migrate::run_blocking(&config);
    }
    // Test hook: a second instance normally just activates the first one
    // (GApplication single-instance). A separate id lets a live verification run
    // alongside a mock UI instance on the same session bus.
    let app_id =
        std::env::var("BOOPLET_APP_ID").unwrap_or_else(|_| "io.github.booplet.Booplet".to_owned());
    let app = adw::Application::builder().application_id(app_id).build();

    app.connect_activate(|app| {
        if let Some(display) = gtk::gdk::Display::default() {
            ui::install_css(&display);
            ui::apply_theme(adw::StyleManager::default().is_dark());
        }
        let state = ui::build(app);

        if std::env::var("BOOPLET_PREVIEW").as_deref() == Ok("bench-media") {
            ui::bench_media(&state, app);
            return;
        }

        if std::env::var("BOOPLET_BENCH").is_ok() {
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
