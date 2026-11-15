//! QA scenes for the accounts surface and the wizard.
//!
//! These are the `--scene` entry points `scripts/qa/rune-snap.sh` renders. They
//! only set state through `AppMsg`/`quiet` (plus fixture states for the account
//! rows, which is what a bridge event would do), and every one of them is
//! reproducible: the mock scan is off unless a scene asks for it, so a golden
//! never depends on how many frames the renderer ran.

use beeper_lite_ui_model::model::{Account, AccountState, Network};

use crate::app::{AppMsg, AppState};
use crate::wizard::{MOCK_SCAN_POLLS, WizardMsg};

fn msg(s: &mut AppState, m: WizardMsg) {
    s.quiet(AppMsg::Wizard(m));
}

fn open_accounts(s: &mut AppState) {
    // Deterministic: no mock scan until a scene asks for it.
    s.wizard.auto_scan = false;
    msg(s, WizardMsg::Open);
}

/// A calm surface: what the app looks like on a normal day.
pub fn accounts(s: &mut AppState) {
    open_accounts(s);
}

/// Every bridge state the ux-spec names, one row each, with the banner the two
/// broken ones raise. This is the scene that proves P3-0 (all ten states) and
/// the per-state call to action in one image.
pub fn accounts_attention(s: &mut AppState) {
    open_accounts(s);
    let rows = [
        (
            Network::IMessage,
            "iMessage · Apple ID",
            AccountState::Connected,
        ),
        (
            Network::Sms,
            "SMS · Google Messages",
            AccountState::Backfilling,
        ),
        (
            Network::WhatsApp,
            "WhatsApp · +1 415 555 0142",
            AccountState::BadCredentials,
        ),
        (
            Network::Signal,
            "Signal · linked device",
            AccountState::TransientDisconnect,
        ),
        (
            Network::Telegram,
            "Telegram · @jon",
            AccountState::BridgeUnreachable,
        ),
        (
            Network::Discord,
            "Discord · jon#4021",
            AccountState::Unconfigured,
        ),
        (
            Network::WhatsApp,
            "WhatsApp · work",
            AccountState::LoggedOut,
        ),
        (
            Network::Sms,
            "SMS · travel eSIM",
            AccountState::UnknownError,
        ),
        (
            Network::Telegram,
            "Telegram · alt",
            AccountState::Connecting,
        ),
        (Network::Discord, "Discord · studio", AccountState::Starting),
    ];
    s.accounts = rows
        .iter()
        .enumerate()
        .map(|(i, (network, name, state))| Account {
            network: *network,
            display_name: (*name).to_string(),
            state: *state,
            bridge_id: format!("{}-{i}", network.id()),
            login_id: Some(format!("mock-login-{i}")),
            username: None,
            message: None,
        })
        .collect();
    s.toast("Bridge restarted (mock)".into());
}

/// An empty list, for the empty state.
pub fn accounts_empty(s: &mut AppState) {
    open_accounts(s);
    s.accounts.clear();
}

pub fn networks(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::AddAccount);
}

/// WhatsApp's two flows: the chooser the GTK probe could not leave with Back.
pub fn flows(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::AddAccount);
    msg(s, WizardMsg::ChooseNetwork("whatsapp"));
}

/// A QR step, holding still so the frame is reproducible.
pub fn qr(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::AddAccount);
    msg(s, WizardMsg::ChooseNetwork("signal"));
}

/// The pairing-code step, reached through the phone-number flow. The code is
/// the flow's synthetic demo string ("DEMO-7H3K"), never a real one.
pub fn code(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::AddAccount);
    msg(s, WizardMsg::ChooseNetwork("whatsapp"));
    msg(s, WizardMsg::ChooseFlow("pairing"));
    if let Some(field) = s.wizard.add.fields.first_mut() {
        field.edit.text = "+1 415 555 0100".into();
        field.edit.set_caret(field.edit.text.len());
    }
    msg(s, WizardMsg::Submit);
}

/// The iMessage Apple ID form.
pub fn form(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::AddAccount);
    msg(s, WizardMsg::ChooseNetwork("imessage"));
}

/// The same form after Continue with the password left empty: the friendly,
/// field-attached issue the probe asked for (P2-3) instead of
/// "provisioning protocol error: field Password is required".
pub fn form_invalid(s: &mut AppState) {
    form(s);
    if let Some(field) = s.wizard.add.fields.first_mut() {
        field.edit.text = "you@example.com".into();
        field.edit.set_caret(field.edit.text.len());
    }
    msg(s, WizardMsg::Submit);
}

/// The cookie fallback for Slack: the workspace form answered, then the cookie
/// step with both values typed (secure fields draw bullets, not the value).
pub fn cookies(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::AddAccount);
    msg(s, WizardMsg::ChooseNetwork("slack"));
    if let Some(field) = s.wizard.add.fields.first_mut() {
        field.edit.text = "acme.slack.com".into();
    }
    if let Some(field) = s.wizard.add.fields.get_mut(1) {
        field.edit.text = "you@example.com".into();
    }
    msg(s, WizardMsg::Submit);
    if let Some(field) = s.wizard.add.fields.first_mut() {
        field.edit.text = "xoxd-demo-value".into();
    }
    if let Some(field) = s.wizard.add.fields.get_mut(1) {
        field.edit.text = "xoxp-demo-value".into();
    }
    // Two typed cookies leave the hint line: the well shows the mask only.
}

/// The complete screen, after the mock scan confirmed.
pub fn complete(s: &mut AppState) {
    qr(s);
    s.wizard.auto_scan = true;
    // The first tick only starts the 1 Hz clock, so `MOCK_SCAN_POLLS + 1`
    // ticks land exactly on the last confirmation.
    for i in 1..=(MOCK_SCAN_POLLS + 1) {
        s.wizard.tick(f64::from(i));
    }
}

/// The sign-in sheet's email step.
pub fn signin(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::OpenSignIn { recovery: false });
}

/// The 6-digit code step. The code field stays empty: no code is ever put in a
/// golden, a log or a test.
pub fn signin_code(s: &mut AppState) {
    signin(s);
    if let Some(field) = s.wizard.sign_in.fields.first_mut() {
        field.edit.text = "you@example.com".into();
    }
    msg(s, WizardMsg::SignInSubmit);
}

/// The recovery-code unlock.
pub fn recovery(s: &mut AppState) {
    open_accounts(s);
    msg(s, WizardMsg::OpenSignIn { recovery: true });
}
