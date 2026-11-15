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

const APP_ATTR: &str = "beeper-lite";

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
}

impl SecretStore for PlatformStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.0.load(key).await
    }

    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
        self.0.save(key, secret).await
    }

    async fn delete(&self, key: &str) -> Result<()> {
        self.0.delete(key).await
    }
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
