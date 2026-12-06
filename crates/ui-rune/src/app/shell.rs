//! App-wide seams for `AppState` (booplet-wz9): window lifetime, tray and
//! autostart, and the persisted visit.
//!
//! The close policy and its tray/autostart side effects live here, as does the
//! window frame, the wake handle and the save of the open chat.

use super::*;

impl AppState {
    /// Persist the open chat and the local read floors (`ui-state.json`).
    pub(crate) fn save_ui_state(&self) {
        let Some(path) = self.ui_state.as_deref() else {
            return;
        };
        save_ui_state_in(path, &self.selected, &self.read_floors);
    }

    /// The window is closing: commit what this visit showed, then either let
    /// Rune hide it (close to tray) or quit as a normal close does.
    ///
    /// Saving synchronously is Rune's `on_close` contract. A quit that Rune
    /// already started (macOS ⌘Q, the Dock, session shutdown, the tray's Quit)
    /// must not be turned back into a hide: [`rune::quitting`] is true there.
    pub fn closing(&mut self, tx: &mut Tx) {
        self.save_visit();
        if rune::quitting() || self.close_action() == crate::tray::CloseAction::Quit {
            // Whichever hook runs last, a staged update installs exactly once
            // (`Updates::apply` is a no-op after the first).
            self.update_at_quit();
        }
        if !rune::quitting() && self.close_action() == crate::tray::CloseAction::Quit {
            tx.quit();
        }
    }

    /// The app is quitting (`AppSpec::on_quit`): the tray's Quit and a system
    /// quit close the window without `on_close`, so the visit still has to be
    /// committed and written here.
    pub fn saving_for_quit(&mut self) {
        self.save_visit();
        // A staged update installs as the app quits (docs/research/auto-update.md).
        self.update_at_quit();
    }

    /// Persist the open chat's read floor and `ui-state.json`, the one write a
    /// close or quit makes.
    pub(crate) fn save_visit(&mut self) {
        let chat_id = self.selected.clone();
        self.commit_read_floor(&chat_id);
        self.save_ui_state();
        // The window is still here on both the close and the quit hook: this is
        // where its frame is recorded (booplet-4da).
        self.remember_window_frame();
    }

    /// What closing the window will do with the current setting and tray. Kept
    /// public as a value so the tests can assert the policy without a window.
    pub fn close_action(&self) -> crate::tray::CloseAction {
        crate::tray::close_action(
            self.settings.notifications.close_to_tray,
            self.tray.registered(),
            self.tray.host(),
        )
    }

    /// The settings pane's warning: the switch is on, but closing will still
    /// quit because there is no tray to get the window back from.
    pub fn close_to_tray_unavailable(&self) -> bool {
        self.settings.notifications.close_to_tray
            && self.close_action() == crate::tray::CloseAction::Quit
    }

    /// Whether a `--hidden` launch may stay in the tray: the same three
    /// conditions closing uses (setting on, icon registered, host present).
    /// Without them the launch starts visible, so an autostarted app is never
    /// invisible with no way back (booplet-dj1).
    pub fn should_start_hidden(&self) -> bool {
        crate::tray::start_hidden(
            self.settings.notifications.close_to_tray,
            self.tray.registered(),
            self.tray.host(),
        )
    }

    /// The `--hidden` half of a launch, run from `App::on_ready` once the tray
    /// probe and the setting are known: hide the window (and mark it not on
    /// screen for the notification and read policies) only when
    /// [`Self::should_start_hidden`] agrees. Anything less leaves the window
    /// visible, which is what a login without a tray must get.
    ///
    /// Rune runs `on_ready` again for a window it recreated after a
    /// close-to-tray hide, so the decision is taken once per launch: a second
    /// call must not take the window the tray just showed back off screen.
    pub fn start_hidden(&mut self, requested: bool, tx: &mut Tx) {
        if self.start_hidden_done {
            return;
        }
        self.start_hidden_done = true;
        if !requested || !self.should_start_hidden() {
            return;
        }
        if let Some(handle) = self.handle.clone() {
            handle.hide();
        }
        self.set_window_visible(false, tx);
    }

