//! One-time migration from the pre-rename `beeper-lite` locations.
//!
//! The Booplet rename changed two pieces of stored state:
//!
//! * the data and cache directories (`~/.local/share/beeper-lite` →
//!   `~/.local/share/booplet`, and the platform equivalents), and
//! * the Secret Service application name / Keychain service name, which also
//!   carries the data-dir scope as an attribute/account suffix.
//!
//! Migration is conservative and idempotent:
//!
//! * never overwrite an existing Booplet directory or secret;
//! * directories move with `rename` (cheap, atomic within a filesystem); if
//!   that fails the tree is copied and the legacy directory is left in place;
//! * a secret is copied to the new service first and only then deleted from the
//!   old one — and only when the copy really landed in the platform service,
//!   not in the file fallback.
//!
//! Only the normal store is migrated. An explicit `BOOPLET_DATA_DIR` names a
//! store the user controls, and there is no rule that maps it to a legacy path.
//! Nothing here touches the network or the live account.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use tracing::{info, warn};

use crate::config::{self, Config, LEGACY_APP_DIR_NAME};
use crate::session::SESSION_KEY;

/// What happened to one legacy directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirMigration {
    /// No legacy directory exists.
    NothingToDo,
    /// The new directory already exists; nothing was touched.
    AlreadyPresent,
    /// `rename` moved the directory.
    Renamed,
    /// `rename` failed and the tree was copied; the legacy copy is untouched.
    Copied,
}

/// What happened to the legacy secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretMigration {
    /// No legacy item exists.
    NothingToDo,
    /// The new service already holds an item; the legacy one is untouched.
    AlreadyPresent,
    /// The new location already holds a *different* item (usually the file
    /// fallback moved with the data dir). Nothing was overwritten; the legacy
    /// entry is left in place.
    KeptNewLocation,
    /// Copied to the new service and deleted from the old one.
    Copied,
    /// Copied to the file fallback because the platform service was
    /// unavailable. The legacy item is kept as a safety net.
    CopiedLegacyKept,
}

/// The scope the legacy builds stored the session under. It must be captured
/// *before* the data directory is moved: the scope is the canonical path, and
/// canonicalisation resolves differently once the directory has a new name.
static LEGACY_SCOPE: OnceLock<String> = OnceLock::new();

fn legacy_dirs() -> Option<directories::ProjectDirs> {
    config::project_dirs_for(LEGACY_APP_DIR_NAME)
}

fn legacy_data_dir() -> Option<PathBuf> {
    legacy_dirs().map(|d| d.data_dir().to_path_buf())
}

fn legacy_cache_dir() -> Option<PathBuf> {
    legacy_dirs().map(|d| d.cache_dir().to_path_buf())
}

/// The legacy data-dir scope, as a Secret Service attribute / Keychain account
/// suffix. Falls back to the literal path when no directory was moved in this
/// process (the old path may already be gone).
fn legacy_scope() -> String {
    LEGACY_SCOPE
        .get_or_init(|| {
            legacy_data_dir()
                .map(|path| config::scope_of(&path))
                .unwrap_or_default()
        })
        .clone()
}

/// Adopt the pre-rename data/cache directories and the stored session secret.
///
/// This is the only entry point a real startup uses. The binaries call it once
/// from `main` — before the window, the backend or any `ui-settings.json` /
/// `ui-state.json` read — and only when the run is not headless tooling.
/// `Config::from_env`, `session::load`, tests and tooling never call it, so
/// resolving paths stays a pure read.
///
/// Idempotent and best-effort: a failure is logged and the app still starts
/// (it surfaces as "not logged in", never as a startup failure).
pub async fn run(config: &Config) {
    data_dirs(config);
    secrets(config).await;
}

