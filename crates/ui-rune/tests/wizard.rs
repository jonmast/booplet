#![cfg(not(feature = "live"))]

//! Accounts and the login/add-account wizard, driven through Rune's own
//! `Runtime` — not screenshots.
//!
//! Each test names a finding from `docs/qa/probes/accounts-wizard.md` and
//! proves the port's behaviour:
//!
//! * P1-1 / P2-2 — Escape closes exactly one layer (sheet, then surface) and
//!   never closes the window behind the wizard;
//! * P2-1 — a toast raised while the surface is open is mounted after it, so it
//!   paints on top;
//! * P2-3 — validation is friendly, field-attached, clears on typing, and never
//!   echoes the bridge's protocol text;
//! * P2-4 — Back leaves the multi-flow chooser for the network list;
//! * P3-0 — every bridge state has a chip and the right action;
//! * P3-5 — the mock scan runs one frame a second only while it is waiting, and
//!   the finished step asks for no frames at all.
//!
//! Codes: the tests type a *synthetic* six digits into a masked field and then
//! assert the value appears nowhere in the rendered tree (secure text reports
//! no text at all), which is the "never print a code" rule as a test.

use beeper_lite_rune::app::{AppMsg, AppState};
use beeper_lite_rune::keys::{
    AccountActionKey, AccountAddKey, AccountChipKey, AccountGearKey, AccountRowKey,
    AccountsCloseKey, AccountsKey, SettingsKey, SettingsManageKey, SettingsNavKey, WizardBackKey,
    WizardCancelKey, WizardCloseKey, WizardFieldKey, WizardFlowKey, WizardKey, WizardNetworkKey,
    WizardPrimaryKey, WizardWaitKey,
};
use beeper_lite_rune::settings::{Section, SettingsMsg};
use beeper_lite_rune::view;
use beeper_lite_rune::wizard::{AddStage, Layer, SheetKind, SignInStage, WizardMsg};
use rune::{Env, Key, KeyEvent, Mods, Runtime, Tx};

