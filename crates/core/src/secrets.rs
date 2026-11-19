//! Secret storage behind a platform-neutral [`SecretStore`] trait.
//!
//! * Linux: `org.freedesktop.secrets` (ksecretd/gnome-keyring) with a 0600 file
//!   fallback for environments without a Secret Service. The attribute layout
//!   is load-bearing: existing installs must keep resolving their session
//!   record (`application` + `key` + data-dir `dir`).
//! * macOS: the login Keychain via the `keyring` crate, with the same 0600 file
//!   fallback.
//!
//! Only two things are ever stored: the session record (access token + sqlite
//! passphrase) and nothing else. Recovery codes and email codes are *never*
//! persisted or logged.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tracing::warn;

use crate::config::Config;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
use FileStore as Platform;
/// The data store used by this build.
#[cfg(target_os = "linux")]
use linux::LinuxStore as Platform;
#[cfg(target_os = "macos")]
use macos::MacStore as Platform;

const APP_ATTR: &str = "booplet";
/// Service name used by builds before the Booplet rename. Only the migration
/// reads it (see [`crate::migrate`]).
pub(crate) const LEGACY_APP_ATTR: &str = "beeper-lite";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// Linux `org.freedesktop.secrets`.
    SecretService,
    /// macOS login Keychain.
    Keychain,
    /// 0600 file fallback inside the data dir.
    File,
}

impl std::fmt::Display for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Storage::SecretService => write!(f, "org.freedesktop.secrets"),
            Storage::Keychain => write!(f, "macOS Keychain"),
            Storage::File => write!(f, "file (0600)"),
        }
    }
}

/// Read/write/delete named secrets for one data dir.
///
/// Keys are data-dir scoped by each backend: two stores with different data
/// dirs must never see each other's session record.
#[allow(async_fn_in_trait)]
pub trait SecretStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>>;
    /// Load only from the platform service, never from the file fallback.
    /// The migration uses this to answer "does the new service already hold
    /// an item?", which must not be confused with a fallback file.
    async fn load_service(&self, key: &str) -> Result<Option<Vec<u8>>>;
    /// Save a secret. Returns which backend was used.
    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage>;
    async fn delete(&self, key: &str) -> Result<()>;
}

/// The platform's [`SecretStore`] implementation.
pub struct PlatformStore(Platform);

impl PlatformStore {
    pub fn new(config: &Config) -> Self {
        Self(Platform::new(config))
    }

    /// A store pointed at the pre-rename service and data-dir scope. Only the
    /// migration constructs one, and it is never written to.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn legacy(config: &Config, scope: String) -> Self {
        Self(Platform::legacy(config, scope))
    }
}

impl SecretStore for PlatformStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.0.load(key).await
    }

    async fn load_service(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.0.load_service(key).await
    }

    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
        self.0.save(key, secret).await
    }

    async fn delete(&self, key: &str) -> Result<()> {
        self.0.delete(key).await
    }
}