/// [`run`] from a synchronous `main` (the GTK and Rune binaries).
///
/// The platform secret stores are async, so this builds a current-thread
/// runtime. Migration finishes before any window or backend exists, and must
/// not be called from inside another runtime.
pub fn run_blocking(config: &Config) {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(run(config)),
        Err(e) => warn!(%e, "could not build the migration runtime"),
    }
}

/// Move the pre-rename data and cache directories, if this is the normal store.
///
/// This is a step of [`run`], never a side effect of resolving paths. Every
/// step is a cheap existence check after the first run. Failures are logged and
/// never stop the application from starting.
pub fn data_dirs(config: &Config) {
    if !config.is_default_data_dir() {
        return;
    }
    let Some(old_data) = legacy_data_dir() else {
        return;
    };
    // Capture the old canonical path while it still exists.
    let _ = LEGACY_SCOPE.set(config::scope_of(&old_data));

    match migrate_dir(&old_data, &config.data_dir) {
        Ok(DirMigration::Renamed) => info!(
            from = %old_data.display(),
            to = %config.data_dir.display(),
            "moved the pre-rename data directory"
        ),
        Ok(DirMigration::Copied) => info!(
            from = %old_data.display(),
            to = %config.data_dir.display(),
            "copied the pre-rename data directory; the old copy is untouched"
        ),
        Ok(_) => {}
        Err(e) => warn!(
            from = %old_data.display(),
            to = %config.data_dir.display(),
            %e,
            "could not migrate the pre-rename data directory"
        ),
    }

    let (Some(old_cache), Some(new_cache)) = (legacy_cache_dir(), Config::default_cache_dir())
    else {
        return;
    };
    match migrate_dir(&old_cache, &new_cache) {
        Ok(DirMigration::Renamed) | Ok(DirMigration::Copied) => info!(
            from = %old_cache.display(),
            to = %new_cache.display(),
            "migrated the pre-rename cache directory"
        ),
        Ok(_) => {}
        Err(e) => warn!(
            from = %old_cache.display(),
            to = %new_cache.display(),
            %e,
            "could not migrate the pre-rename cache directory"
        ),
    }
}