fn runtime(w: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(beeper_lite_rune::input::on_key);
    rt.poll = Some(beeper_lite_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn frame(rt: &mut Runtime<AppState>) {
    rt.frame(1.0 / 60.0);
}

/// Frames until layout has landed and any enter/exit has played out: a keyed
/// row's rect is only readable once it has been laid out, and an element that
/// is leaving stays in the tree for its exit.
fn settle(rt: &mut Runtime<AppState>) {
    for _ in 0..24 {
        frame(rt);
    }
}

fn msg(rt: &mut Runtime<AppState>, m: WizardMsg) {
    rt.state.update(AppMsg::Wizard(m), &mut Tx::default());
    rt.invalidate();
    settle(rt);
}

/// Open the surface through the message every entry point ends at (Settings'
/// Accounts section, the scenes, and P4's own calls). The Ctrl+, test below
/// drives the real chord through Settings, so a broken binding fails one named
/// test rather than every test in this file.
fn open_accounts(rt: &mut Runtime<AppState>) {
    msg(rt, WizardMsg::Open);
}

fn escape(rt: &mut Runtime<AppState>) {
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(rt);
}

fn tap(rt: &mut Runtime<AppState>, key: &str) {
    let (rect, _) = rt
        .presented(key)
        .unwrap_or_else(|| panic!("{key} is not on screen, so it cannot be pressed"));
    let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    assert!(
        rect[2] > 0.0 && rect[3] > 0.0,
        "{key} has no size: {rect:?}"
    );
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn type_into(rt: &mut Runtime<AppState>, key: &str, text: &str) {
    tap(rt, key);
    for c in text.chars() {
        rt.key(KeyEvent {
            key: Key::Text(c.to_string()),
            mods: Mods::default(),
        });
        frame(rt);
    }
}

// ---------------------------------------------------------------------------
// Layering and Escape
// ---------------------------------------------------------------------------

#[test]
fn ctrl_comma_opens_settings_and_its_accounts_section_opens_this_surface() {
    // P5 folded P4's accounts surface into Settings. Ctrl+, is still the one
    // entry point, and it lands on Settings; the Accounts section is where this
    // surface lives now ("Manage accounts…"), one layer up.
    let mut rt = runtime(1200.0);
    assert!(rt.presented(AccountsKey::raw().as_str()).is_none());
    rt.key(KeyEvent {
        key: Key::Command(','),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    settle(&mut rt);
    assert!(rt.state.settings.open, "Ctrl+, opens Settings");
    assert!(rt.presented(SettingsKey::raw().as_str()).is_some());
    assert_eq!(rt.state.wizard.layer, Layer::Closed);

    // The Accounts section is one nav press away, and its "Manage accounts…"
    // opens the accounts surface above Settings.
    rt.state.update(
        AppMsg::Settings(SettingsMsg::Section(Section::Accounts)),
        &mut Tx::default(),
    );
    rt.invalidate();
    settle(&mut rt);
    assert!(
        rt.presented(SettingsNavKey::new(Section::Accounts.id()).as_str())
            .is_some()
    );
    tap(&mut rt, SettingsManageKey::raw().as_str());
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
    assert!(rt.presented(AccountsKey::raw().as_str()).is_some());
    assert!(rt.presented(AccountAddKey::raw().as_str()).is_some());
    // The surface lists the mock backend's accounts, each by its id.
    let id = beeper_lite_rune::view::accounts::row_id(&rt.state.accounts[0]);
    assert!(rt.presented(AccountRowKey::new(&id).as_str()).is_some());
    assert!(
        rt.presented(AccountChipKey::new(format!("{id}:Connected")).as_str())
            .is_some()
    );
}

#[test]
fn escape_closes_only_the_topmost_layer() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    assert_eq!(rt.state.wizard.sheet, Some(SheetKind::Add));
    assert!(rt.presented(WizardKey::raw().as_str()).is_some());

    // First Escape: the sheet. The surface behind it must still be there (the
    // GTK bug closed Settings and left the wizard orphaned).
    escape(&mut rt);
    assert_eq!(rt.state.wizard.sheet, None);
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
    assert!(rt.presented(WizardKey::raw().as_str()).is_none());
    assert!(
        rt.presented(AccountsKey::raw().as_str()).is_some(),
        "the surface stays"
    );

    // Second Escape: the surface.
    escape(&mut rt);
    assert_eq!(rt.state.wizard.layer, Layer::Closed);
    assert!(rt.presented(AccountsKey::raw().as_str()).is_none());

    // Third Escape: nothing of ours is open, so the app keeps the key.
    escape(&mut rt);
    assert_eq!(rt.state.wizard.layer, Layer::Closed);
}

#[test]
fn every_layer_has_a_close_button() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    // The surface's ✕ and the sheet's ✕ are both mounted, on their own cards.
    assert!(rt.presented(AccountsCloseKey::raw().as_str()).is_some());
    msg(&mut rt, WizardMsg::AddAccount);
    assert!(rt.presented(WizardCloseKey::raw().as_str()).is_some());
    tap(&mut rt, WizardCloseKey::raw().as_str());
    assert_eq!(rt.state.wizard.sheet, None, "the sheet's own ✕ closed it");
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
    tap(&mut rt, AccountsCloseKey::raw().as_str());
    assert_eq!(
        rt.state.wizard.layer,
        Layer::Closed,
        "the surface's ✕ closed it"
    );
}

#[test]
fn escape_closes_the_sheet_even_while_a_field_has_focus() {
    // The GTK probe's P2-2: the wizard had no key controller at all, so Escape
    // went to whatever had focus and did nothing. The wizard's own field is the
    // focused one here, which is the case that broke.
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::OpenSignIn { recovery: false });
    assert!(rt.state.wizard.sign_in.fields[0].edit.focused);
    tap(&mut rt, WizardFieldKey::new("email").as_str());
    assert!(rt.state.wizard.sign_in.fields[0].edit.focused);
    escape(&mut rt);
    assert_eq!(rt.state.wizard.sheet, None, "Escape closed the sheet");
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
}

#[test]
fn cancel_abandons_the_flow_and_keeps_the_surface() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    msg(&mut rt, WizardMsg::ChooseNetwork("whatsapp"));
    msg(&mut rt, WizardMsg::ChooseFlow("qr"));
    assert_eq!(rt.state.wizard.add.stage, AddStage::Step(0));
    tap(&mut rt, WizardCancelKey::raw().as_str());
    assert_eq!(
        rt.state.wizard.add.stage,
        AddStage::Networks,
        "Cancel drops the flow and shows the chooser"
    );
    assert_eq!(rt.state.wizard.sheet, Some(SheetKind::Add));
}

// ---------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------

#[test]
fn a_toast_raised_by_a_row_paints_above_the_accounts_layer() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    let id = beeper_lite_rune::view::accounts::row_id(&rt.state.accounts[0]);
    tap(&mut rt, AccountGearKey::new(&id).as_str());
    assert_eq!(rt.state.toasts.len(), 1, "the gear raised a toast");
    let wanted = rt.state.toasts[0].text.clone();

    let elements = rt.elements();
    let layer_at = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(AccountsKey::raw().as_str()))
        .expect("the accounts layer is mounted");
    let toast_at = elements
        .iter()
        .position(|e| e.text.as_deref() == Some(wanted.as_str()))
        .expect("the toast's text is in the tree");
    assert!(
        toast_at > layer_at,
        "the toast must be mounted after the layer so it paints on top \
         (layer at {layer_at}, toast at {toast_at})"
    );
    // And the surface is still open: the press did not fall through to it.
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

