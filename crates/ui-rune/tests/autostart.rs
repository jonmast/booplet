#![cfg(not(feature = "live"))]

//! "Start on login" (booplet-dj1): the settings toggle writes and removes the
//! XDG autostart entry, and the preference round-trips through the store.
//!
//! Every write goes into a throwaway directory: [`AppState::fixture`] has a
//! memory-only settings store and no autostart directory, and the test sets both
//! to its own temp tree. Nothing here touches the developer's `~/.config`; the
//! entry content and the XDG path rules are unit-tested in `src/autostart.rs`.

use std::path::{Path, PathBuf};

use booplet_rune::app::{AppMsg, AppState};
use booplet_rune::settings::{Pref, STORE_VERSION, Settings, SettingsMsg};
use rune::Tx;

fn temp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "booplet-autostart-it-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

/// A fixture app whose settings store and autostart directory are the test's.
fn state_in(dir: &Path) -> AppState {
    std::fs::create_dir_all(dir).expect("temp dir");
    let mut state = AppState::fixture();
    state.settings.attach_store(dir.join("ui-settings.json"));
    state.autostart_dir = Some(dir.join("autostart"));
    state
}

fn toggle(state: &mut AppState) {
    state.update(
        AppMsg::Settings(SettingsMsg::Pref(Pref::StartOnLogin)),
        &mut Tx::default(),
    );
}

fn entry(dir: &Path) -> PathBuf {
    dir.join("autostart").join("booplet.desktop")
}

#[test]
fn the_toggle_writes_and_removes_the_autostart_entry() {
    let dir = temp_dir("toggle");
    let mut state = state_in(&dir);
    assert!(
        !state.settings.notifications.start_on_login,
        "off by default"
    );

    toggle(&mut state);
    assert!(state.settings.notifications.start_on_login);
    let path = entry(&dir);
    let text = std::fs::read_to_string(&path).expect("the entry was written");
    assert!(text.starts_with("[Desktop Entry]\n"), "{text}");
    assert!(text.contains("Type=Application\n"), "{text}");
    assert!(
        text.contains(" --hidden\n"),
        "the entry asks for a tray start: {text}"
    );
    assert!(
        text.contains("X-Booplet-Managed=true\n"),
        "the entry says Booplet owns it: {text}"
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.text.contains("start when you log in")),
        "the switch explains itself: {:?}",
        state.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
    );

    // The preference is persisted, so the next launch shows the switch on.
    let reloaded = Settings::load_from(&dir.join("ui-settings.json"));
    assert!(reloaded.notifications.start_on_login);

    toggle(&mut state);
    assert!(!state.settings.notifications.start_on_login);
    assert!(!path.exists(), "turning the switch off removes the entry");
    let reloaded = Settings::load_from(&dir.join("ui-settings.json"));
    assert!(!reloaded.notifications.start_on_login);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_user_written_entry_is_left_in_place_and_says_so() {
    let dir = temp_dir("user");
    std::fs::create_dir_all(dir.join("autostart")).expect("autostart dir");
    let user = "[Desktop Entry]\nType=Application\nName=Booplet (mine)\n\
                Exec=booplet --some-other-flag\n";
    let path = entry(&dir);
    std::fs::write(&path, user).expect("the user's entry");

    let mut state = state_in(&dir);
    toggle(&mut state);
    assert!(state.settings.notifications.start_on_login);
    assert_eq!(
        std::fs::read_to_string(&path).expect("still there"),
        user,
        "a file without our marker is never overwritten"
    );
    assert!(
        state
            .toasts
            .iter()
            .any(|t| t.text.contains("written by another tool")),
        "the refusal is explained"
    );

    toggle(&mut state);
    assert!(
        path.exists(),
        "turning the switch off never deletes the user's entry"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("still there"), user);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_store_without_the_field_starts_off_and_needs_no_migration() {
    let dir = temp_dir("old-store");
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("ui-settings.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"version":{},"appearance":"system","accent":"blue","density":"comfortable",
            "notifications":{{"enabled":true,"preview":true,"sound":false,
                "mentions_only":false,"close_to_tray":true}},
            "accounts":{{}},"recent":[]}}"#,
            STORE_VERSION
        ),
    )
    .expect("write the previous store");

    let settings = Settings::load_from(&path);
    assert!(!settings.notifications.start_on_login);
    assert!(
        settings.notifications.close_to_tray,
        "the old field survives"
    );
    assert_eq!(settings.notice, None, "still the current schema");
    std::fs::remove_dir_all(&dir).ok();
}
