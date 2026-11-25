//! Settings effects, accounts and the sign-in gate for `AppState` (booplet-wz9).
//!
//! What a settings change means outside the settings surface, removing an
//! account, the wizard's effects, and the sign-in sheet a live build shows when
//! the session cannot start.

use super::*;

impl AppState {
    /// One place for the settings surface's effects. The surface owns its own
    /// state; the app owns what a change means outside it — a palette
    /// crossfade, an account leaving the list, the accounts surface opening
    /// above it.
    pub(crate) fn apply_settings(&mut self, msg: crate::settings::SettingsMsg, tx: &mut Tx) {
        use crate::settings::Effect;
        let was_open = self.settings.open;
        let tray_before = self.settings.notifications.close_to_tray;
        let effect = self.settings.apply(msg);
        if self.settings.notifications.close_to_tray != tray_before {
            // Create the icon the first time the switch goes on, remove it when
            // it goes off. Deciding at close time, not by rebuilding the app,
            // keeps a toggle instant either way.
            self.sync_tray();
        }
        match effect {
            Effect::None => {}
            Effect::Theme => {
                // Every fill, border, shadow and text colour springs on this.
                // Rune leads text's colour so a palette crossfade never dips
                // through zero contrast mid-way; nothing here snaps.
                tx.color_motion(crate::settings::THEME_SPRING);
                tx.animated();
            }
            Effect::Repaint => tx.animated(),
            Effect::Reset { clear_autostart } => {
                tx.color_motion(crate::settings::THEME_SPRING);
                tx.animated();
                self.toast("Settings reset to their defaults".into());
                if clear_autostart {
                    self.sync_autostart(false);
                }
            }
            Effect::Autostart(on) => self.sync_autostart(on),
            Effect::Toast(text) => self.toast(text),
            Effect::ManageAccounts => self.update(AppMsg::Wizard(WizardMsg::Open), tx),
            Effect::RemoveAccount(id) => self.remove_account(&id),
        }
        if self.settings.open != was_open {
            // Focus follows the layer, as it does for the shortcut sheet: the
            // close button while the surface is up, the draft when it goes away.
            if self.settings.open {
                self.composer.focused = false;
                self.picker.open = false;
                self.completion.close();
                self.attach_menu = false;
                tx.focus(crate::keys::SettingsCloseKey::raw().as_str(), false);
            } else {
                self.composer.focused = true;
                tx.focus(ComposerKey::raw().as_str(), false);
            }
        }
    }

    /// Remove an account (mock only). The live account list comes from the
    /// server's `com.beeper.bridge_state`; a local delete there would be
    /// overwritten by the next sync, and unlinking a real network is a bridge
    /// action Beeper itself owns.
    pub(crate) fn remove_account(&mut self, id: &str) {
        if self.backend.is_live() {
            self.toast("Accounts are unlinked in Beeper itself".into());
            return;
        }
        #[cfg(feature = "live")]
        let _ = id;
        #[cfg(not(feature = "live"))]
        {
            let Some(pos) = self
                .accounts
                .iter()
                .position(|account| crate::view::accounts::row_id(account) == id)
            else {
                return;
            };
            let account = self.accounts.remove(pos);
            let name = crate::view::accounts::network_label(&account);
            self.toast(format!("Removed {name} (mock)"));
        }
    }

    /// One place for the wizard's effects: the sheet changes its own state, the
    /// app owns what a finished login means (a new row, a toast) and how a
    /// live sign-in step reaches the backend.
    pub(crate) fn apply_wizard(&mut self, msg: WizardMsg) {
        // The sheet's mode follows the backend that is actually in place. Set
        // before every apply, so a wizard built while the placeholder was up
        // switches to live the moment the real backend lands.
        self.wizard.live = self.backend.is_live();
        let effect = self.wizard.apply(msg, &self.accounts);
        self.apply_wizard_effect(effect);
    }

    pub(crate) fn apply_wizard_effect(&mut self, effect: WizardEffect) {
        match effect {
            WizardEffect::None => {}
            WizardEffect::Toast(text) => self.toast(text),
            #[cfg(not(feature = "live"))]
            WizardEffect::Connected {
                network,
                label,
                name,
            } => {
                let id = format!("mock-login-{}", self.accounts.len() + 1);
                self.accounts.push(Account {
                    network,
                    display_name: name,
                    state: booplet_ui_model::model::AccountState::Connected,
                    bridge_id: format!("{}-{id}", network.id()),
                    login_id: Some(id),
                    username: None,
                    message: None,
                });
                self.toast(format!("{label} connected (mock)"));
            }
            WizardEffect::Auth(request) => {
                if !self.backend.sign_in(request) {
                    self.wizard.live = self.backend.is_live();
                    let effect = self.wizard.auth_event(AuthEvent::Failed(
                        "Sign-in isn't available in this build".into(),
                    ));
                    self.apply_wizard_effect(effect);
                }
            }
        }
    }

    /// There is no signed-in account: show the empty inbox and the sign-in
    /// sheet, with `error` as its explanation. The live build's one failure
    /// path (a session that could not open, a start that failed).
    pub(crate) fn require_sign_in(&mut self, error: Option<String>) {
        if self.backend.is_live() {
            // Nothing from a previous session (or any fixture) may show behind
            // the sheet.
            self.chats.clear();
            self.timeline.clear();
            self.selected.clear();
            self.account_name.clear();
            self.fresh_rows.clear();
            self.divider = None;
            self.divider_chat = None;
            self.load_read_through = None;
        }
        self.live_error = error;
        self.wizard.live = self.backend.is_live();
        self.wizard.prompt_sign_in();
    }
}