    /// Turn the "Start on login" preference into the XDG autostart file.
    ///
    /// A memory-only settings store (fixtures, tests, snapshots) has no
    /// autostart directory, so this is a no-op there and the preference is just
    /// state. The real binary resolves the directory from the environment.
    pub(crate) fn sync_autostart(&mut self, on: bool) {
        let outcome = crate::autostart::apply(self.autostart_dir.as_deref(), on);
        match outcome {
            Ok(crate::autostart::Outcome::Written) => {
                self.toast("Booplet will start when you log in".into());
            }
            Ok(crate::autostart::Outcome::Removed) => {
                self.toast("Booplet will no longer start when you log in".into());
            }
            Ok(crate::autostart::Outcome::LeftAlone) => {
                self.toast("An autostart entry written by another tool was left in place".into());
            }
            Ok(crate::autostart::Outcome::Nothing | crate::autostart::Outcome::Unavailable) => {}
            Err(error) => {
                self.toast(format!("Could not update the login entry: {error}"));
            }
        }
    }

    /// Create or drop the icon when the setting changes. An existing real tray
    /// is kept while the setting stays on, and an unavailable host falls back to
    /// quitting rather than to an invisible window (see [`crate::tray`]).
    pub fn sync_tray(&mut self) {
        let wanted = self.settings.notifications.close_to_tray;
        match (wanted, self.tray_active) {
            (true, false) => self.install_tray(crate::tray::system()),
            (false, true) => {
                self.tray = Box::new(crate::tray::NoopTray);
                self.tray_active = false;
                self.tray_menu_key = None;
            }
            _ => {}
        }
    }

    /// Install a tray seam: the binary's real one, or a [`crate::tray::SharedTray`]
    /// a test drives. Attaches the window's waker so a hidden window still
    /// drains clicks, and pushes the first menu.
    pub fn install_tray(&mut self, tray: Box<dyn crate::tray::Tray>) {
        self.tray = tray;
        self.tray_active = true;
        self.tray_menu_key = None;
        if let Some(waker) = self.waker.clone() {
            self.tray.attach_wake(waker);
        }
        self.push_tray_menu();
    }

    /// The tray menu. Show/Hide reflects the window, the unread row is the
    /// count the inbox shows (disabled: it is a status, not a command), and
    /// Quit is the way out that keeps working when the window is hidden.
    pub fn tray_menu(&self) -> Vec<rune::TrayItem> {
        use crate::tray::{MENU_HIDE, MENU_QUIT, MENU_SHOW, MENU_UNREAD};
        let first = if self.window_visible {
            rune::TrayItem::action(MENU_HIDE, "Hide Booplet")
        } else {
            rune::TrayItem::action(MENU_SHOW, "Show Booplet")
        };
        let unread = crate::inbox_chrome::unread_in(self);
        let count = match unread {
            0 => "No unread chats".to_string(),
            1 => "1 unread chat".to_string(),
            n => format!("{n} unread chats"),
        };
        vec![
            first,
            rune::TrayItem::action(MENU_UNREAD, count).enabled(false),
            rune::TrayItem::Separator,
            rune::TrayItem::action(MENU_QUIT, "Quit Booplet"),
        ]
    }

    pub(crate) fn push_tray_menu(&mut self) {
        if !self.tray_active {
            return;
        }
        let key = (self.window_visible, crate::inbox_chrome::unread_in(self));
        if self.tray_menu_key == Some(key) {
            return;
        }
        self.tray.set_menu(self.tray_menu());
        self.tray_menu_key = Some(key);
    }

    /// The window went off screen or came back (`AppSpec::on_visibility`).
    /// Hiding must clear focus: an open chat counts as "on screen" for the
    /// notification policy only while the window is focused.
    /// The window went off screen or came back (`AppSpec::on_visibility`).
    /// Hiding must clear focus: an open chat counts as "on screen" for the
    /// notification policy only while the window is focused, and it must not be
    /// marked read while hidden to the tray.
    pub fn set_window_visible(&mut self, visible: bool, tx: &mut Tx) {
        self.window_visible = visible;
        if !visible {
            self.window_focused = false;
            self.read_due = None;
        } else {
            self.note_read(tx);
        }
        self.push_tray_menu();
    }
    /// Attach the window's wake handle and Rune's image decoder. `AppSpec::setup`
    /// is the only place Rune hands out a waker, so the binary and every scene
    /// call this once; a fixture without it keeps the bookkeeping but paints
    /// no live texture.
    pub fn attach_waker(&mut self, waker: rune::Waker) {
        self.media
            .attach_decoder(rune::ImageCache::new(waker.clone()));
        self.viewer.attach_waker(waker.clone());
        // A staged photo's thumbnail decodes on the same worker as the bubbles.
        self.attach_decoder = Some(rune::ImageCache::new(waker.clone()));
        self.backend.set_waker(waker.clone());
        // A notification click must reach `poll` while the window rests.
        self.desktop.attach_wake(waker.clone());
        // A tray click must reach `poll` while the window is hidden.
        self.tray.attach_wake(waker.clone());
        // A finished update check must reach `poll` while the window rests.
        self.updates.attach_wake(waker.clone());
        // A deferred live start installs this on the real adapter.
        self.waker = Some(waker);
    }

