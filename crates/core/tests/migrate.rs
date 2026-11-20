//! Regression: resolving paths must not migrate, and migration is explicit.
//!
//! The rename's first cut called `migrate::data_dirs` from `Config::from_env`.
//! A unit test that happened to construct a binary `AppState` (which asks for
//! `ui-state.json`) then moved the developer's real
//! `~/.local/share/beeper-lite` to `~/.local/share/booplet`. This test keeps a
//! temp HOME/XDG layout with a legacy dir and proves `from_env` leaves it
//! exactly where it is.
//!
//! The environment is process-global and `booplet-core` forbids `unsafe`, so
//! the checks run in a child copy of this test binary with a sandboxed
//! environment (`Command::env`); the parent only inspects the filesystem.

#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use booplet_core::{Config, migrate};

const TEST_NAME: &str = "from_env_is_pure_and_migration_is_an_explicit_startup_step";
const CHILD_MARKER: &str = "BOOPLET_MIGRATE_ENV_CHILD";

fn temp_root() -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "booplet-migrate-env-{}-{unique}",
        std::process::id()
    ))
}

fn write(path: &Path, body: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
}

/// The sandboxed half: `HOME`/`XDG_*` already point at a throwaway tree that
/// holds a pre-rename data and cache dir.
fn child_checks(root: &Path) {
    let old_data = root.join("data/beeper-lite");
    let old_cache = root.join("cache/beeper-lite");
    let new_data = root.join("data/booplet");
    let new_cache = root.join("cache/booplet");

    // Resolving paths is a pure read: the legacy tree is untouched and the
    // Booplet tree has not been created.
    let config = Config::from_env().expect("temp XDG paths");
    assert_eq!(config.data_dir, new_data);
    assert!(!new_data.exists(), "from_env must not create the data dir");
    assert!(
        !new_cache.exists(),
        "from_env must not create the cache dir"
    );
    assert_eq!(
        std::fs::read(old_data.join("ui-state.json")).unwrap(),
        b"legacy chat",
        "from_env must not move the legacy data dir"
    );
    assert!(old_cache.join("staged.bin").exists());

    // The explicit startup step adopts both trees.
    migrate::data_dirs(&config);
    assert!(!old_data.exists(), "the legacy data dir was moved");
    assert!(!old_cache.exists(), "the legacy cache dir was moved");
    assert_eq!(
        std::fs::read(new_data.join("ui-state.json")).unwrap(),
        b"legacy chat"
    );
    assert_eq!(
        std::fs::read(new_data.join("nested/session.json")).unwrap(),
        b"legacy session"
    );
    assert_eq!(
        std::fs::read(new_cache.join("staged.bin")).unwrap(),
        b"legacy cache"
    );

    // Idempotent: a second startup is a cheap existence check.
    migrate::data_dirs(&config);
    assert!(new_data.exists());
}

#[test]
fn from_env_is_pure_and_migration_is_an_explicit_startup_step() {
    // Child: the parent set the sandbox environment and the marker.
    if let Some(root) = std::env::var_os(CHILD_MARKER) {
        child_checks(Path::new(&root));
        return;
    }

    let root = temp_root();
    let home = root.join("home");
    for dir in [
        root.join("data"),
        root.join("cache"),
        root.join("config"),
        home.clone(),
    ] {
        std::fs::create_dir_all(dir).unwrap();
    }
    write(&root.join("data/beeper-lite/ui-state.json"), b"legacy chat");
    write(
        &root.join("data/beeper-lite/nested/session.json"),
        b"legacy session",
    );
    write(&root.join("cache/beeper-lite/staged.bin"), b"legacy cache");

    let status = Command::new(std::env::current_exe().expect("test executable"))
        .arg("--exact")
        .arg(TEST_NAME)
        .arg("--nocapture")
        .arg("--test-threads=1")
        .env(CHILD_MARKER, &root)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("BOOPLET_DATA_DIR")
        .env_remove("BOOPLET_DOMAIN")
        .status()
        .expect("running the sandboxed child");
    assert!(status.success(), "the sandboxed child failed");

    // The child's explicit `data_dirs` call is the only thing that moved them.
    assert!(!root.join("data/beeper-lite").exists());
    assert!(!root.join("cache/beeper-lite").exists());
    assert_eq!(
        std::fs::read(root.join("data/booplet/ui-state.json")).unwrap(),
        b"legacy chat"
    );
    assert_eq!(
        std::fs::read(root.join("data/booplet/nested/session.json")).unwrap(),
        b"legacy session"
    );
    assert!(root.join("cache/booplet/staged.bin").exists());

    let _ = std::fs::remove_dir_all(&root);
}
