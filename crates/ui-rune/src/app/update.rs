//! The self-updater's side of `AppState` (docs/research/auto-update.md): the
//! poll hook, the two gestures, and the install-at-quit.

use super::*;

impl AppState {
    /// One frame of the updater: drain the worker, start a due check, ask for
    /// the next wake. A build that became ready toasts once; the header pill
    /// and the About card read `updates.status` directly.
    pub(crate) fn update_tick(&mut self, t: f64, tx: &mut Tx) -> bool {
        let tick = self
            .updates
            .tick(t, self.settings.updates.auto_check, self.window_focused);
        if let Some(build) = tick.ready {
            self.toast(format!("Booplet build {build} is ready: restart to update"));
        }
        if let Some(due) = tick.wake_at {
            tx.wake_at(due);
        }
        tick.changed || tick.ready.is_some()
    }

    pub(crate) fn apply_update(&mut self, msg: crate::update::UpdateMsg) {
        match msg {
            crate::update::UpdateMsg::CheckNow => {
                self.updates.check_now(self.last_frame);
            }
            crate::update::UpdateMsg::Restart => match self.updates.apply(true) {
                Ok(true) => {
                    // The relaunch helper waits for this process to exit; the
                    // normal quit path saves the visit and the window frame.
                    if let Some(handle) = self.handle.as_ref() {
                        handle.quit();
                    }
                }
                Ok(false) => {}
                Err(why) => self.toast(format!("Could not install the update: {why}")),
            },
        }
    }

    /// A staged build is installed when the app quits, without a relaunch, so
    /// ignoring the "Restart to update" pill still updates by the next launch.
    pub(crate) fn update_at_quit(&mut self) {
        let _ = self.updates.apply(false);
    }
}
