//! Close to tray: the background lifetime, the StatusNotifierItem icon, and the
//! one policy that decides what closing the window does.
//!
//! Rune already owns the hard half. [`rune::Tray`] serves a StatusNotifierItem
//! and a `com.canonical.dbusmenu` menu on its own thread, and hands over the
//! XDG activation token a Wayland host sends with a primary click. [`App`]
//! keeps the process (and its sync loop) alive when the window closes, and a
//! hidden window runs [`AppState::poll`] but renders no frames. This module
//! joins them:
//!
//! * [`close_action`] is the policy: hide only when the setting is on *and* a
//!   tray icon is actually registered *and* a StatusNotifier host owns the
//!   watcher name. Anything else quits, as the app does today, so Booplet can
//!   never become invisible with no way back.
//! * [`SystemTray`] owns the icon and a small probe thread that keeps
//!   `org.kde.StatusNotifierWatcher` ownership current. The icon itself
//!   succeeds without a host (Rune shows it once a bar starts); the probe is
//!   what makes the close policy honest in the meantime.
//! * [`TrayAction`] is the click stream the app drains in `poll`, exactly like
//!   a notification click. It is queued from the tray thread and wakes the app
//!   through a [`rune::Waker`], so a hidden window still answers.
//!
//! **Seam for tests.** [`SharedTray`] records the menu and lets a test push
//! clicks; nothing in a test constructs [`SystemTray`] (it refuses, like the
//! notifier, picker and external player). The menu shape and the close policy
//! are pure functions and are unit-tested without D-Bus.
//!
//! **macOS.** There is no StatusNotifierItem; the Dock is the way back, exactly
//! as Rune's reopen path already handles. Apple's guidance is to keep the Dock
//! icon, so the setting hides the window and leaves the dock tile in place (no
//! `NSStatusItem` yet). [`PlatformTray`] reports a host so the same close
//! policy works without a Linux-only branch in the app state.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// What a tray interaction asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayAction {
    /// The icon's primary click (or the menu's Show row): bring the window back,
    /// with the compositor's activation token where the host supplies one.
    Show { token: Option<String> },
    /// Hide the window, keeping the process (and notifications) alive.
    Hide,
    /// Quit for real; the tray icon goes with the process.
    Quit,
}

/// The tray menu item ids. They are part of the app/tray contract, so a label
/// can change without changing what a click means.
pub const MENU_SHOW: &str = "show";
pub const MENU_HIDE: &str = "hide";
pub const MENU_UNREAD: &str = "unread";
pub const MENU_QUIT: &str = "quit";

/// The tray seam. A real tray owns a thread and a D-Bus connection; the test
/// double just records. `&mut self` on purpose, like [`crate::notify::Desktop`]:
/// no interior mutability in UI state.
pub trait Tray {
    /// Interactions since the last call, oldest first.
    fn take_events(&mut self) -> Vec<TrayAction>;

    /// Replace the menu. Labels may change (Show/Hide, the unread count).
    fn set_menu(&mut self, menu: Vec<rune::TrayItem>);

    /// Give the tray a way to wake `poll` while the window is hidden.
    fn attach_wake(&mut self, _wake: rune::Waker) {}

    /// Whether a tray host (StatusNotifierWatcher) owns its name right now.
    /// `None` means the probe has not answered yet; the close policy treats
    /// that as "do not hide".
    fn host(&self) -> Option<bool> {
        None
    }

    /// Whether the icon is registered with the session bus.
    fn registered(&self) -> bool {
        false
    }
}

/// What closing the window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    /// Let Rune hide the window; the app keeps running and polling.
    Hide,
    /// Quit as a build without close-to-tray does.
    Quit,
}

/// The whole close policy, in one testable place.
///
/// `wanted` is the persisted setting. `registered` is the live icon and `host`
/// is the tray-host probe. A missing host *or* a missing icon quits: the user
/// must always have a visible way back to the window.
pub fn close_action(wanted: bool, registered: bool, host: Option<bool>) -> CloseAction {
    if wanted && registered && host == Some(true) {
        CloseAction::Hide
    } else {
        CloseAction::Quit
    }
}

/// Whether a `--hidden` launch may stay in the tray.
///
/// It is the close policy's three conditions, reused rather than restated: the
/// setting on, an icon registered, and a StatusNotifier host answering yes.
/// Anything less starts visible, so an autostarted app is never invisible with
/// no way back (booplet-dj1).
pub fn start_hidden(wanted: bool, registered: bool, host: Option<bool>) -> bool {
    close_action(wanted, registered, host) == CloseAction::Hide
}

