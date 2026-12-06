#![cfg(not(feature = "live"))]

//! Settings, driven through Rune's own `Runtime` and through the store.
//!
//! The two things this file exists to prove:
//!
//! * the **store** is versioned and defensive — a round trip, a v1 migration
//!   that drops the old GTK geometry (the 8fcbd17 lesson), a corrupt file that
//!   falls back to defaults and says so, and a schema with no layout mode,
//!   sidebar width or compact pin (the window frame of booplet-4da is the one
//!   geometry it keeps, deliberately);
//! * the **surface** behaves like a layer: Ctrl+, opens it, the Accounts
//!   section opens P4's accounts surface *above* it, Escape closes one layer per
//!   press, a theme change crossfades (the window keeps animating while no rect
//!   moves), and account deletion asks once and removes the row.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use booplet_core::config::{Config, DEFAULT_DOMAIN};
use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::keys::{
    AccountAddKey, AccountsKey, ComposerKey, SettingsAccountRowKey, SettingsCancelDeleteKey,
    SettingsCardKey, SettingsChoiceKey, SettingsCloseKey, SettingsConfirmKey, SettingsDeleteKey,
    SettingsKey, SettingsManageKey, SettingsNavKey, SettingsNoticeDismissKey, SettingsNoticeKey,
    SettingsPaneKey, SettingsPreviewKey, SettingsResetKey, SettingsResetShortcutsKey,
    SettingsShortcutChangeKey, SettingsShortcutResetKey, SettingsToggleKey, WizardKey,
};
use booplet_rune::search_state::{ChatKind, SearchMsg, TimeRange};
use booplet_rune::settings::{
    self, ACCENTS, Appearance, Density, Notice, Pref, STORE_FILE, STORE_VERSION, Section, Settings,
    SettingsMsg,
};
use booplet_rune::shortcuts::ShortcutId;
use booplet_rune::theme::Skin;
use booplet_rune::view;
use booplet_rune::wizard::{Layer, WizardMsg};
use booplet_ui_model::backend::Backend;
use booplet_ui_model::model::{Account, AccountState, Chat, Msg, Network};
use rune::{Env, Key, KeyEvent, KeyPlatform, Mods, Runtime, Tx};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