#[test]
fn an_empty_form_reports_a_friendly_issue_in_place() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    tap(&mut rt, WizardNetworkKey::new("imessage").as_str());
    assert_eq!(rt.state.wizard.add.stage, AddStage::Step(0));

    tap(&mut rt, WizardPrimaryKey::raw().as_str());
    let issue = rt.state.wizard.add.issue.clone().unwrap_or_default();
    assert_eq!(issue, "Enter your email address.");
    assert!(
        !issue.contains("protocol"),
        "raw protocol text leaked: {issue}"
    );
    assert_eq!(
        rt.state.wizard.add.stage,
        AddStage::Step(0),
        "an error does not advance"
    );
    let shown = rt
        .elements()
        .into_iter()
        .any(|e| e.text.as_deref() == Some(issue.as_str()));
    assert!(shown, "the issue is on screen next to the field");

    // Typing into the field clears it, so it cannot go stale (probe P2-3).
    type_into(&mut rt, WizardFieldKey::new("apple_id").as_str(), "y");
    assert!(rt.state.wizard.add.issue.is_none());
}

// ---------------------------------------------------------------------------
// Back in a multi-flow chooser
// ---------------------------------------------------------------------------

#[test]
fn back_leaves_the_whatsapp_flow_chooser() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    tap(&mut rt, WizardNetworkKey::new("whatsapp").as_str());
    assert_eq!(rt.state.wizard.add.stage, AddStage::Flows);
    assert!(rt.presented(WizardFlowKey::new("qr").as_str()).is_some());
    assert!(
        rt.presented(WizardFlowKey::new("pairing").as_str())
            .is_some()
    );

    tap(&mut rt, WizardBackKey::raw().as_str());
    assert_eq!(
        rt.state.wizard.add.stage,
        AddStage::Networks,
        "Back on the chooser returns to the network list (GTK P2-4)"
    );
    assert!(
        rt.presented(WizardNetworkKey::new("whatsapp").as_str())
            .is_some()
    );
}

#[test]
fn back_from_the_first_step_returns_to_its_own_chooser() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    msg(&mut rt, WizardMsg::ChooseNetwork("whatsapp"));
    msg(&mut rt, WizardMsg::ChooseFlow("pairing"));
    assert_eq!(rt.state.wizard.add.stage, AddStage::Step(0));
    tap(&mut rt, WizardBackKey::raw().as_str());
    assert_eq!(rt.state.wizard.add.stage, AddStage::Flows);
    tap(&mut rt, WizardBackKey::raw().as_str());
    assert_eq!(rt.state.wizard.add.stage, AddStage::Networks);
}

// ---------------------------------------------------------------------------
// The QR / code waiting state
// ---------------------------------------------------------------------------

#[test]
fn the_qr_step_waits_still_and_the_mock_scan_is_bounded() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    msg(&mut rt, WizardMsg::ChooseNetwork("signal"));
    assert!(rt.state.wizard.waiting());
    assert!(rt.presented(WizardWaitKey::raw().as_str()).is_some());
    assert!(rt.state.wizard.qr.is_some(), "the QR panel has a picture");

    // Fixtures do not auto-advance: two seconds of frames change nothing, and
    // the poll asks for no frames of its own (idle frames stay zero).
    let mut idle = 0;
    for i in 0..120 {
        let t = 1.0 / 60.0 * f64::from(i);
        let mut tx = Tx::default();
        if !rt.state.poll(t, &mut tx) {
            idle += 1;
        }
    }
    assert!(
        idle >= 118,
        "a waiting QR must not animate every frame: {idle}/120 idle"
    );
    assert_eq!(rt.state.wizard.add.stage, AddStage::Step(0));

    // With the mock scan on, it advances once per second and then stops asking.
    rt.state.wizard.auto_scan = true;
    let mut t = 0.0;
    for _ in 0..(beeper_lite_rune::wizard::MOCK_SCAN_POLLS + 2) {
        t += 1.0;
        rt.state.poll(t, &mut Tx::default());
    }
    assert_eq!(rt.state.wizard.add.stage, AddStage::Complete);
    assert!(!rt.state.wizard.waiting());
    let mut tx = Tx::default();
    assert!(
        !rt.state.poll(t + 5.0, &mut tx),
        "a complete step changes nothing, so the window can rest"
    );
}

