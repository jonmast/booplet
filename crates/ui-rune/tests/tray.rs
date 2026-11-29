#![cfg(not(feature = "live"))]

//! Close to tray (booplet-e16): the close policy, the tray menu and the things
//! that must keep working while the window is hidden.
//!
//! No test opens a real tray or posts a notification: [`SharedTray`] and
//! [`SharedRecorder`] are the seams the app already exposes. The D-Bus and
//! window halves are the user's live check on Hyprland.

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::notify::SharedRecorder;
use booplet_rune::settings::{Pref, Section, SettingsMsg};
use booplet_rune::tray::{self, CloseAction, SharedTray, TrayAction};
use booplet_rune::view;
use booplet_ui_model::model::Msg;
use rune::{Env, Runtime, TrayItem, Tx};

fn runtime(state: AppState) -> Runtime<AppState> {
    let mut rt = Runtime::new(state, view, (1200.0, 900.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn with_tray(tray: SharedTray) -> AppState {
    let mut state = AppState::fixture();
    state.install_tray(Box::new(tray));
    state
}

fn enable(state: &mut AppState) {
    state.update(
        AppMsg::Settings(SettingsMsg::Pref(Pref::CloseToTray)),
        &mut Tx::default(),
    );
}

fn items(menu: &[TrayItem]) -> Vec<(String, String, bool)> {
    menu.iter()
        .filter_map(|item| match item {
            TrayItem::Action { id, label, enabled } => Some((id.clone(), label.clone(), *enabled)),
            _ => None,
        })
        .collect()
}

fn a_chat_that_is_not_open(state: &AppState, dm: bool) -> Option<String> {
    state
        .chats
        .iter()
        .find(|chat| chat.id != state.selected && chat.is_dm == dm && !chat.muted)
        .map(|chat| chat.id.clone())
        .or_else(|| {
            state
                .chats
                .iter()
                .find(|chat| chat.id != state.selected)
                .map(|chat| chat.id.clone())
        })
}

// ---------------------------------------------------------------------------
// The policy
// ---------------------------------------------------------------------------

#[test]
fn the_close_policy_is_a_table() {
    assert_eq!(
        tray::close_action(false, true, Some(true)),
        CloseAction::Quit,
        "off is today's close"
    );
    assert_eq!(
        tray::close_action(true, true, Some(true)),
        CloseAction::Hide,
        "on with an icon and a host hides"
    );
    assert_eq!(
        tray::close_action(true, true, Some(false)),
        CloseAction::Quit,
        "no StatusNotifier host: never invisible"
    );
    assert_eq!(
        tray::close_action(true, true, None),
        CloseAction::Quit,
        "an unanswered probe is not permission to hide"
    );
    assert_eq!(
        tray::close_action(true, false, Some(true)),
        CloseAction::Quit,
        "no icon registered means no way back"
    );
}

/// A `--hidden` login may hide only under the close policy's same three
/// conditions; anything less starts visible (booplet-dj1).
#[test]
fn the_hidden_launch_policy_is_the_close_policy() {
    assert!(!tray::start_hidden(false, true, Some(true)), "off: visible");
    assert!(tray::start_hidden(true, true, Some(true)));
    assert!(!tray::start_hidden(true, true, Some(false)), "no host");
    assert!(!tray::start_hidden(true, true, None), "probe unanswered");
    assert!(!tray::start_hidden(true, false, Some(true)), "no icon");
}

#[test]
fn a_hidden_launch_without_a_tray_starts_visible() {
    let mut state = with_tray(SharedTray::without_host());
    enable(&mut state);
    assert!(!state.should_start_hidden());
    state.start_hidden(true, &mut Tx::default());
    assert!(
        state.window_visible,
        "an autostarted app is never invisible with no tray"
    );
    assert!(state.window_focused);
}

#[test]
fn a_hidden_launch_with_a_working_tray_hides_the_window() {
    let mut state = with_tray(SharedTray::working());
    enable(&mut state);
    assert!(state.should_start_hidden());
    state.start_hidden(true, &mut Tx::default());
    assert!(!state.window_visible, "the login start is in the tray");
    assert!(!state.window_focused, "a hidden window is not on screen");
}

#[test]
fn a_recreated_window_is_not_hidden_again_by_the_login_launch() {
    let mut state = with_tray(SharedTray::working());
    enable(&mut state);
    state.start_hidden(true, &mut Tx::default());
    assert!(!state.window_visible, "the login start is in the tray");

    // Close to tray releases the window, and Rune runs `on_ready` again for the
    // one the tray recreates. That second ready must not re-apply the login
    // hide: the window would flash and vanish on every Show.
    state.set_window_visible(true, &mut Tx::default());
    state.start_hidden(true, &mut Tx::default());
    assert!(
        state.window_visible,
        "a window shown from the tray stays on screen"
    );
}

#[test]
fn without_the_request_or_the_setting_the_launch_stays_visible() {
    // The flag without the setting (a person running `--hidden` by hand).
    let mut state = with_tray(SharedTray::working());
    state.start_hidden(true, &mut Tx::default());
    assert!(state.window_visible, "close-to-tray off starts visible");

    // The setting without the flag (a normal launch).
    let mut state = with_tray(SharedTray::working());
    enable(&mut state);
    state.start_hidden(false, &mut Tx::default());
    assert!(state.window_visible, "a normal launch opens the window");
}

#[test]
fn off_by_default_and_quitting_when_off() {
    let state = AppState::fixture();
    assert!(!state.settings.notifications.close_to_tray);
    assert_eq!(state.close_action(), CloseAction::Quit);
    assert!(!state.close_to_tray_unavailable());
}

#[test]
fn the_setting_uses_the_installed_tray() {
    let tray = SharedTray::working();
    let mut state = with_tray(tray.clone());
    enable(&mut state);
    assert!(state.settings.notifications.close_to_tray);
    assert_eq!(state.close_action(), CloseAction::Hide);
    assert!(!state.close_to_tray_unavailable());

    // Turning it off drops the icon and restores quit.
    enable(&mut state);
    assert_eq!(state.close_action(), CloseAction::Quit);
}

#[test]
fn a_missing_host_quits_and_warns_in_settings() {
    let tray = SharedTray::without_host();
    let mut state = with_tray(tray);
    enable(&mut state);
    assert_eq!(state.close_action(), CloseAction::Quit);
    assert!(
        state.close_to_tray_unavailable(),
        "the settings pane must explain why the switch cannot hide"
    );
}

#[test]
fn the_settings_pane_explains_a_missing_tray() {
    let mut state = with_tray(SharedTray::without_host());
    enable(&mut state);
    let mut rt = runtime(state);
    rt.state
        .update(AppMsg::Settings(SettingsMsg::Open), &mut Tx::default());
    rt.state.update(
        AppMsg::Settings(SettingsMsg::Section(Section::Notifications)),
        &mut Tx::default(),
    );
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|el| el.text).collect();
    assert!(
        texts.iter().any(|line| line.contains("No system tray")),
        "the warning is on screen: {texts:?}"
    );
}

#[test]
fn a_tray_without_a_registered_icon_quits() {
    let tray = SharedTray::working();
    tray.set_registered(false);
    let mut state = with_tray(tray);
    enable(&mut state);
    assert_eq!(state.close_action(), CloseAction::Quit);
    assert!(state.close_to_tray_unavailable());
}

// ---------------------------------------------------------------------------
// The menu
// ---------------------------------------------------------------------------

#[test]
fn the_menu_offers_show_hide_unread_and_quit() {
    let tray = SharedTray::working();
    let state = with_tray(tray.clone());
    let menu = items(&tray.menu());
    assert_eq!(menu[0].0, tray::MENU_HIDE);
    assert_eq!(menu[0].1, "Hide Booplet");
    assert_eq!(menu[1].0, tray::MENU_UNREAD);
    assert!(!menu[1].2, "the unread row is a status, not a command");
    assert_eq!(menu.last().map(|row| row.0.as_str()), Some(tray::MENU_QUIT));

    // Hidden: the first row offers the way back.
    let mut state = state;
    state.set_window_visible(false, &mut Tx::default());
    let menu = items(&tray.menu());
    assert_eq!(menu[0].0, tray::MENU_SHOW);
    assert_eq!(menu[0].1, "Show Booplet");
    assert!(!state.window_focused, "a hidden window is not focused");
}

#[test]
fn the_unread_row_follows_the_inbox() {
    let tray = SharedTray::working();
    let mut state = with_tray(tray.clone());
    for chat in &mut state.chats {
        chat.unread = 0;
    }
    state.chats[0].unread = 3;
    state.chats[1].unread = 2;
    let mut tx = Tx::default();
    state.poll(1.0, &mut tx);
    let menu = items(&tray.menu());
    let unread = menu
        .iter()
        .find(|row| row.0 == tray::MENU_UNREAD)
        .map(|row| row.1.clone());
    assert_eq!(unread.as_deref(), Some("2 unread chats"));
}

// ---------------------------------------------------------------------------
// Hidden polling: notifications and clicks still route
// ---------------------------------------------------------------------------

#[test]
fn a_hidden_window_still_notifies_and_routes_a_click() {
    let mut state = AppState::fixture();
    let tray = SharedTray::working();
    state.install_tray(Box::new(tray));
    let recorder = SharedRecorder::default();
    state.desktop = Box::new(recorder.clone());
    enable(&mut state);

    // The window is hidden: poll still runs (Rune's hidden window path), so a
    // notification click both selects its chat and asks for the window back.
    state.set_window_visible(false, &mut Tx::default());
    assert!(!state.window_focused);
    let Some(target) = a_chat_that_is_not_open(&state, true) else {
        return;
    };
    recorder.click(&target, None);
    let mut tx = Tx::default();
    state.poll(1.0, &mut tx);
    assert_eq!(state.selected, target, "the click selected its chat");

    // A new DM in another chat still posts a desktop note while hidden: the
    // open chat is *not* considered on screen without focus.
    let Some(other) = a_chat_that_is_not_open(&state, true) else {
        return;
    };
    let msg = Msg::new("hidden-dm", "Maya", "still here", false, 1_763_251_200);
    state.notify_message(&other, &msg, false);
    assert_eq!(
        recorder.notes().len(),
        1,
        "a hidden app still notifies: {:?}",
        state.last_decision
    );
}

#[test]
fn tray_actions_are_drained_by_poll_while_hidden() {
    let tray = SharedTray::working();
    let mut state = with_tray(tray.clone());
    enable(&mut state);
    state.set_window_visible(false, &mut Tx::default());

    tray.push(TrayAction::Hide);
    tray.push(TrayAction::Show {
        token: Some("activation-token".into()),
    });
    tray.push(TrayAction::Quit);
    assert_eq!(tray.pending(), 3);

    let mut tx = Tx::default();
    state.poll(1.0, &mut tx);
    assert_eq!(tray.pending(), 0, "every queued interaction was handled");
    // There is no AppHandle in a fixture, so the window calls are no-ops; the
    // point here is that poll, not a mounted window, drains the queue.
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

#[test]
fn close_to_tray_persists_and_a_previous_file_defaults_off() {
    let dir = std::env::temp_dir().join(format!(
        "booplet-tray-store-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).ok();
    let config = booplet_core::config::Config {
        data_dir: dir.clone(),
        domain: booplet_core::config::DEFAULT_DOMAIN.to_owned(),
    };
    let path = booplet_rune::settings::Settings::path(&config);
    let mut settings = booplet_rune::settings::Settings::load(&config);
    settings.notifications.close_to_tray = true;
    settings.save();
    let reloaded = booplet_rune::settings::Settings::load(&config);
    assert!(reloaded.notifications.close_to_tray);

    // A file written before the field existed keeps the default (off):
    // `close_to_tray` is `#[serde(default)]`, so no schema bump was needed.
    // Written at the current version so this stays a "missing field" test, not
    // a migration test (v4 is the first with the window frame).
    std::fs::write(
        &path,
        format!(
            r#"{{"version":{},"appearance":"system","accent":"blue","density":"comfortable",
            "notifications":{{"enabled":true,"preview":true,"sound":false,"mentions_only":false}},
            "accounts":{{}},"recent":[]}}"#,
            booplet_rune::settings::STORE_VERSION
        ),
    )
    .ok();
    let old = booplet_rune::settings::Settings::load(&config);
    assert!(!old.notifications.close_to_tray);
    assert_eq!(old.notice, None, "still the current schema");
    std::fs::remove_dir_all(&dir).ok();
}