/// The default seam: no icon, no events. Fixtures, scenes, headless runs and
/// any platform without a tray use it.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopTray;

impl Tray for NoopTray {
    fn take_events(&mut self) -> Vec<TrayAction> {
        Vec::new()
    }

    fn set_menu(&mut self, _menu: Vec<rune::TrayItem>) {}
}

/// A tray a test drives: it records the menu, reports whatever host state the
/// test set, and turns queued interactions into events on the next drain.
/// Clonable, like [`crate::notify::SharedRecorder`], so the handle stays
/// readable after the app owns the seam.
#[derive(Clone, Default)]
pub struct SharedTray {
    host: Arc<Mutex<Option<bool>>>,
    registered: Arc<Mutex<bool>>,
    menu: Arc<Mutex<Vec<rune::TrayItem>>>,
    events: Arc<Mutex<VecDeque<TrayAction>>>,
}

impl SharedTray {
    /// A working tray with a host and a registered icon.
    pub fn working() -> SharedTray {
        SharedTray {
            host: Arc::new(Mutex::new(Some(true))),
            registered: Arc::new(Mutex::new(true)),
            menu: Arc::default(),
            events: Arc::default(),
        }
    }

    /// An icon without a StatusNotifier host: the no-way-back case.
    pub fn without_host() -> SharedTray {
        let tray = SharedTray::working();
        tray.set_host(Some(false));
        tray
    }

    pub fn set_host(&self, host: Option<bool>) {
        if let Ok(mut slot) = self.host.lock() {
            *slot = host;
        }
    }

    pub fn set_registered(&self, registered: bool) {
        if let Ok(mut slot) = self.registered.lock() {
            *slot = registered;
        }
    }

    /// Queue an interaction as the tray thread would.
    pub fn push(&self, action: TrayAction) {
        if let Ok(mut events) = self.events.lock() {
            events.push_back(action);
        }
    }

    /// The menu the app last pushed.
    pub fn menu(&self) -> Vec<rune::TrayItem> {
        self.menu
            .lock()
            .map(|menu| menu.clone())
            .unwrap_or_default()
    }

    /// How many interactions are still queued for the app.
    pub fn pending(&self) -> usize {
        self.events.lock().map(|events| events.len()).unwrap_or(0)
    }
}

