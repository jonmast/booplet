#![recursion_limit = "256"]

//! beeper-lite — desktop shell (app crate).
//!
//! The UI talks to `Backend` only; `MockBackend` stands in for `beeper-lite-core`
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
    // Test hook: a second instance normally just activates the first one
    // (GApplication single-instance). A separate id lets a live verification run
    // alongside a mock UI instance on the same session bus.
    let app_id = std::env::var("BEEPER_APP_ID")
        .unwrap_or_else(|_| "io.github.beeperlite.BeeperLite".to_owned());
    let app = adw::Application::builder()
        .application_id(app_id)
        .build();

    app.connect_activate(|app| {
        if let Some(display) = gtk::gdk::Display::default() {
            ui::install_css(&display);
            ui::apply_theme(adw::StyleManager::default().is_dark());
        }
        let state = ui::build(app);

        if std::env::var("BEEPER_PREVIEW").as_deref() == Ok("bench-media") {
            ui::bench_media(&state, app);
            return;
        }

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
