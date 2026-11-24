//! macOS packaging seams (P10).
//!
//! Rune owns the AppKit window and its event loop; this module is the thin layer
//! that makes the port look and behave like a Mac app without forking the
//! toolkit:
//!
//! * **The primary modifier is ⌘.** The port never spells a command chord: every
//!   global binding lives in [`crate::shortcuts::ROWS`] as `mod+…`, which Rune
//!   resolves to ⌘ on macOS and Ctrl elsewhere ([`rune::Keybind`]). [`MENU`]
//!   below repeats the few chords the native menu bar shows, parsed with
//!   [`rune::Shortcut`] on the same platform rule, so the menu and the table
//!   cannot disagree. `tests/macos.rs` asserts both halves.
//! * **A native menu bar.** Rune's [`rune::MenuItem`] wraps AppKit menus
//!   (`vendor/rune/crates/rune/src/native_menu/`). [`run`] installs the app's
//!   custom items once at startup and asks for the standard Edit and Window
//!   menus ([`rune::App::standard_menus`]); items are `keys_first`, so the
//!   view's own shortcut table still sees the chord first and a focused field
//!   keeps ⌘Z/⌘C/⌘V.
//! * **A titlebar band.** With full-size content the window's traffic lights
//!   float over the view. [`titlebar_band`] draws the band the shell leaves for
//!   them ([`TITLEBAR_HEIGHT`]) and [`body_height`] keeps the shell below it;
//!   both are driven by [`rune::Cx::chrome_insets`], which is the real window's
//!   measurement, so they disappear in full screen and on platforms with a
//!   native frame (Linux, where the insets are 0 and the shell is unchanged).
//!
//! Everything here except [`run`] is platform-neutral and unit-tested on Linux;
//! [`run`]'s macOS branch is the part the `macos-check` cross-compile covers and
//! only a real Mac can link and run. `docs/port/macos.md` has the smoke list.
//!
//! There is no `rune-mac` crate in the pinned Rune tree: menus, the titlebar and
//! the Cmd mapping are part of `rune` itself, so the port needs no extra
//! platform layer.

use rune::{AppSpec, El, Tx};

use crate::app::AppState;
use crate::shortcuts::{self, Action};
use crate::theme::Skin;

/// The band the shell draws over the window for AppKit's traffic lights.
///
/// 28 pt is AppKit's own titlebar height at the default control size; the
/// window's `Titlebar` in [`run`] is given the same height, so the band the
/// view reserves and the space the window moves the buttons into agree.
pub const TITLEBAR_HEIGHT: f32 = 28.0;

/// Where the close button's top-left sits in the band (AppKit's 14 pt buttons
/// with an 8 pt inset), passed to [`rune::Titlebar::traffic_lights`].
pub const TRAFFIC_LIGHTS: (f32, f32) = (16.0, 8.0);

/// The shell's content height under a band of `insets` points.
///
/// A pure function so the shell's arithmetic is testable without a Mac; a
/// zero inset (Linux, full screen) leaves the content exactly as it was.
pub fn body_height(content: f32, insets: f32) -> f32 {
    (content - insets.max(0.0)).max(0.0)
}

/// The band's height when the platform reports one: `Some(height)` above zero,
/// `None` when the native frame is the whole titlebar.
pub fn band_height(insets: f32) -> Option<f32> {
    (insets > 0.0).then_some(insets)
}

/// The drag strip under the traffic lights, or `None` when the platform keeps
/// its native titlebar.
///
/// It is mounted before the shell body in [`crate::view::view`], so the rail and
/// the chat start below the buttons instead of sliding under them. The whole
/// band moves the window (`.window_drag()`, Rune's AppKit drag region); the
/// hairline is the same divider the shell uses between columns.
pub fn titlebar_band(sk: &Skin, insets: rune::ChromeInsets) -> Option<El> {
    let height = band_height(insets.height)?;
    Some(
        rune::el()
            .w_full()
            .h(height)
            .fill(sk.bg)
            .border_sides([0.0, 0.0, 0.5, 0.0], sk.border)
            .window_drag(),
    )
}