/// Copy a secret from the pre-rename service to the Booplet one.
///
/// * If the new service already has an item, nothing is read or written.
/// * Otherwise the legacy item (scoped first, then the unscoped form on Linux,
///   then the file fallback) is copied to the new service.
/// * The legacy item is deleted only after a copy that really used the
///   platform service. If the service was unavailable and [`save`] fell back
///   to a 0600 file, the old item is kept.
///
/// [`save`]: SecretStore::save
pub(crate) async fn migrate_secret<N, L>(
    new: &N,
    legacy: &L,
    key: &str,
) -> Result<crate::migrate::SecretMigration>
where
    N: SecretStore,
    L: SecretStore,
{
    use crate::migrate::SecretMigration;

    if new.load_service(key).await?.is_some() {
        return Ok(SecretMigration::AlreadyPresent);
    }
    let Some(secret) = legacy.load(key).await? else {
        return Ok(SecretMigration::NothingToDo);
    };
    // The data-dir migration may already have brought a file fallback to the
    // new location. Never replace a *different* value. If it is the same
    // secret, move it into the new service (the backends drop the stale file)
    // before removing the legacy entry.
    if let Some(existing) = new.load(key).await? {
        if existing != secret {
            warn!(
                "the new secret location already has a different item; \
                 kept it and the pre-rename entry"
            );
            return Ok(SecretMigration::KeptNewLocation);
        }
        let storage = new.save(key, &secret).await?;
        if storage == Storage::File {
            warn!("the platform secret store is unavailable; kept the pre-rename entry");
            return Ok(SecretMigration::CopiedLegacyKept);
        }
        if let Err(e) = legacy.delete(key).await {
            warn!(%e, "could not delete the duplicate pre-rename secret");
        }
        return Ok(SecretMigration::Copied);
    }
    let storage = new.save(key, &secret).await?;
    if storage == Storage::File {
        warn!("the platform secret store is unavailable; kept the pre-rename entry");
        return Ok(SecretMigration::CopiedLegacyKept);
    }
    if let Err(e) = legacy.delete(key).await {
        warn!(%e, "could not delete the pre-rename secret after copying it");
    }
    Ok(SecretMigration::Copied)
}

/// 0600 JSON files in the data dir, used when the platform store is
/// unavailable (and as the whole backend on platforms without one).
struct FileStore {
    dir: PathBuf,
}

impl FileStore {
    fn new(config: &Config) -> Self {
        Self {
            dir: config.data_dir.clone(),
        }
    }

    fn file_path(&self, key: &str) -> PathBuf {
        let safe: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.dir.join(format!("{safe}.json"))
    }

    fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let path = self.file_path(key);
        match std::fs::read(&path) {
            Ok(bytes) => {
                check_file_mode(&path)?;
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    fn save(&self, key: &str, secret: &[u8]) -> Result<()> {
        let path = self.file_path(key);
        let tmp = self.dir.join(format!(".{key}.tmp"));
        write_private(&tmp, secret)?;
        std::fs::rename(&tmp, &path).with_context(|| format!("renaming {}", tmp.display()))?;
        check_file_mode(&path)?;
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        let path = self.file_path(key);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl SecretStore for FileStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
        FileStore::load(self, key)
    }

    async fn load_service(&self, _key: &str) -> Result<Option<Vec<u8>>> {
        // There is no platform service on these targets.
        Ok(None)
    }

    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
        FileStore::save(self, key, secret)?;
        Ok(Storage::File)
    }

    async fn delete(&self, key: &str) -> Result<()> {
        FileStore::delete(self, key)
    }
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(unix)]
fn check_file_mode(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        warn!(
            path = %path.display(),
            mode = format!("{mode:o}"),
            "secret file is readable by group/others; tightening to 0600"
        );
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(path, perms)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_file_mode(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// In-memory [`SecretStore`]. Nothing here talks to the real Secret
    /// Service or Keychain.
    #[derive(Default)]
    struct FakeStore {
        service: Mutex<HashMap<String, Vec<u8>>>,
        file: Mutex<HashMap<String, Vec<u8>>>,
        /// `false` makes `save` fall back to the file map, like an unavailable
        /// platform service.
        service_available: bool,
    }

    impl FakeStore {
        fn with_service() -> Self {
            Self {
                service_available: true,
                ..Self::default()
            }
        }

        fn put_service(&self, key: &str, value: &[u8]) {
            self.service
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.to_vec());
        }

        fn put_file(&self, key: &str, value: &[u8]) {
            self.file
                .lock()
                .unwrap()
                .insert(key.to_owned(), value.to_vec());
        }

        fn service_value(&self, key: &str) -> Option<Vec<u8>> {
            self.service.lock().unwrap().get(key).cloned()
        }

        fn file_value(&self, key: &str) -> Option<Vec<u8>> {
            self.file.lock().unwrap().get(key).cloned()
        }
    }

    impl SecretStore for FakeStore {
        async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
            Ok(self.service_value(key).or_else(|| self.file_value(key)))
        }

        async fn load_service(&self, key: &str) -> Result<Option<Vec<u8>>> {
            Ok(self.service_value(key))
        }

        async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
            if self.service_available {
                self.put_service(key, secret);
                // The platform backends drop a stale file fallback.
                self.file.lock().unwrap().remove(key);
                Ok(Storage::SecretService)
            } else {
                self.put_file(key, secret);
                Ok(Storage::File)
            }
        }