#[test]
fn the_pairing_code_screen_shows_the_demo_code_and_no_user_secret() {
    let mut rt = runtime(400.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::AddAccount);
    msg(&mut rt, WizardMsg::ChooseNetwork("whatsapp"));
    msg(&mut rt, WizardMsg::ChooseFlow("pairing"));
    type_into(
        &mut rt,
        WizardFieldKey::new("phone").as_str(),
        "+14155550100",
    );
    tap(&mut rt, WizardPrimaryKey::raw().as_str());
    let Some(step) = rt.state.wizard.add_step() else {
        panic!("the phone step did not advance");
    };
    assert!(matches!(
        step,
        beeper_lite_rune::wizard_flows::StepSpec::Wait { .. }
    ));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("DEMO–7H3K"))
    );
    // The typed number is not repeated back anywhere in the tree.
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains("41555550100")))
    );
}

// ---------------------------------------------------------------------------
// Accounts list and bridge states
// ---------------------------------------------------------------------------

#[test]
fn every_bridge_state_has_a_row_and_the_right_action() {
    use beeper_lite_ui_model::model::{Account, AccountState, Network};
    let mut rt = runtime(1200.0);
    rt.state.accounts = AccountState::ALL
        .iter()
        .enumerate()
        .map(|(i, state)| Account {
            network: [Network::IMessage, Network::Sms, Network::WhatsApp][i % 3],
            display_name: format!("Login {i}"),
            state: *state,
            bridge_id: format!("login-{i}"),
            login_id: Some(format!("login-{i}")),
            username: None,
            message: None,
        })
        .collect();
    rt.invalidate();
    frame(&mut rt);
    open_accounts(&mut rt);
    for i in 0..AccountState::ALL.len() {
        let id = format!("login-{i}");
        assert!(
            rt.presented(AccountRowKey::new(&id).as_str()).is_some(),
            "row {id} for {:?} is missing",
            AccountState::ALL[i]
        );
        let state = AccountState::ALL[i];
        let chip = AccountChipKey::new(format!("{id}:{}", state.label()));
        assert!(
            rt.presented(chip.as_str()).is_some(),
            "chip for {} is missing",
            state.label()
        );
        if state.action().is_some() {
            assert!(
                rt.presented(AccountActionKey::new(&id).as_str()).is_some(),
                "{} needs an action",
                state.label()
            );
        }
    }
}

#[test]
fn reconnect_opens_the_wizard_bound_to_that_network() {
    use beeper_lite_ui_model::model::AccountState;
    let mut rt = runtime(1200.0);
    if let Some(account) = rt
        .state
        .accounts
        .iter_mut()
        .find(|a| a.network == beeper_lite_ui_model::model::Network::Signal)
    {
        account.state = AccountState::BadCredentials;
    }
    rt.invalidate();
    frame(&mut rt);
    open_accounts(&mut rt);
    let id = "signal".to_string();
    tap(&mut rt, AccountActionKey::new(&id).as_str());
    assert_eq!(rt.state.wizard.sheet, Some(SheetKind::Add));
    assert_eq!(
        rt.state.wizard.add.network, "signal",
        "Reconnect binds the flow to the broken network"
    );
    assert_eq!(rt.state.wizard.add.stage, AddStage::Step(0));
}

// ---------------------------------------------------------------------------
// Sign-in
// ---------------------------------------------------------------------------

