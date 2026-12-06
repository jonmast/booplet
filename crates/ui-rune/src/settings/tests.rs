//! The settings store's unit tests (booplet-8zm).

use super::*;

#[cfg(test)]
mod settings_tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "booplet-settings-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn automatic_update_checks_default_on_and_persist_off() {
        let dir = temp_dir("updates");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        // A file from before the switch existed checks automatically.
        std::fs::write(
            &path,
            r#"{"version":4,"appearance":"system","accent":"blue",
                "density":"comfortable","accounts":{},"recent":[]}"#,
        )
        .unwrap();
        assert!(Settings::load_from(&path).updates.auto_check);

        let mut settings = Settings::load_from(&path);
        assert_eq!(
            settings.apply(SettingsMsg::Pref(Pref::AutoUpdate)),
            Effect::None
        );
        assert!(!settings.pref(Pref::AutoUpdate));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(value["updates"]["auto_check"], serde_json::json!(false));
        assert!(
            !Settings::load_from(&path).updates.auto_check,
            "off survives a restart"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_receipts_default_on_and_only_off_when_written_off() {
        // A store from before the field existed means "receipts on": the default
        // must never silently turn a privacy preference on or off.
        let dir = temp_dir("receipts");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":3,"appearance":"system","accent":"blue",
                "density":"comfortable",
                "notifications":{"enabled":true,"preview":true,"sound":true,
                    "mentions_only":false,"close_to_tray":false},
                "accounts":{},"recent":[]}"#,
        )
        .unwrap();
        let settings = Settings::load_from(&path);
        assert!(
            settings.privacy.read_receipts,
            "an older file keeps receipts on"
        );

        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.privacy.read_receipts = false;
        settings.save();
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(value["privacy"]["read_receipts"], serde_json::json!(false));
        let reloaded = Settings::load_from(&path);
        assert!(
            !reloaded.privacy.read_receipts,
            "off survives a restart: a privacy choice cannot turn itself back on"
        );
        // A file whose privacy object exists but omits the key is still on.
        std::fs::write(
            &path,
            r#"{"version":3,"appearance":"system","accent":"blue",
                "density":"comfortable","notifications":{},"privacy":{},
                "accounts":{},"recent":[]}"#,
        )
        .unwrap();
        assert!(Settings::load_from(&path).privacy.read_receipts);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appearance_round_trips_through_its_id() {
        for appearance in Appearance::ALL {
            assert_eq!(Appearance::parse(appearance.id()), Some(appearance));
        }
        assert_eq!(Appearance::parse("sepia"), None);
        assert!(Appearance::Dark.dark(false));
        assert!(!Appearance::Light.dark(true));
        assert!(Appearance::System.dark(true));
    }

    #[test]
    fn accents_are_named_not_numbered() {
        for slot in 0..ACCENTS {
            assert_eq!(accent_slot(accent_name(slot)), Some(slot));
        }
        assert_eq!(accent_slot("chartreuse"), None);
        assert_eq!(accent_name(ACCENTS + 1), "purple");
    }

    #[test]
    fn a_saved_file_keeps_only_a_window_frame() {
        let dir = temp_dir("keys");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.appearance = Appearance::Dark;
        settings.accent = 3;
        settings.save();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let mut keys: Vec<&str> = value
            .as_object()
            .map(|object| object.keys().map(String::as_str).collect())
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
            "the schema keeps a window frame and no layout/mode field"
        );
        assert_eq!(value["window"]["width"], serde_json::json!(1340.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_switcher_history_round_trips_and_is_versioned() {
        let dir = temp_dir("recent");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.remember_recent(&["a".into(), "b".into(), "a".into(), String::new()]);
        assert_eq!(settings.recent, ["a", "b"], "deduped, order kept");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        assert_eq!(value["version"], STORE_VERSION);
        assert_eq!(value["recent"][0], "a");
        assert_eq!(value["recent"][1], "b");

        let restarted = Settings::load_from(&path);
        assert_eq!(restarted.recent, ["a", "b"], "survives a restart");
        assert_eq!(restarted.notice, None, "a current file is not a migration");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_migrates_to_v3_and_keeps_its_preferences() {
        let dir = temp_dir("v2");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":2,"appearance":"dark","accent":"purple","density":"compact",
                "notifications":{"enabled":false,"preview":false,"sound":true,"mentions_only":true},
                "accounts":{}}"#,
        )
        .unwrap();

        let settings = Settings::load_from(&path);
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.accent_name(), "purple");
        assert_eq!(settings.density, Density::Compact);
        assert!(!settings.notifications.enabled);
        assert!(settings.notifications.sound);
        assert!(settings.recent.is_empty(), "a v2 file had no history");
        assert_eq!(settings.notice, Some(Notice::Migrated { from: 2 }));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(
            value["version"], STORE_VERSION,
            "rewritten at the new schema"
        );
        assert_eq!(value["recent"], serde_json::json!([]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_v1_file_still_migrates_straight_to_the_current_schema() {
        let dir = temp_dir("migrate");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"theme":"dark","accent":2,"density":"cozy",
                "width":1180,"height":760,"sidebar_width":340,"compact":true,
                "notifications":false}"#,
        )
        .unwrap();

        let settings = Settings::load_from(&path);
        assert_eq!(settings.appearance, Appearance::Dark);
        assert_eq!(settings.accent, 2);
        assert_eq!(settings.density, Density::Comfortable);
        assert!(!settings.notifications.enabled);
        assert_eq!(settings.notice, Some(Notice::Migrated { from: 1 }));

        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        assert_eq!(value["version"], STORE_VERSION);
        for dropped in ["width", "height", "sidebar_width", "compact"] {
            assert!(
                value.get(dropped).is_none(),
                "{dropped} must not survive the migration"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_falls_back_to_defaults_and_is_kept() {
        let dir = temp_dir("corrupt");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{not json at all").unwrap();

        let settings = Settings::load_from(&path);
        assert_eq!(settings.notice, Some(Notice::Reset));
        assert_eq!(settings.appearance, Appearance::System);
        assert!(path.with_extension("json.corrupt").exists());
        // The next mutation writes a valid file over the (moved) original.
        let reparsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(reparsed["version"], STORE_VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_store_is_never_overwritten() {
        let dir = temp_dir("newer");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        let original = r#"{"version":9,"appearance":"dark"}"#;
        std::fs::write(&path, original).unwrap();

        let mut settings = Settings::load_from(&path);
        assert_eq!(settings.notice, Some(Notice::Newer { version: 9 }));
        settings.appearance = Appearance::Light;
        settings.save();
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tooling_runs_are_recognised() {
        assert!(tooling_args(["--snap".to_string(), "out.png".to_string()]));
        assert!(tooling_args(["--scene=settings".to_string()]));
        assert!(!tooling_args(["--verbose".to_string()]));
        assert!(!tooling_args(Vec::new()));
    }

    #[test]
    fn the_window_frame_round_trips_through_a_restart() {
        let dir = temp_dir("frame");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        let frame = WindowFrame {
            width: 1500.0,
            height: 1000.0,
            position: Some((120, 60)),
            maximized: true,
        };
        settings.set_window_frame(frame);
        assert_eq!(Settings::load_from(&path).window, frame);
        // The launch read (before Rune builds the window) agrees.
        let config = Config {
            data_dir: dir.clone(),
            domain: booplet_core::config::DEFAULT_DOMAIN.to_owned(),
        };
        assert_eq!(Settings::launch_frame(&config), frame);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_hand_edited_frame_is_bounded_and_a_missing_one_is_the_default() {
        let dir = temp_dir("frame-bounds");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":4,"appearance":"system","accent":"blue",
                "density":"comfortable",
                "notifications":{"enabled":true,"preview":true,"sound":true,
                    "mentions_only":false,"close_to_tray":false},
                "accounts":{},"recent":[],
                "window":{"width":999999.0,"height":-20.0,
                    "x":99999999,"y":-99999999,"maximized":true}}"#,
        )
        .unwrap();
        let frame = Settings::load_from(&path).window;
        assert_eq!(frame.width, MAX_WINDOW);
        assert_eq!(frame.height, MIN_WINDOW.1);
        assert_eq!(
            frame.position,
            Some((MAX_POSITION, -MAX_POSITION)),
            "a position is bounded, never dropped by an absurd value"
        );
        assert!(frame.maximized);

        // A file from before the frame existed opens at the default.
        std::fs::write(
            &path,
            r#"{"version":3,"appearance":"system","accent":"blue",
                "density":"comfortable",
                "notifications":{"enabled":true,"preview":true,"sound":true,
                    "mentions_only":false,"close_to_tray":false},
                "accounts":{},"recent":[]}"#,
        )
        .unwrap();
        let legacy = Settings::load_from(&path);
        assert_eq!(legacy.window, WindowFrame::DEFAULT);
        assert_eq!(legacy.notice, Some(Notice::Migrated { from: 3 }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_frame_from_a_newer_build_is_not_trusted_at_launch() {
        let dir = temp_dir("frame-newer");
        let path = dir.join(STORE_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"version":999,"window":{"width":800.0,"height":600.0,
                "x":0,"y":0,"maximized":true}}"#,
        )
        .unwrap();
        let config = Config {
            data_dir: dir.clone(),
            domain: booplet_core::config::DEFAULT_DOMAIN.to_owned(),
        };
        assert_eq!(Settings::launch_frame(&config), WindowFrame::DEFAULT);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_frame_with_no_position_omits_the_position() {
        let dir = temp_dir("frame-none");
        let path = dir.join(STORE_FILE);
        let mut settings = Settings::memory();
        settings.attach_store(&path);
        settings.set_window_frame(WindowFrame {
            position: None,
            ..WindowFrame::DEFAULT
        });
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
                .unwrap_or_default();
        assert_eq!(value["window"]["x"], serde_json::Value::Null);
        assert_eq!(value["window"]["y"], serde_json::Value::Null);
        assert_eq!(Settings::load_from(&path).window.position, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_offscreen_mode_is_a_tooling_run() {
        // A golden must never read the developer's data. Keep this list in step
        // with Rune's headless modes: a new flag that renders offscreen but is
        // missing here would open the real settings store and `ui-state.json`.
        for flag in [
            "--snap",
            "--strip",
            "--trace",
            "--script",
            "--scene",
            "--playground",
            "--tree",
            "--html",
            "--video",
            "--frames",
            "--out",
            "--desktop",
            "--list-scenes",
            "--list-windows",
            "--first-pixels",
            "--cpu-boot",
        ] {
            assert!(
                tooling_args([flag.to_string()]),
                "{flag} must be recognised as tooling"
            );
            assert!(
                tooling_args([format!("{flag}=value")]),
                "{flag}=value must be recognised as tooling"
            );
        }
    }
}