        async fn delete(&self, key: &str) -> Result<()> {
            self.service.lock().unwrap().remove(key);
            self.file.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[tokio::test]
    async fn copies_then_deletes_the_legacy_secret() {
        let new = FakeStore::with_service();
        let legacy = FakeStore::with_service();
        legacy.put_service("session", b"old-secret");

        let result = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(result, crate::migrate::SecretMigration::Copied);
        assert_eq!(
            new.service_value("session").as_deref(),
            Some(&b"old-secret"[..])
        );
        assert_eq!(legacy.service_value("session"), None);
    }

    #[tokio::test]
    async fn migration_is_idempotent() {
        let new = FakeStore::with_service();
        let legacy = FakeStore::with_service();
        legacy.put_service("session", b"old-secret");

        migrate_secret(&new, &legacy, "session").await.unwrap();
        let again = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(again, crate::migrate::SecretMigration::AlreadyPresent);
        assert_eq!(
            new.service_value("session").as_deref(),
            Some(&b"old-secret"[..])
        );
    }

    #[tokio::test]
    async fn never_overwrites_a_secret_at_the_new_location() {
        let new = FakeStore::with_service();
        let legacy = FakeStore::with_service();
        new.put_service("session", b"new-secret");
        legacy.put_service("session", b"old-secret");

        let result = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(result, crate::migrate::SecretMigration::AlreadyPresent);
        assert_eq!(
            new.service_value("session").as_deref(),
            Some(&b"new-secret"[..])
        );
        assert_eq!(
            legacy.service_value("session").as_deref(),
            Some(&b"old-secret"[..])
        );
    }

    #[tokio::test]
    async fn keeps_a_different_file_fallback_at_the_new_location() {
        let new = FakeStore::with_service();
        let legacy = FakeStore::with_service();
        new.put_file("session", b"new-file");
        legacy.put_service("session", b"old-secret");

        let result = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(result, crate::migrate::SecretMigration::KeptNewLocation);
        assert_eq!(new.file_value("session").as_deref(), Some(&b"new-file"[..]));
        assert_eq!(new.service_value("session"), None);
        assert_eq!(
            legacy.service_value("session").as_deref(),
            Some(&b"old-secret"[..])
        );
    }

    #[tokio::test]
    async fn deletes_a_duplicate_when_the_file_already_holds_the_same_secret() {
        let new = FakeStore::with_service();
        let legacy = FakeStore::with_service();
        new.put_file("session", b"same");
        legacy.put_service("session", b"same");

        let result = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(result, crate::migrate::SecretMigration::Copied);
        assert_eq!(new.file_value("session"), None);
        assert_eq!(new.service_value("session").as_deref(), Some(&b"same"[..]));
        assert_eq!(legacy.service_value("session"), None);
    }

    #[tokio::test]
    async fn keeps_the_legacy_entry_when_only_the_file_fallback_works() {
        let new = FakeStore::default();
        let legacy = FakeStore::with_service();
        legacy.put_service("session", b"old-secret");

        let result = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(result, crate::migrate::SecretMigration::CopiedLegacyKept);
        assert_eq!(
            new.file_value("session").as_deref(),
            Some(&b"old-secret"[..])
        );
        assert_eq!(
            legacy.service_value("session").as_deref(),
            Some(&b"old-secret"[..])
        );
    }

    #[tokio::test]
    async fn nothing_to_migrate_is_a_no_op() {
        let new = FakeStore::with_service();
        let legacy = FakeStore::with_service();

        let result = migrate_secret(&new, &legacy, "session").await.unwrap();
        assert_eq!(result, crate::migrate::SecretMigration::NothingToDo);
        assert_eq!(new.service_value("session"), None);
    }
}