fn runtime(w: f32) -> Runtime<AppState> {
    let mut rt = Runtime::new(AppState::fixture(), view, (w, 800.0), Env::new(true, 1.0));
    rt.on_key = Some(booplet_rune::input::on_key);
    rt.poll = Some(booplet_rune::input::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn frame(rt: &mut Runtime<AppState>) {
    rt.frame(1.0 / 60.0);
}

fn settle(rt: &mut Runtime<AppState>) {
    for _ in 0..24 {
        frame(rt);
    }
}

fn msg(rt: &mut Runtime<AppState>, m: SettingsMsg) {
    rt.state.update(AppMsg::Settings(m), &mut Tx::default());
    rt.invalidate();
    settle(rt);
}

fn open(rt: &mut Runtime<AppState>, section: Section) {
    msg(rt, SettingsMsg::Open);
    msg(rt, SettingsMsg::Section(section));
}

fn press_ctrl_comma(rt: &mut Runtime<AppState>) {
    rt.key(KeyEvent {
        key: Key::Command(','),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    settle(rt);
}

fn escape(rt: &mut Runtime<AppState>) {
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(rt);
}

fn tap(rt: &mut Runtime<AppState>, key: &str) {
    let Some((rect, _)) = rt.presented(key) else {
        panic!("{key} is not on screen, so it cannot be pressed");
    };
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

fn shown(rt: &Runtime<AppState>, key: &str) -> bool {
    rt.presented(key).is_some()
}

fn temp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "booplet-rune-settings-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

fn config(dir: &Path) -> Config {
    Config {
        data_dir: dir.to_path_buf(),
        domain: DEFAULT_DOMAIN.to_owned(),
    }
}

fn stored_json(dir: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.join(STORE_FILE)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The layer
// ---------------------------------------------------------------------------

#[test]
fn ctrl_comma_opens_the_settings_surface() {
    let mut rt = runtime(1200.0);
    assert!(!shown(&rt, SettingsKey::raw().as_str()));
    press_ctrl_comma(&mut rt);
    assert!(rt.state.settings.open, "Ctrl+, opens Settings");
    assert!(shown(&rt, SettingsKey::raw().as_str()));
    assert!(shown(&rt, SettingsCardKey::raw().as_str()));
    assert!(shown(&rt, SettingsCloseKey::raw().as_str()));
    assert_eq!(rt.state.settings.section, Section::Appearance);
    assert!(shown(
        &rt,
        SettingsPaneKey::new(Section::Appearance.id()).as_str()
    ));
    assert!(
        rt.state.wizard.layer == Layer::Closed,
        "the accounts surface is reached from Settings now, not opened under it"
    );
}

#[test]
fn the_accounts_section_opens_the_accounts_surface_above_settings() {
    let mut rt = runtime(1200.0);
    press_ctrl_comma(&mut rt);
    msg(&mut rt, SettingsMsg::Section(Section::Accounts));
    assert!(shown(&rt, SettingsManageKey::raw().as_str()));

    tap(&mut rt, SettingsManageKey::raw().as_str());
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
    assert!(shown(&rt, AccountsKey::raw().as_str()));
    assert!(shown(&rt, AccountAddKey::raw().as_str()));
    assert!(
        rt.state.settings.open,
        "Settings stays behind the accounts surface"
    );

    // Paint order: the accounts layer is mounted after Settings, so it is the
    // topmost modal and Escape reaches it first.
    let elements = rt.elements();
    let settings_at = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(SettingsKey::raw().as_str()))
        .expect("settings is mounted");
    let accounts_at = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(AccountsKey::raw().as_str()))
        .expect("accounts is mounted");
    assert!(
        accounts_at > settings_at,
        "accounts must mount after settings (settings {settings_at}, accounts {accounts_at})"
    );

    // Escape, one layer per press: the accounts surface, then Settings.
    escape(&mut rt);
    assert_eq!(rt.state.wizard.layer, Layer::Closed);
    assert!(!shown(&rt, AccountsKey::raw().as_str()));
    assert!(rt.state.settings.open);
    assert!(shown(&rt, SettingsKey::raw().as_str()));

    escape(&mut rt);
    assert!(!rt.state.settings.open);
    assert!(!shown(&rt, SettingsKey::raw().as_str()));
    assert!(
        rt.state.composer.focused,
        "the draft takes the keyboard back"
    );
}

#[test]
fn escape_on_settings_alone_closes_it_and_keeps_the_draft() {
    let mut rt = runtime(1000.0);
    rt.state.composer.text = "half a thought".into();
    rt.state.composer.focus = rt.state.composer.text.len();
    rt.state.composer.anchor = rt.state.composer.focus;
    press_ctrl_comma(&mut rt);
    assert!(!rt.state.composer.focused);
    escape(&mut rt);
    assert!(!rt.state.settings.open);
    assert!(rt.state.composer.focused);
    assert_eq!(rt.state.composer.text, "half a thought");
    assert!(shown(&rt, ComposerKey::raw().as_str()));
}

#[test]
fn every_section_has_a_pane_and_the_nav_reaches_it() {
    let mut rt = runtime(1200.0);
    press_ctrl_comma(&mut rt);
    for section in Section::ALL {
        tap(&mut rt, SettingsNavKey::new(section.id()).as_str());
        assert_eq!(rt.state.settings.section, section);
        assert!(
            shown(&rt, SettingsPaneKey::new(section.id()).as_str()),
            "{} has a pane",
            section.label()
        );
    }
    // The panes really are different content, not one pane with a new key.
    tap(
        &mut rt,
        SettingsNavKey::new(Section::Appearance.id()).as_str(),
    );
    assert!(shown(&rt, SettingsPreviewKey::raw().as_str()));
    assert!(!shown(&rt, SettingsManageKey::raw().as_str()));
    tap(
        &mut rt,
        SettingsNavKey::new(Section::Notifications.id()).as_str(),
    );
    assert!(shown(
        &rt,
        SettingsToggleKey::new(Pref::Notify.id()).as_str()
    ));
    tap(&mut rt, SettingsNavKey::new(Section::Privacy.id()).as_str());
    assert!(shown(
        &rt,
        SettingsToggleKey::new(Pref::ReadOnlyBadge.id()).as_str()
    ));
    tap(&mut rt, SettingsNavKey::new(Section::About.id()).as_str());
    assert!(shown(&rt, SettingsResetKey::raw().as_str()));
}

#[test]
fn a_compact_window_shows_the_chip_nav() {
    let mut rt = runtime(400.0);
    press_ctrl_comma(&mut rt);
    assert!(shown(&rt, SettingsCardKey::raw().as_str()));
    for section in Section::ALL {
        assert!(
            shown(&rt, SettingsNavKey::new(section.id()).as_str()),
            "{} is reachable at 400",
            section.label()
        );
    }
    tap(
        &mut rt,
        SettingsNavKey::new(Section::Accounts.id()).as_str(),
    );
    assert_eq!(rt.state.settings.section, Section::Accounts);
    assert!(shown(
        &rt,
        SettingsPaneKey::new(Section::Accounts.id()).as_str()
    ));
}

// ---------------------------------------------------------------------------
// Appearance
// ---------------------------------------------------------------------------

#[test]
fn a_theme_change_crossfades_instead_of_snapping() {
    let mut rt = runtime(1200.0);
    press_ctrl_comma(&mut rt);
    // At rest before the click, so the count below is this change's motion.
    for _ in 0..90 {
        frame(&mut rt);
        if !rt.animating {
            break;
        }
    }
    let (card_before, _) = rt
        .presented(SettingsCardKey::raw().as_str())
        .unwrap_or(([0.0; 4], 1.0));

    let key = SettingsChoiceKey::new("appearance-light");
    let Some((rect, _)) = rt.presented(key.as_str()) else {
        panic!("the Light choice is on screen");
    };
    let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frame(&mut rt);
    assert_eq!(
        rt.state.settings.appearance,
        Appearance::Light,
        "the click changed the preference"
    );

    // The colour spring is 0.4 s (settings::THEME_SPRING); the press spring is
    // 0.25 s. More than ~0.33 s of animation therefore cannot be the press:
    // the palette itself is dissolving.
    let mut animated = 0;
    let mut last_animating = 0;
    for i in 0..40 {
        let moved = rt.frame(1.0 / 60.0);
        let _ = moved;
        if rt.animating {
            animated += 1;
            last_animating = i + 1;
        }
    }
    assert!(
        last_animating >= 20,
        "the theme change must keep animating past the press spring \
         ({last_animating} frames of {animated})"
    );

    // …and it is a colour change, not a layout one: the card never moved.
    settle(&mut rt);
    let (card_after, _) = rt
        .presented(SettingsCardKey::raw().as_str())
        .unwrap_or(([0.0; 4], 1.0));
    assert_eq!(
        card_before, card_after,
        "a palette crossfade must not move the card"
    );
    assert_eq!(rt.state.settings.appearance, Appearance::Light);
}

#[test]
fn the_accent_reaches_every_colour_the_shell_uses() {
    // The shipped slot keeps its hand-tuned blue; another slot tints the accent
    // and derives the pressed gradient from it.
    let shipped = Skin::new(true);
    assert_eq!(Skin::themed(true, 0).accent, shipped.accent);
    let purple = Skin::themed(true, 1);
    assert_eq!(purple.accent, rune::tok::accent(1, true));
    assert_ne!(purple.accent, shipped.accent);
    assert_ne!(purple.accent_top, shipped.accent_top);

    let mut rt = runtime(1200.0);
    open(&mut rt, Section::Appearance);
    for slot in 0..ACCENTS {
        assert!(
            shown(
                &rt,
                booplet_rune::keys::SettingsAccentKey::new(slot.to_string()).as_str()
            ),
            "accent {slot} is offered"
        );
    }
    tap(
        &mut rt,
        booplet_rune::keys::SettingsAccentKey::new("2").as_str(),
    );
    assert_eq!(rt.state.settings.accent, 2);
    assert_eq!(rt.state.settings.accent_name(), "pink");
}

#[test]
fn density_changes_the_settings_rows() {
    let mut rt = runtime(1200.0);
    open(&mut rt, Section::Notifications);
    let key = SettingsToggleKey::new(Pref::Notify.id());
    let (comfortable, _) = rt
        .presented(key.as_str())
        .expect("the notifications switch is on screen");
    msg(&mut rt, SettingsMsg::Density(Density::Compact));
    let (compact, _) = rt
        .presented(key.as_str())
        .expect("the notifications switch survives the density change");
    assert!(
        compact[3] < comfortable[3],
        "compact rows are shorter ({comfortable:?} → {compact:?})"
    );
    assert_eq!(rt.state.settings.density, Density::Compact);
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

#[test]
fn preferences_round_trip_through_the_config() {
    let dir = temp_dir("round-trip");
    let config = config(&dir);
    let path = Settings::path(&config);
    assert_eq!(path, dir.join(STORE_FILE));

    let mut state = AppState::fixture();
    state.settings.attach_store(&path);
    let mut tx = Tx::default();
    state.update(
        AppMsg::Settings(SettingsMsg::Appearance(Appearance::Dark)),
        &mut tx,
    );
    state.update(AppMsg::Settings(SettingsMsg::Accent(4)), &mut tx);
    state.update(
        AppMsg::Settings(SettingsMsg::Density(Density::Compact)),
        &mut tx,
    );
    state.update(AppMsg::Settings(SettingsMsg::Pref(Pref::Sound)), &mut tx);
    let id = booplet_rune::view::accounts::row_id(&state.accounts[0]);
    state.update(
        AppMsg::Settings(SettingsMsg::AccountSwitch {
            id: id.clone(),
            which: booplet_rune::settings::AccountSwitch::Notify,
            on: false,
        }),
        &mut tx,
    );

    // A new process: load the same file.
    let reloaded = Settings::load(&config);
    assert_eq!(reloaded.appearance, Appearance::Dark);
    assert_eq!(reloaded.accent, 4);
    assert_eq!(reloaded.density, Density::Compact);
    assert!(reloaded.notifications.sound);
    assert!(!reloaded.account(&id).notify);
    assert_eq!(reloaded.notice, None);
    assert_eq!(stored_json(&dir)["version"], STORE_VERSION);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_store_keeps_a_window_frame_but_never_a_layout_mode() {
    let dir = temp_dir("schema");
    let config = config(&dir);
    let mut settings = Settings::load(&config);
    settings.appearance = Appearance::Dark;
    settings.density = Density::Compact;
    settings.save();

    let value = stored_json(&dir);
    let mut keys: Vec<String> = value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "accent",
            "accounts",
            "appearance",
            "density",
            "notifications",
            "privacy",
            "recent",
            "search",
            "shortcuts",
            "updates",
            "version",
            "window"
        ],
        "the schema keeps only a window frame; no layout/sidebar/mode field (8fcbd17)"
    );
    // booplet-4da's frame is nested, so no top-level width/height returns.
    for forbidden in [
        "width",
        "height",
        "layout",
        "mode",
        "sidebar",
        "compact_pin",
    ] {
        assert!(value.get(forbidden).is_none(), "{forbidden} is not stored");
    }
    let frame = value.get("window").expect("the frame is stored");
    assert_eq!(frame["width"], serde_json::json!(1340.0));
    assert_eq!(frame["height"], serde_json::json!(900.0));
    assert!(frame["maximized"].is_boolean());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn closing_remembers_the_drawn_window_frame() {
    let dir = temp_dir("frame");
    let config = config(&dir);
    let mut state = AppState::fixture();
    state.settings = Settings::load(&config);
    // The last drawn viewport: what a windowed run samples each frame.
    state.width = 1512.0;
    state.height = 982.0;
    state.saving_for_quit();

    let reloaded = Settings::load(&config);
    assert_eq!(reloaded.window.width, 1512.0);
    assert_eq!(reloaded.window.height, 982.0);
    assert_eq!(
        reloaded.window.position, None,
        "a fixture has no native window to report a position"
    );
    assert!(!reloaded.window.maximized);
    assert_eq!(
        Settings::launch_frame(&config),
        reloaded.window,
        "the next launch reads the frame before Rune builds the window"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_old_store_migrates_and_the_window_geometry_is_dropped() {
    let dir = temp_dir("v1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(STORE_FILE),
        r#"{"version":1,"theme":"dark","accent":"green","density":"cozy",
            "width":1280,"height":800,"sidebar_width":340,"compact":false}"#,
    )
    .unwrap();

    let settings = Settings::load(&config(&dir));
    assert_eq!(settings.appearance, Appearance::Dark);
    assert_eq!(settings.accent_name(), "green");
    assert_eq!(
        settings.density,
        Density::Comfortable,
        "v1's unknown density falls back to the default"
    );
    assert_eq!(settings.notice, Some(Notice::Migrated { from: 1 }));

    let value = stored_json(&dir);
    assert_eq!(value["version"], STORE_VERSION);
    for dropped in ["width", "height", "sidebar_width", "compact"] {
        assert!(value.get(dropped).is_none(), "{dropped} must be gone");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_corrupt_store_resets_defaults_and_the_surface_says_so() {
    let dir = temp_dir("corrupt");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(STORE_FILE), "{ a truncated file").unwrap();

    let settings = Settings::load(&config(&dir));
    assert_eq!(settings.notice, Some(Notice::Reset));
    assert_eq!(settings.appearance, Appearance::System);
    assert!(
        dir.join("ui-settings.json.corrupt").exists(),
        "the unreadable file is kept as evidence"
    );
    assert_eq!(stored_json(&dir)["version"], STORE_VERSION);

    // The banner is real UI, not just a field: it is on the first pane, and it
    // dismisses.
    let mut rt = runtime(1200.0);
    rt.state.settings = settings;
    rt.invalidate();
    settle(&mut rt);
    press_ctrl_comma(&mut rt);
    assert!(shown(&rt, SettingsNoticeKey::raw().as_str()));
    tap(&mut rt, SettingsNoticeDismissKey::raw().as_str());
    assert!(!shown(&rt, SettingsNoticeKey::raw().as_str()));
    assert!(rt.state.settings.notice.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_store_is_not_read_by_a_headless_run() {
    // The binary skips the store for `--snap`/`--trace`/… so a golden cannot
    // depend on the developer's theme. `AppState::fixture` is memory-only, and
    // so is every tooling run.
    assert!(settings::tooling_args([
        "--snap".to_string(),
        "scene.png".to_string()
    ]));
    let state = AppState::fixture();
    assert!(state.settings.store_path().is_none());
}

// ---------------------------------------------------------------------------
// Accounts: per-account switches and the mock delete
// ---------------------------------------------------------------------------

#[test]
fn every_account_has_its_own_notification_switches() {
    let dir = temp_dir("accounts");
    let config = config(&dir);
    let mut rt = runtime(1200.0);
    rt.state.settings.attach_store(Settings::path(&config));
    open(&mut rt, Section::Accounts);

    let ids: Vec<String> = rt
        .state
        .accounts
        .iter()
        .map(booplet_rune::view::accounts::row_id)
        .collect();
    assert!(!ids.is_empty(), "the fixture has accounts");
    for id in &ids {
        assert!(
            shown(&rt, SettingsAccountRowKey::new(id).as_str()),
            "{id} has a row"
        );
        assert!(
            shown(&rt, SettingsToggleKey::new(format!("{id}/notify")).as_str()),
            "{id} has a notification switch"
        );
    }

    let first = ids[0].clone();
    tap(
        &mut rt,
        SettingsToggleKey::new(format!("{first}/notify")).as_str(),
    );
    assert!(!rt.state.settings.account(&first).notify);
    assert!(
        !stored_json(&dir)["accounts"][&first]["notify"]
            .as_bool()
            .unwrap_or(true),
        "the override is in the store"
    );

    // Back on again: the map drops the row rather than keeping a default entry.
    tap(
        &mut rt,
        SettingsToggleKey::new(format!("{first}/notify")).as_str(),
    );
    assert!(rt.state.settings.account(&first).notify);
    assert!(
        stored_json(&dir)["accounts"].get(&first).is_none(),
        "an account on the defaults takes no space in the store"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deleting_an_account_asks_once_then_removes_the_row() {
    let mut rt = runtime(1200.0);
    open(&mut rt, Section::Accounts);
    let before = rt.state.accounts.len();
    let id = booplet_rune::view::accounts::row_id(&rt.state.accounts[0]);

    tap(&mut rt, SettingsDeleteKey::new(&id).as_str());
    assert_eq!(
        rt.state.settings.confirm_delete.as_deref(),
        Some(id.as_str())
    );
    assert_eq!(
        rt.state.accounts.len(),
        before,
        "arming the delete does not delete"
    );
    assert!(shown(&rt, SettingsConfirmKey::new(&id).as_str()));
    assert!(shown(&rt, SettingsCancelDeleteKey::new(&id).as_str()));

    tap(&mut rt, SettingsCancelDeleteKey::new(&id).as_str());
    assert_eq!(rt.state.settings.confirm_delete, None);
    assert_eq!(rt.state.accounts.len(), before);

    tap(&mut rt, SettingsDeleteKey::new(&id).as_str());
    tap(&mut rt, SettingsConfirmKey::new(&id).as_str());
    assert_eq!(rt.state.accounts.len(), before - 1);
    assert!(
        !rt.state
            .accounts
            .iter()
            .any(|a| booplet_rune::view::accounts::row_id(a) == id),
        "the row is gone"
    );
    assert!(!shown(&rt, SettingsAccountRowKey::new(&id).as_str()));
    assert!(
        rt.state.toasts.iter().any(|t| t.text.contains("Removed")),
        "the removal is reported"
    );
}

/// A backend that claims to be live: the settings surface must refuse local
/// account changes instead of pretending they worked.
struct ReadOnly;

impl Backend for ReadOnly {
    fn label(&self) -> &str {
        "live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn chats(&self) -> Vec<Chat> {
        Vec::new()
    }
    fn open_chat(&self, _: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn accounts(&self) -> Vec<Account> {
        vec![Account {
            network: Network::IMessage,
            display_name: "Nora".into(),
            state: AccountState::Connected,
            bridge_id: "live-nora".into(),
            login_id: Some("login".into()),
            username: None,
            message: None,
        }]
    }
}

#[test]
fn a_read_only_backend_refuses_to_delete_an_account() {
    let mut rt = runtime(1200.0);
    rt.state.backend = Rc::new(ReadOnly);
    rt.state.accounts = rt.state.backend.accounts();
    rt.invalidate();
    settle(&mut rt);
    open(&mut rt, Section::Accounts);
    let id = booplet_rune::view::accounts::row_id(&rt.state.accounts[0]);
    tap(&mut rt, SettingsDeleteKey::new(&id).as_str());
    tap(&mut rt, SettingsConfirmKey::new(&id).as_str());
    assert_eq!(rt.state.accounts.len(), 1, "nothing is removed on live");
    assert!(
        rt.state
            .toasts
            .iter()
            .any(|t| t.text.contains("unlinked in Beeper")),
        "the refusal is loud: {:?}",
        rt.state.toasts
    );
}

#[test]
fn reset_restores_the_shipped_preferences_and_saves_them() {
    let dir = temp_dir("reset");
    let config = config(&dir);
    let mut rt = runtime(1200.0);
    rt.state.settings.attach_store(Settings::path(&config));
    open(&mut rt, Section::Appearance);
    msg(&mut rt, SettingsMsg::Appearance(Appearance::Dark));
    msg(&mut rt, SettingsMsg::Accent(5));
    msg(&mut rt, SettingsMsg::Density(Density::Compact));

    tap(&mut rt, SettingsNavKey::new(Section::About.id()).as_str());
    tap(&mut rt, SettingsResetKey::raw().as_str());
    assert_eq!(rt.state.settings.appearance, Appearance::System);
    assert_eq!(rt.state.settings.accent, 0);
    assert_eq!(rt.state.settings.density, Density::Comfortable);
    assert!(
        rt.state.settings.open,
        "Reset does not close the surface under the user"
    );
    assert_eq!(stored_json(&dir)["accent"], "blue");
    assert!(
        rt.state.toasts.iter().any(|t| t.text.contains("reset")),
        "the reset is reported"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_keeps_the_chats_and_the_wizard_state() {
    // A settings change is not allowed to disturb the rest of the app: the
    // selected chat, its timeline and an open accounts sheet all survive.
    let mut rt = runtime(1200.0);
    let selected = rt.state.selected.clone();
    let rows = rt.state.timeline.len();
    open(&mut rt, Section::Accounts);
    msg(&mut rt, SettingsMsg::ManageAccounts);
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
    msg(&mut rt, SettingsMsg::Appearance(Appearance::Light));
    assert_eq!(rt.state.selected, selected);
    assert_eq!(rt.state.timeline.len(), rows);
    assert_eq!(rt.state.wizard.layer, Layer::Accounts);
    rt.state.update(
        AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
        &mut Tx::default(),
    );
    rt.invalidate();
    settle(&mut rt);
    assert!(shown(&rt, WizardKey::raw().as_str()));
}

// ---------------------------------------------------------------------------
// Global search filters (booplet-qql)
// ---------------------------------------------------------------------------

#[test]
fn the_global_search_chips_round_trip_through_the_store() {
    let dir = temp_dir("search-filters");
    let path = dir.join(STORE_FILE);
    let mut state = AppState::with_mock_and_settings(50, path.clone());
    let mut tx = Tx::default();
    for msg in [
        SearchMsg::FilterNetwork(Some(Network::Signal)),
        SearchMsg::FilterKind(ChatKind::Dms),
        SearchMsg::FilterTime(TimeRange::Week),
    ] {
        state.update(AppMsg::Search(msg), &mut tx);
    }
    assert_eq!(state.settings.search.network, Some(Network::Signal));
    assert_eq!(state.settings.search.kind, ChatKind::Dms);
    assert_eq!(state.settings.search.time, TimeRange::Week);
    assert_eq!(stored_json(&dir)["search"]["network"], "signal");
    assert_eq!(stored_json(&dir)["search"]["kind"], "dms");
    assert_eq!(stored_json(&dir)["search"]["time"], "week");

    // A new process reads the same file back into the layer.
    let reloaded = AppState::with_mock_and_settings(50, path.clone());
    assert_eq!(reloaded.search.network, Some(Network::Signal));
    assert_eq!(reloaded.search.kind, ChatKind::Dms);
    assert_eq!(reloaded.search.time, TimeRange::Week);
    assert_eq!(
        reloaded.search.time_anchor, 0,
        "the relative window is re-anchored when the layer opens"
    );

    // Pressing the active chip clears it, and the clear is persisted too.
    let mut reloaded = reloaded;
    reloaded.update(
        AppMsg::Search(SearchMsg::FilterKind(ChatKind::Dms)),
        &mut tx,
    );
    assert_eq!(reloaded.settings.search.kind, ChatKind::Any);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_store_from_before_the_search_chips_defaults_to_everything() {
    let dir = temp_dir("search-defaults");
    std::fs::create_dir_all(&dir).unwrap();
    // A v4 file written before booplet-qql has no `search` object.
    std::fs::write(
        dir.join(STORE_FILE),
        r#"{"version":4,"appearance":"dark","accent":"blue","density":"comfortable"}"#,
    )
    .unwrap();
    let settings = Settings::load(&config(&dir));
    assert_eq!(settings.search.network, None);
    assert_eq!(settings.search.kind, ChatKind::Any);
    assert_eq!(settings.search.time, TimeRange::Any);
    assert_eq!(
        settings.notice, None,
        "an unchanged v4 file is not a migration"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Remappable shortcuts (booplet-x0u.6)
// ---------------------------------------------------------------------------

fn ctrl(extra: Mods) -> Mods {
    Mods {
        cmd: true,
        ctrl: true,
        ..extra
    }
}

#[test]
fn a_remapped_chord_round_trips_through_the_store() {
    let dir = temp_dir("remap-store");
    let config = config(&dir);
    let mut settings = Settings::load(&config);
    settings.apply(SettingsMsg::Remap {
        id: ShortcutId::Switch,
        keys: "mod+shift+k".into(),
    });
    assert!(!settings.shortcuts.is_empty(), "the remap was taken");
    settings.save();

    let reloaded = Settings::load(&config);
    assert_eq!(reloaded.notice, None, "our own file is not a migration");
    assert_eq!(
        reloaded
            .shortcuts
            .summary(ShortcutId::Switch, KeyPlatform::Linux),
        "Ctrl+Shift+K",
        "the new process reads the user's chord"
    );
    // The file names the typed row id, not a Rust variant or a raw action.
    let value = stored_json(&dir);
    assert_eq!(value["shortcuts"][0]["id"], "switch");
    assert_eq!(value["shortcuts"][0]["keys"], "mod+shift+k");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_taken_chord_is_refused_and_names_the_conflicting_action() {
    let mut settings = Settings::memory();
    settings.apply(SettingsMsg::Capture(Some(ShortcutId::SaveSelected)));
    settings.apply(SettingsMsg::Remap {
        id: ShortcutId::SaveSelected,
        keys: "mod+k".into(),
    });
    assert!(
        settings.shortcuts.is_empty(),
        "the taken chord was not stored"
    );
    let why = settings.capture_error.clone().unwrap_or_default();
    assert!(
        why.contains("Quick switch"),
        "the refusal names the row that owns it: {why}"
    );
    assert_eq!(
        settings.capture,
        Some(ShortcutId::SaveSelected),
        "a refused press keeps capturing so the user can try another chord"
    );
    // A chord a row already has is a reset, not a conflict.
    settings.apply(SettingsMsg::Remap {
        id: ShortcutId::Switch,
        keys: "mod+k".into(),
    });
    assert!(settings.capture_error.is_none());
    assert!(!settings.shortcuts.is_remapped(ShortcutId::Switch));
}

#[test]
fn a_bare_key_and_an_escape_are_not_shortcuts() {
    let mut settings = Settings::memory();
    settings.apply(SettingsMsg::Capture(Some(ShortcutId::Switch)));
    settings.apply(SettingsMsg::Remap {
        id: ShortcutId::Switch,
        keys: "s".into(),
    });
    assert!(settings.shortcuts.is_empty());
    assert!(settings.capture_error.is_some());
    assert_eq!(settings.capture, Some(ShortcutId::Switch));
}

#[test]
fn one_row_and_every_row_reset_to_the_defaults() {
    let mut settings = Settings::memory();
    for (id, keys) in [
        (ShortcutId::Switch, "mod+shift+k"),
        (ShortcutId::SaveSelected, "ctrl+alt+s"),
    ] {
        settings.apply(SettingsMsg::Remap {
            id,
            keys: keys.into(),
        });
    }
    assert_eq!(settings.shortcuts.len(), 2);
    settings.apply(SettingsMsg::ResetShortcut(ShortcutId::Switch));
    assert!(!settings.shortcuts.is_remapped(ShortcutId::Switch));
    assert!(settings.shortcuts.is_remapped(ShortcutId::SaveSelected));
    settings.apply(SettingsMsg::ResetShortcuts);
    assert!(settings.shortcuts.is_empty());
    assert_eq!(
        settings
            .shortcuts
            .summary(ShortcutId::Switch, KeyPlatform::Linux),
        "Ctrl+K"
    );
}

#[test]
fn an_unknown_stored_id_is_ignored_and_the_file_keeps_its_other_remaps() {
    let dir = temp_dir("remap-unknown");
    let config = config(&dir);
    let path = Settings::path(&config);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        &path,
        r#"{"version":4,"appearance":"dark","accent":"blue","density":"comfortable",
            "shortcuts":[{"id":"invented-row","keys":"mod+9"},
                         {"id":"switch","keys":"mod+shift+k"}]}"#,
    )
    .unwrap();
    let settings = Settings::load(&config);
    assert_eq!(
        settings.notice, None,
        "an unknown row is not a corrupt file"
    );
    assert_eq!(settings.appearance, Appearance::Dark, "the rest loaded");
    assert_eq!(settings.shortcuts.len(), 1, "the known id survived");
    assert_eq!(
        settings
            .shortcuts
            .summary(ShortcutId::Switch, KeyPlatform::Linux),
        "Ctrl+Shift+K"
    );
    assert!(!path.with_extension("json.corrupt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_store_from_before_the_shortcuts_page_keeps_every_default() {
    let dir = temp_dir("remap-old-store");
    let config = config(&dir);
    let path = Settings::path(&config);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        &path,
        r#"{"version":4,"appearance":"light","accent":"blue","density":"comfortable"}"#,
    )
    .unwrap();
    let mut settings = Settings::load(&config);
    assert_eq!(settings.notice, None);
    assert!(settings.shortcuts.is_empty());
    // ... and the first remap writes the field the old file lacked.
    settings.apply(SettingsMsg::Remap {
        id: ShortcutId::Switch,
        keys: "mod+shift+k".into(),
    });
    settings.save();
    let reloaded = Settings::load(&config);
    assert!(reloaded.shortcuts.is_remapped(ShortcutId::Switch));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_shortcuts_page_remaps_refuses_and_resets_from_the_surface() {
    let mut rt = runtime(1200.0);
    open(&mut rt, Section::Shortcuts);
    let switch = ShortcutId::Switch.id();
    let change = SettingsShortcutChangeKey::new(&switch);
    assert!(
        shown(&rt, change.as_str()),
        "the Quick switch row offers Change"
    );

    // A chord another action owns is refused with its name, and Escape only
    // cancels the capture (the sheet stays open).
    msg(
        &mut rt,
        SettingsMsg::Capture(Some(ShortcutId::SaveSelected)),
    );
    rt.key(KeyEvent {
        key: Key::Command('f'),
        mods: ctrl(Mods::default()),
    });
    settle(&mut rt);
    let why = rt.state.settings.capture_error.clone().unwrap_or_default();
    assert!(why.contains("Find in conversation"), "{why}");
    assert_eq!(rt.state.settings.capture, Some(ShortcutId::SaveSelected));
    // The row's Cancel stops capturing; the sheet stays open. (Escape is Rune's
    // own modal dismissal, so it closes Settings itself.)
    msg(&mut rt, SettingsMsg::Capture(Some(ShortcutId::Switch)));
    tap(&mut rt, change.as_str());
    assert_eq!(rt.state.settings.capture, None);
    assert!(rt.state.settings.open);
    assert!(
        !rt.state
            .settings
            .shortcuts
            .is_remapped(ShortcutId::SaveSelected)
    );

    // Ctrl+Alt+J while capturing becomes the row's chord.
    tap(&mut rt, change.as_str());
    assert_eq!(rt.state.settings.capture, Some(ShortcutId::Switch));
    rt.key(KeyEvent {
        key: Key::Command('j'),
        mods: ctrl(Mods {
            alt: true,
            ..Mods::default()
        }),
    });
    settle(&mut rt);
    assert_eq!(rt.state.settings.capture, None);
    assert_eq!(
        rt.state
            .settings
            .shortcuts
            .summary(ShortcutId::Switch, KeyPlatform::Linux),
        "Ctrl+Alt+J"
    );
    assert!(shown(&rt, SettingsResetShortcutsKey::raw().as_str()));

    // The row's Reset puts it back and the global one disappears with the last remap.
    tap(&mut rt, SettingsShortcutResetKey::new(&switch).as_str());
    assert!(!rt.state.settings.shortcuts.is_remapped(ShortcutId::Switch));
    assert_eq!(
        rt.state
            .settings
            .shortcuts
            .summary(ShortcutId::Switch, KeyPlatform::Linux),
        "Ctrl+K"
    );
    assert!(!shown(&rt, SettingsResetShortcutsKey::raw().as_str()));
}