/// One item of the native menu bar, as data so the tests can check it against
/// the keyboard table on both platforms.
pub struct MenuEntry {
    /// What the menu says (Apple's trailing ellipsis for "opens something").
    pub title: &'static str,
    /// The chord in Rune's `Keybind`/`Shortcut` syntax; `mod` is ⌘ on macOS.
    pub keys: &'static str,
    /// The shortcut action this item runs, so `tests/macos.rs` can prove the
    /// menu item and the keyboard row agree.
    pub action: Action,
    /// The top-level menu; `None` is the app menu (where About/Hide/Quit live).
    pub menu: Option<&'static str>,
    /// What a click does. A plain `fn` because AppKit holds it for the app's
    /// lifetime and `MenuItem` needs a non-capturing callable.
    pub run: fn(&mut AppState, &mut Tx),
}

/// The menu bar's custom items. Deliberately short: the standard Edit and
/// Window menus come from Rune (`App::standard_menus`), and everything else is
/// in the keyboard sheet (⌘/), which is reachable from the app menu.
///
/// A chord listed here must also be a row in [`crate::shortcuts::ROWS`]; the
/// test asserts the binding and the item resolve to the same [`Action`].
pub static MENU: &[MenuEntry] = &[
    MenuEntry {
        title: "Quick Switch…",
        keys: "mod+k",
        action: Action::Switch,
        menu: Some("Chat"),
        run: menu_switch,
    },
    MenuEntry {
        title: "Archive Chat",
        keys: "mod+e",
        action: Action::ArchiveCurrent,
        menu: Some("Chat"),
        run: menu_archive,
    },
    MenuEntry {
        title: "Show Archive",
        keys: "mod+semicolon",
        action: Action::ToggleArchiveSpace,
        menu: Some("Chat"),
        run: menu_archive_space,
    },
    MenuEntry {
        title: "Focus Inbox",
        keys: "mod+0",
        action: Action::FocusInbox,
        menu: Some("Chat"),
        run: menu_focus_inbox,
    },
    MenuEntry {
        title: "Keyboard Shortcuts",
        keys: "mod+/",
        action: Action::Help,
        menu: None,
        run: menu_help,
    },
    MenuEntry {
        title: "Settings…",
        keys: "mod+comma",
        action: Action::Settings,
        menu: None,
        run: menu_settings,
    },
];

fn menu_switch(s: &mut AppState, tx: &mut Tx) {
    let _ = shortcuts::apply(s, Action::Switch, tx);
}

fn menu_archive(s: &mut AppState, tx: &mut Tx) {
    let _ = shortcuts::apply(s, Action::ArchiveCurrent, tx);
}

fn menu_archive_space(s: &mut AppState, tx: &mut Tx) {
    let _ = shortcuts::apply(s, Action::ToggleArchiveSpace, tx);
}

fn menu_focus_inbox(s: &mut AppState, tx: &mut Tx) {
    let _ = shortcuts::apply(s, Action::FocusInbox, tx);
}

fn menu_help(s: &mut AppState, tx: &mut Tx) {
    let _ = shortcuts::apply(s, Action::Help, tx);
}

fn menu_settings(s: &mut AppState, tx: &mut Tx) {
    let _ = shortcuts::apply(s, Action::Settings, tx);
}

/// Run the binary, with the macOS window and menu configuration when this is a
/// macOS build.
///
/// [`crate::main`] calls this instead of [`rune::run`]; on Linux it is exactly
/// `rune::run` (headless tools included), so goldens and gates are unchanged.
///
/// `frame` is the window geometry read before Rune builds the window
/// (`settings::Settings::launch_frame`, booplet-4da). `None` for a first launch,
/// for headless tooling, and for tests that build their own `AppSpec`.
///
/// `start_hidden` is the `--hidden` login launch (booplet-dj1). The window is
/// created normally and hidden from `on_ready`, once the tray probe has
/// answered and the close policy can be applied: an autostarted app without a
/// tray stays visible.
pub fn run(
    spec: AppSpec<AppState>,
    frame: Option<crate::settings::WindowFrame>,
    start_hidden: bool,
) {
    let open = |app: rune::App<AppState>| match frame {
        Some(frame) => app
            .window_options(rune::WindowOptions {
                // Outer position in physical desktop pixels; winit ignores it
                // on Wayland, which hides positions from clients.
                position: frame.position,
                ..Default::default()
            })
            .maximized(frame.maximized),
        None => app,
    };
    #[cfg(target_os = "macos")]
    {
        let mut app = open(rune::App::new(spec))
            .tab_visits_controls(true)
            .standard_menus()
            .titlebar(
                rune::Titlebar::new(TITLEBAR_HEIGHT)
                    .traffic_lights(TRAFFIC_LIGHTS.0, TRAFFIC_LIGHTS.1),
            );
        for entry in MENU {
            let mut item = rune::MenuItem::new(entry.title, entry.run).keys_first();
            if let Some(menu) = entry.menu {
                item = item.menu(menu);
            }
            // The menu is macOS's, so resolve `mod` for macOS explicitly rather
            // than trusting the running platform's detection. The test asserts
            // every literal parses; a failure here would leave an item without
            // its key equivalent, never break the app.
            if let Ok(keys) = rune::Shortcut::parse_on(entry.keys, rune::KeyPlatform::Mac) {
                item = item.key_equivalent(keys);
            }
            app = app.menu_item(item);
        }
        app = ready_warm_up(app, start_hidden);
        app.run();
    }
    #[cfg(not(target_os = "macos"))]
    ready_warm_up(
        open(rune::App::new(spec)).tab_visits_controls(true),
        start_hidden,
    )
    .run();
}