    /// Attach Rune's app handle, which a notification click uses to show and
    /// focus the window. Called once from `App::on_ready`; fixtures and headless
    /// runs have no handle and simply select the chat.
    pub fn attach_handle(&mut self, handle: rune::AppHandle<AppState>) {
        self.handle = Some(handle);
    }

    /// Attach Rune's window handle, the only way to read the window's placement
    /// (booplet-4da). Called once from `App::on_ready`, beside
    /// [`Self::attach_handle`]; without a window (fixtures, scenes, headless
    /// runs) the saved frame falls back to the drawn viewport.
    pub fn attach_window_handle(&mut self, window: rune::WindowHandle) {
        self.window_handle = Some(window);
    }

    /// Bound the frame this launch opened at to the display it is on.
    ///
    /// Runs on the first ready frame, after Rune has created the window: the
    /// saved size opened the window already (the spec is fixed at construction),
    /// so a healthy launch changes nothing here. Only a frame that no longer
    /// fits the current display is moved or shrunk (booplet-4da). Wayland hides
    /// positions from clients, so [`rune::WindowHandle::placement`] is `None`
    /// there and the compositor is the one that clamps.
    pub(crate) fn restore_window_frame(&mut self, tx: &mut Tx) {
        let Some(window) = self.window_handle.clone() else {
            return;
        };
        let Some(placed) = window.placement() else {
            return;
        };
        // A maximized window draws at the work area; there is no frame of ours
        // to move until it is restored.
        if placed.maximized {
            return;
        }
        let Some((position, size)) = placed.display else {
            return;
        };
        let scale = if placed.scale.is_finite() && placed.scale > 0.0 {
            placed.scale as f32
        } else {
            1.0
        };
        let display = crate::window_frame::Display {
            position,
            size,
            scale: placed.scale,
        };
        let target = crate::window_frame::clamp(
            self.settings.window,
            &[display],
            crate::settings::MIN_WINDOW,
        );
        let current = (
            placed.content_size.0 as f32 / scale,
            placed.content_size.1 as f32 / scale,
        );
        // A point of slack: the physical size rounds against the scale.
        if (target.width - current.0).abs() > 1.0 || (target.height - current.1).abs() > 1.0 {
            tx.resize_window_instant((target.width, target.height));
        }
        if let Some(target_position) = target.position
            && target_position != placed.position
        {
            window.set_position(target_position);
        }
    }

    /// Remember the frame the window is closing at (booplet-4da).
    ///
    /// Where the platform reports a placement, that is authoritative: the
    /// content size, the outer position and whether it is maximized. A
    /// maximized window's restore frame is the one saved (Windows reports it;
    /// elsewhere the last normal size stands). Where it does not (Wayland hides
    /// positions, so Rune's placement is `None`) the drawn viewport is the size,
    /// the position is dropped, and the maximize flag is not written: the app
    /// cannot observe it through Rune's window API there.
    pub(crate) fn remember_window_frame(&mut self) {
        let mut frame = self.settings.window;
        match self.window_handle.as_ref().and_then(|w| w.placement()) {
            Some(placed) => {
                let scale = if placed.scale.is_finite() && placed.scale > 0.0 {
                    placed.scale as f32
                } else {
                    1.0
                };
                let (width, height) = if placed.maximized {
                    placed.restore.map_or(placed.content_size, |(_, size)| size)
                } else {
                    placed.content_size
                };
                if width > 0 && height > 0 {
                    frame.width = width as f32 / scale;
                    frame.height = height as f32 / scale;
                }
                frame.position = Some(placed.position);
                frame.maximized = placed.maximized;
            }
            None => {
                if self.width >= crate::settings::MIN_WINDOW.0
                    && self.height >= crate::settings::MIN_WINDOW.1
                {
                    frame.width = self.width;
                    frame.height = self.height;
                }
                frame.position = None;
                frame.maximized = false;
            }
        }
        self.settings.set_window_frame(frame);
    }
}