#[test]
fn sign_in_takes_an_email_then_a_masked_code_and_never_renders_it() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    tap(&mut rt, AccountAddKey::raw().as_str());
    assert_eq!(rt.state.wizard.sheet, Some(SheetKind::Add));
    msg(&mut rt, WizardMsg::CloseSheet);
    msg(&mut rt, WizardMsg::OpenSignIn { recovery: false });
    assert_eq!(rt.state.wizard.sign_in.stage, SignInStage::Email);

    type_into(
        &mut rt,
        WizardFieldKey::new("email").as_str(),
        "you@example.com",
    );
    tap(&mut rt, WizardPrimaryKey::raw().as_str());
    assert_eq!(rt.state.wizard.sign_in.stage, SignInStage::Code);
    assert!(rt.state.wizard.subtitle().contains("y•••@example.com"));

    // Five digits is rejected; six is accepted, and the digits never appear in
    // the tree: a secure field reports no text at all.
    type_into(&mut rt, WizardFieldKey::new("code").as_str(), "12345");
    tap(&mut rt, WizardPrimaryKey::raw().as_str());
    assert!(rt.state.wizard.sign_in.issue.is_some());
    type_into(&mut rt, WizardFieldKey::new("code").as_str(), "6");
    assert!(rt.state.wizard.sign_in.issue.is_none());
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains("123456")))
    );
    tap(&mut rt, WizardPrimaryKey::raw().as_str());
    assert_eq!(rt.state.wizard.sheet, None, "signing in closes the sheet");
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
}

#[test]
fn the_recovery_code_is_its_own_entry_point() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    msg(&mut rt, WizardMsg::OpenSignIn { recovery: true });
    assert_eq!(rt.state.wizard.sign_in.stage, SignInStage::Recovery);
    assert!(rt.state.wizard.can_go_back());
    tap(&mut rt, WizardBackKey::raw().as_str());
    assert_eq!(rt.state.wizard.sign_in.stage, SignInStage::Email);
}

// ---------------------------------------------------------------------------
// A finished mock login lands in the list
// ---------------------------------------------------------------------------

#[test]
fn completing_a_mock_flow_adds_the_account() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    let before = rt.state.accounts.len();
    msg(&mut rt, WizardMsg::AddAccount);
    msg(&mut rt, WizardMsg::ChooseNetwork("signal"));
    // The mock "phone" confirms; auto_scan is off in fixtures, so advance it the
    // way the poll would.
    rt.state.wizard.auto_scan = true;
    let mut t = 0.0;
    for _ in 0..(beeper_lite_rune::wizard::MOCK_SCAN_POLLS + 6) {
        t += 1.0;
        rt.state.poll(t, &mut Tx::default());
    }
    rt.invalidate();
    settle(&mut rt);
    assert_eq!(rt.state.wizard.add.stage, AddStage::Complete);
    tap(&mut rt, WizardPrimaryKey::raw().as_str());
    assert_eq!(rt.state.wizard.sheet, None);
    assert_eq!(rt.state.accounts.len(), before + 1);
    assert_eq!(
        rt.state.accounts.last().map(|a| a.network),
        Some(beeper_lite_ui_model::model::Network::Signal)
    );
    assert!(
        rt.state.toasts.iter().any(|t| t.text.contains("connected")),
        "the completion is confirmed in place"
    );
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

#[test]
fn every_wizard_key_resolves_while_its_screen_is_up() {
    let mut rt = runtime(1200.0);
    open_accounts(&mut rt);
    assert!(rt.presented(AccountsKey::raw().as_str()).is_some());
    assert!(rt.presented(AccountAddKey::raw().as_str()).is_some());
    msg(&mut rt, WizardMsg::AddAccount);
    assert!(rt.presented(WizardKey::raw().as_str()).is_some());
    assert!(rt.presented(WizardCloseKey::raw().as_str()).is_some());
    assert!(
        rt.presented(WizardNetworkKey::new("signal").as_str())
            .is_some()
    );
    msg(&mut rt, WizardMsg::ChooseNetwork("signal"));
    assert!(rt.presented(WizardBackKey::raw().as_str()).is_some());
    assert!(rt.presented(WizardWaitKey::raw().as_str()).is_some());
    assert!(
        rt.presented(beeper_lite_rune::keys::WizardPulseKey::raw().as_str())
            .is_some()
    );
}

#[test]
fn the_layer_survives_a_compact_window() {
    let mut rt = runtime(400.0);
    open_accounts(&mut rt);
    assert!(rt.presented(AccountsKey::raw().as_str()).is_some());
    msg(&mut rt, WizardMsg::AddAccount);
    assert!(rt.presented(WizardKey::raw().as_str()).is_some());
    msg(&mut rt, WizardMsg::ChooseNetwork("whatsapp"));
    assert!(rt.presented(WizardFlowKey::new("qr").as_str()).is_some());
}