/// Register the deferred startup work for the first frame Rune reports ready.
///
/// Rune's `on_ready` hands out a `WindowHandle`, which cannot mutate state; the
/// documented pattern is to capture `App::handle()` first and queue an update
/// from the callback. The update runs on the UI thread and commits the next
/// frame, after the first one has drawn (QA round 2, P2-4).
fn ready_warm_up(app: rune::App<AppState>, start_hidden: bool) -> rune::App<AppState> {
    let handle = app.handle();
    app
        // Closing keeps the process, its sync loop and the tray alive; the close
        // policy in `AppState::closing` asks for a quit instead when close-to-tray
        // is off or no tray host can bring the window back (booplet-e16). A hidden
        // window polls but renders no frames, and the GPU is released.
        .keep_running()
        .release_gpu_when_closed()
        .on_ready(move |window| {
            let attached = handle.clone();
            // The window handle is the only way to read where the window is and
            // whether it is maximized; the saved frame uses it on close
            // (booplet-4da). It is cloned because `on_ready` lends it.
            let window = window.clone();
            handle.update(move |s: &mut AppState, tx| {
                // A notification click needs the handle to show and focus the
                // window it opens a chat in.
                s.attach_handle(attached);
                s.attach_window_handle(window);
                s.warm_start(tx);
                // The login start hides only after the tray probe answered and
                // the close policy agrees; otherwise the window stays visible
                // (booplet-dj1).
                s.start_hidden(start_hidden, tx);
            })
        })
        // The notification policy treats the open chat as on screen only while the
        // window really has focus; an open chat behind another application still
        // notifies (booplet-184).
        .on_focus(|s: &mut AppState, focused: bool, tx: &mut rune::Tx| {
            s.set_window_focused(focused, tx)
        })
        // A hidden window must not leave its chat "on screen" for the notification
        // policy; covered or minimized also counts as not visible. A hidden chat
        // is not read either (booplet-9yd).
        .on_visibility(|s: &mut AppState, visible: bool, tx: &mut rune::Tx| {
            s.set_window_visible(visible, tx)
        })
        // Flush the local read floors and the open chat while the window still
        // has state, then hide (tray) or quit (no tray) per the setting.
        .on_close(|s: &mut AppState, tx: &mut rune::Tx| s.closing(tx))
        // The tray's Quit and a system quit close the window without
        // `on_close`, so the same visit is written from here (booplet-e16).
        .on_quit(|s: &mut AppState, _tx: &mut rune::Tx| s.saving_for_quit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_leaves_exactly_the_band_under_a_titlebar() {
        assert_eq!(body_height(800.0, 0.0), 800.0);
        assert_eq!(body_height(800.0, TITLEBAR_HEIGHT), 772.0);
        // A window smaller than the band cannot underflow the content height.
        assert_eq!(body_height(10.0, TITLEBAR_HEIGHT), 0.0);
    }

    #[test]
    fn a_platform_without_insets_gets_no_band() {
        assert_eq!(band_height(0.0), None);
        assert_eq!(band_height(TITLEBAR_HEIGHT), Some(TITLEBAR_HEIGHT));
        // The window's own measurement wins over the constant: a future AppKit
        // titlebar height is reserved exactly, never half-covered.
        assert_eq!(band_height(40.0), Some(40.0));
    }
}