impl Tray for SharedTray {
    fn take_events(&mut self) -> Vec<TrayAction> {
        match self.events.lock() {
            Ok(mut events) => events.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn set_menu(&mut self, menu: Vec<rune::TrayItem>) {
        if let Ok(mut slot) = self.menu.lock() {
            *slot = menu;
        }
    }

    fn host(&self) -> Option<bool> {
        self.host.lock().ok().and_then(|host| *host)
    }

    fn registered(&self) -> bool {
        self.registered.lock().map(|on| *on).unwrap_or(false)
    }
}

/// The tray for this platform. Tests and fixtures never call it; the binary
/// does once the setting is on.
pub fn system() -> Box<dyn Tray> {
    // A test that flips the setting must not open a real tray; it installs a
    // [`SharedTray`] instead, and this keeps the accidental path harmless.
    if crate::attachment::picker::tests_active() || crate::settings::tooling_run() {
        return Box::new(NoopTray);
    }
    #[cfg(target_os = "linux")]
    {
        Box::new(SystemTray::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(PlatformTray)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Box::new(NoopTray)
    }
}

/// macOS: no StatusNotifierItem; the Dock tile is the way back, so the close
/// policy may hide the window while the app stays in the Dock.
#[cfg(target_os = "macos")]
struct PlatformTray;

#[cfg(target_os = "macos")]
impl Tray for PlatformTray {
    fn take_events(&mut self) -> Vec<TrayAction> {
        Vec::new()
    }

    fn set_menu(&mut self, _menu: Vec<rune::TrayItem>) {}

    fn host(&self) -> Option<bool> {
        Some(true)
    }

    fn registered(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// Linux: StatusNotifierItem + host probe
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod linux {
    use super::{Tray, TrayAction};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::mpsc::sync_channel;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use futures_util::StreamExt;
    use zbus::{Connection, Proxy};

    /// The tray host every bar implements (KDE, waybar, swaybar, GNOME with the
    /// AppIndicator extension). Its absence is the "no way back" case.
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const APP_NAME: &str = "Booplet";
    /// The icon theme name the package installs, so a host may draw a crisp
    /// themed icon instead of our pixels.
    const ICON_NAME: &str = "booplet";
    /// How long the first probe may take before the app assumes "no host" for
    /// now. A real session bus answers in milliseconds; this only bounds a
    /// broken one.
    const PROBE_INIT: Duration = Duration::from_secs(2);
    const RPC_TIMEOUT: Duration = Duration::from_secs(5);

    const UNKNOWN: u8 = 0;
    const PRESENT: u8 = 1;
    const ABSENT: u8 = 2;

    pub struct SystemTray {
        icon: Option<rune::Tray>,
        events: Arc<Mutex<VecDeque<TrayAction>>>,
        wake: Arc<Mutex<Option<rune::Waker>>>,
        host: Arc<AtomicU8>,
        stop: Option<tokio::sync::mpsc::UnboundedSender<()>>,
    }

    impl SystemTray {
        /// Register the icon and start the host probe.
        ///
        /// The icon is created on the UI thread (as Rune's notifier is): the
        /// ready handshake is one session-bus connect, and the watcher call is
        /// made in the background. A session without a bus answers an error
        /// quickly; the probe then reports "no host" and closing quits.
        // No `Default`: constructing one registers a desktop tray, a side
        // effect a default constructor would hide.
        #[allow(clippy::new_without_default)]
        pub fn new() -> SystemTray {
            refuse_in_tests();
            let events: Arc<Mutex<VecDeque<TrayAction>>> = Arc::default();
            let wake: Arc<Mutex<Option<rune::Waker>>> = Arc::default();
            let host = Arc::new(AtomicU8::new(UNKNOWN));

            let icon = {
                let (events, wake) = (events.clone(), wake.clone());
                let on_event = move |event: rune::TrayEvent| {
                    let action = match event {
                        rune::TrayEvent::Activate { token } => TrayAction::Show { token },
                        rune::TrayEvent::Menu(id) => match id.as_str() {
                            super::MENU_SHOW => TrayAction::Show { token: None },
                            super::MENU_HIDE => TrayAction::Hide,
                            super::MENU_QUIT => TrayAction::Quit,
                            // The unread row is disabled in the menu; a host
                            // that reports it anyway is a no-op.
                            _ => return,
                        },
                        _ => return,
                    };
                    if let Ok(mut queue) = events.lock() {
                        queue.push_back(action);
                    }
                    let wake = wake.lock().ok().and_then(|slot| slot.clone());
                    if let Some(wake) = wake {
                        wake();
                    }
                };
                let spec = rune::TraySpec::new("org.booplet.Booplet", APP_NAME, app_icon())
                    .tooltip(APP_NAME)
                    .icon_name(ICON_NAME);
                match rune::Tray::new(spec, on_event) {
                    Ok(tray) => Some(tray),
                    Err(error) => {
                        tracing::debug!(%error, "no system tray icon");
                        None
                    }
                }
            };

            // Waits for the first answer (bounded by `PROBE_INIT`) so the
            // settings pane and the close policy never act on "unknown" for
            // long. The watcher signal keeps it current afterwards.
            let stop = spawn_probe(host.clone());
            SystemTray {
                icon,
                events,
                wake,
                host,
                stop: Some(stop),
            }
        }

        pub fn set_menu(&self, menu: Vec<rune::TrayItem>) {
            if let Some(icon) = &self.icon {
                icon.set_menu(menu);
            }
        }
    }

    impl Tray for SystemTray {
        fn take_events(&mut self) -> Vec<TrayAction> {
            match self.events.lock() {
                Ok(mut events) => events.drain(..).collect(),
                Err(_) => Vec::new(),
            }
        }

        fn set_menu(&mut self, menu: Vec<rune::TrayItem>) {
            SystemTray::set_menu(self, menu);
        }

        fn attach_wake(&mut self, wake: rune::Waker) {
            if let Ok(mut slot) = self.wake.lock() {
                *slot = Some(wake);
            }
        }

        fn host(&self) -> Option<bool> {
            match self.host.load(Ordering::Acquire) {
                PRESENT => Some(true),
                ABSENT => Some(false),
                _ => None,
            }
        }

        fn registered(&self) -> bool {
            self.icon.is_some()
        }
    }

    impl Drop for SystemTray {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            // Dropping the icon removes it from the host at once.
        }
    }

    /// Ask `org.freedesktop.DBus` whether `name` has an owner. Used for the
    /// initial probe and after each `NameOwnerChanged`.
    async fn owned(conn: &Connection) -> bool {
        let Ok(bus) = Proxy::new(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .await
        else {
            return false;
        };
        let query = bus.call::<_, _, bool>("NameHasOwner", &(WATCHER,));
        matches!(tokio::time::timeout(RPC_TIMEOUT, query).await, Ok(Ok(true)))
    }

    /// One background thread owns the probe and its signal subscription. It
    /// reports the first answer through `ready` and keeps `host` current as
    /// bars start and restart (the watcher name changing hands).
    fn spawn_probe(host: Arc<AtomicU8>) -> tokio::sync::mpsc::UnboundedSender<()> {
        let (stop, mut stopped) = tokio::sync::mpsc::unbounded_channel();
        let (ready, first) = sync_channel::<Option<bool>>(1);
        let worker_host = host.clone();
        let spawned = std::thread::Builder::new()
            .name("booplet-tray".into())
            .spawn(move || {
                let host = worker_host;
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = ready.send(Some(false));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let Ok(Ok(conn)) =
                        tokio::time::timeout(RPC_TIMEOUT, Connection::session()).await
                    else {
                        host.store(ABSENT, Ordering::Release);
                        let _ = ready.send(Some(false));
                        return;
                    };
                    // Subscribe before the first query, so a watcher that starts
                    // between the query and the subscription is still heard.
                    let Ok(bus) = Proxy::new(
                        &conn,
                        "org.freedesktop.DBus",
                        "/org/freedesktop/DBus",
                        "org.freedesktop.DBus",
                    )
                    .await
                    else {
                        host.store(ABSENT, Ordering::Release);
                        let _ = ready.send(Some(false));
                        return;
                    };
                    let Ok(mut owners) = bus
                        .receive_signal_with_args("NameOwnerChanged", &[(0, WATCHER)])
                        .await
                    else {
                        host.store(ABSENT, Ordering::Release);
                        let _ = ready.send(Some(false));
                        return;
                    };
                    let present = owned(&conn).await;
                    host.store(if present { PRESENT } else { ABSENT }, Ordering::Release);
                    let _ = ready.send(Some(present));
                    loop {
                        tokio::select! {
                            _ = stopped.recv() => break,
                            changed = owners.next() => {
                                if changed.is_none() {
                                    // The bus went away: no host can bring the
                                    // window back, so closing must quit.
                                    host.store(ABSENT, Ordering::Release);
                                    break;
                                }
                                let present = owned(&conn).await;
                                host.store(
                                    if present { PRESENT } else { ABSENT },
                                    Ordering::Release,
                                );
                            }
                        }
                    }
                });
            });
        if spawned.is_err() {
            host.store(ABSENT, Ordering::Release);
        } else {
            // The first answer is bounded so a wedged bus cannot delay the
            // binary's first frame; a later answer still lands in `host`.
            let _ = first.recv_timeout(PROBE_INIT);
        }
        stop
    }

    /// The app icon at a panel-friendly size. `include_bytes!` keeps the
    /// shipped 512×512 asset the single source; a failed decode falls back to a
    /// solid square, so a broken asset never takes the tray down.
    fn app_icon() -> rune::TrayIcon {
        const PNG: &[u8] = include_bytes!("../assets/AppIcon.png");
        const SIZE: u32 = 32;
        let pixels = image::load_from_memory(PNG)
            .ok()
            .map(|image| {
                image
                    .resize_exact(SIZE, SIZE, image::imageops::FilterType::Lanczos3)
                    .into_rgba8()
                    .into_raw()
            })
            .filter(|rgba| rgba.len() == (SIZE * SIZE * 4) as usize)
            .unwrap_or_else(|| [0x2f, 0x81, 0xf7, 0xff].repeat((SIZE * SIZE) as usize));
        rune::TrayIcon::rgba(SIZE, SIZE, pixels)
    }

    /// The one permitted construction guard: a test must never start a D-Bus
    /// tray (or wake a real panel) by accident.
    #[allow(clippy::panic)] // The one permitted panic: a desktop-seam guard.
    fn refuse_in_tests() {
        if crate::attachment::picker::tests_active() || crate::settings::tooling_run() {
            panic!(
                "SystemTray must never be constructed in tests or headless runs; \
                 install tray::NoopTray or tray::SharedTray instead"
            );
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::SystemTray;