/// Move one directory without ever overwriting a destination.
///
/// `rename` is a parameter so the copy fallback is testable: a temporary
/// directory cannot be made cross-device on demand.
fn migrate_dir_with(
    old: &Path,
    new: &Path,
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<DirMigration> {
    if new.exists() {
        return Ok(DirMigration::AlreadyPresent);
    }
    if !old.exists() {
        return Ok(DirMigration::NothingToDo);
    }
    if let Some(parent) = new.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    match rename(old, new) {
        Ok(()) => Ok(DirMigration::Renamed),
        Err(e) => {
            warn!(
                from = %old.display(),
                to = %new.display(),
                %e,
                "rename failed; copying the pre-rename directory instead"
            );
            copy_dir(old, new)?;
            Ok(DirMigration::Copied)
        }
    }
}

/// [`migrate_dir_with`] using the real filesystem rename.
pub fn migrate_dir(old: &Path, new: &Path) -> Result<DirMigration> {
    migrate_dir_with(old, new, &|from, to| std::fs::rename(from, to))
}

/// Recursively copy a tree, skipping anything that already exists at the
/// destination. Used only when `rename` fails; the source is not deleted.
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    set_private_dir(to);
    for entry in std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry.with_context(|| format!("reading {}", from.display()))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let metadata = entry
            .metadata()
            .with_context(|| format!("inspecting {}", source.display()))?;
        if metadata.is_dir() {
            copy_dir(&source, &target)?;
        } else if !target.exists() {
            std::fs::copy(&source, &target)
                .with_context(|| format!("copying {} to {}", source.display(), target.display()))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_dir(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut perms = metadata.permissions();
        perms.set_mode(0o700);
        let _ = std::fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn set_private_dir(_path: &Path) {}

/// Copy the stored session from the old service to the new one.
///
/// A step of [`run`], at real startup, before the first read of the session.
/// Best-effort: an error is logged and the caller continues, which surfaces as
/// "not logged in" rather than a startup failure.
pub async fn secrets(config: &Config) {
    if !config.is_default_data_dir() {
        return;
    }
    match migrate_secret_inner(config).await {
        Ok(SecretMigration::Copied) => info!("copied the pre-rename session secret"),
        Ok(SecretMigration::CopiedLegacyKept) => {
            warn!("copied the pre-rename session secret to the file fallback; kept the old item")
        }
        Ok(SecretMigration::KeptNewLocation) => warn!(
            "the Booplet secret store already has a different session secret; \
             kept it and the pre-rename item"
        ),
        Ok(_) => {}
        Err(e) => warn!(%e, "could not migrate the pre-rename session secret"),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn migrate_secret_inner(config: &Config) -> Result<SecretMigration> {
    use crate::secrets::{PlatformStore, migrate_secret};

    let new = PlatformStore::new(config);
    let legacy = PlatformStore::legacy(config, legacy_scope());
    migrate_secret(&new, &legacy, SESSION_KEY).await
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn migrate_secret_inner(_config: &Config) -> Result<SecretMigration> {
    // No platform service: the secret is a file inside the data directory,
    // which the directory migration already moved.
    Ok(SecretMigration::NothingToDo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "booplet-migrate-{tag}-{}-{unique}",
            std::process::id()
        ))
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn renames_the_legacy_directory() {
        let root = temp_dir("rename");
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(old.join("nested")).unwrap();
        write(&old.join("session.json"), b"session");
        write(&old.join("nested/data"), b"data");

        assert_eq!(migrate_dir(&old, &new).unwrap(), DirMigration::Renamed);
        assert!(!old.exists());
        assert_eq!(std::fs::read(new.join("session.json")).unwrap(), b"session");
        assert_eq!(std::fs::read(new.join("nested/data")).unwrap(), b"data");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn never_overwrites_an_existing_new_directory() {
        let root = temp_dir("present");
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        write(&old.join("session.json"), b"old");
        write(&new.join("session.json"), b"new");

        assert_eq!(
            migrate_dir(&old, &new).unwrap(),
            DirMigration::AlreadyPresent
        );
        assert_eq!(std::fs::read(new.join("session.json")).unwrap(), b"new");
        assert_eq!(std::fs::read(old.join("session.json")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_legacy_directory_is_a_no_op() {
        let root = temp_dir("missing");
        let old = root.join("old");
        let new = root.join("new");
        assert_eq!(migrate_dir(&old, &new).unwrap(), DirMigration::NothingToDo);
        assert!(!new.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_when_rename_fails_and_keeps_the_source() {
        let root = temp_dir("copy");
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(old.join("nested")).unwrap();
        write(&old.join("session.json"), b"session");
        write(&old.join("nested/data"), b"data");

        let result = migrate_dir_with(&old, &new, &|_, _| {
            Err(std::io::Error::other("simulated cross-device rename"))
        })
        .unwrap();
        assert_eq!(result, DirMigration::Copied);
        assert_eq!(std::fs::read(new.join("session.json")).unwrap(), b"session");
        assert_eq!(std::fs::read(new.join("nested/data")).unwrap(), b"data");
        // The fallback never deletes the user's original tree.
        assert_eq!(std::fs::read(old.join("session.json")).unwrap(), b"session");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_copy_fallback_does_not_overwrite_files() {
        let root = temp_dir("copy-existing");
        let old = root.join("old");
        let new = root.join("new");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        write(&old.join("same"), b"old");
        write(&old.join("only-old"), b"old");
        write(&new.join("same"), b"new");

        copy_dir(&old, &new).unwrap();
        assert_eq!(std::fs::read(new.join("same")).unwrap(), b"new");
        assert_eq!(std::fs::read(new.join("only-old")).unwrap(), b"old");
        let _ = std::fs::remove_dir_all(&root);
    }
}
