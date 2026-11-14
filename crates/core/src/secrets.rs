//! Secret storage: org.freedesktop.secrets (ksecretd/gnome-keyring) with a
//! 0600 file fallback for environments without a Secret Service.
//!
//! Only two things are ever stored: the session record (access token + sqlite
//! passphrase) and nothing else. Recovery codes and email codes are *never*
//! persisted or logged.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use secret_service::{EncryptionType, SecretService};
use tracing::{debug, warn};

use crate::config::Config;

const SERVICE_TIMEOUT: Duration = Duration::from_secs(4);
const APP_ATTR: &str = "beeper-lite";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    SecretService,
    File,
}

impl std::fmt::Display for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Storage::SecretService => write!(f, "org.freedesktop.secrets"),
            Storage::File => write!(f, "file (0600)"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SecretStore {
    dir: PathBuf,
    /// Data-dir scope for Secret Service attributes. Two stores with different
    /// data dirs must never see each other's session record.
    scope: String,
    /// A pre-scoping record exists only for the default data dir; nothing else
    /// may adopt (or delete) it.
    allow_legacy: bool,
}

impl SecretStore {
    pub fn new(config: &Config) -> Self {
        Self {
            dir: config.data_dir.clone(),
            scope: config.data_dir_scope(),
            allow_legacy: config.is_default_data_dir(),
        }
    }

    /// Load a secret by key. Tries the data-dir-scoped Secret Service item
    /// first, then (only for the normal store) the legacy unscoped item, then
    /// the file fallback.
    pub async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match self.load_service(key, true).await {
            Ok(Some(secret)) => return Ok(Some(secret)),
            Ok(None) => {}
            Err(e) => debug!(%e, "Secret Service unavailable; trying file fallback"),
        }

        // Adopt a record written before the scope attribute existed. This is
        // only allowed for the default data dir, so a throwaway store can never
        // pick up the real account.
        if self.allow_legacy {
            match self.load_service(key, false).await {
                Ok(Some(secret)) => {
                    debug!("migrating legacy session record to a data-dir-scoped key");
                    if let Err(e) = self.save_service(key, &secret).await {
                        warn!(%e, "could not migrate the session record");
                    } else {
                        let _ = self.delete_legacy_service(key).await;
                    }
                    return Ok(Some(secret));
                }
                Ok(None) => {}
                Err(e) => debug!(%e, "legacy Secret Service lookup failed"),
            }
        }

        self.load_file(key)
    }

    /// Save a secret. Returns which backend was used.
    pub async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
        match self.save_service(key, secret).await {
            Ok(()) => {
                debug!("secret `{key}` stored in Secret Service");
                // A stale file fallback must not shadow the fresh service entry.
                let _ = self.remove_file(key);
                // Keep exactly one Secret Service record for this store.
                if self.allow_legacy {
                    let _ = self.delete_legacy_service(key).await;
                }
                Ok(Storage::SecretService)
            }
            Err(e) => {
                debug!(%e, "Secret Service unavailable; using file fallback");
                self.save_file(key, secret)?;
                Ok(Storage::File)
            }
        }
    }

    pub async fn delete(&self, key: &str) -> Result<()> {
        if let Err(e) = self.delete_service(key, true).await {
            debug!(%e, "could not delete Secret Service item");
        }
        if self.allow_legacy
            && let Err(e) = self.delete_legacy_service(key).await
        {
            debug!(%e, "could not delete legacy Secret Service item");
        }
        self.remove_file(key)?;
        Ok(())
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

    fn load_file(&self, key: &str) -> Result<Option<Vec<u8>>> {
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

    fn save_file(&self, key: &str, secret: &[u8]) -> Result<()> {
        let path = self.file_path(key);
        let tmp = self.dir.join(format!(".{key}.tmp"));
        write_private(&tmp, secret)?;
        std::fs::rename(&tmp, &path).with_context(|| format!("renaming {}", tmp.display()))?;
        check_file_mode(&path)?;
        Ok(())
    }

    fn remove_file(&self, key: &str) -> Result<()> {
        let path = self.file_path(key);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
        }
    }

    async fn load_service(&self, key: &str, scoped: bool) -> Result<Option<Vec<u8>>> {
        let attrs = self.service_attrs(key, scoped);
        let fut = async move {
            let ss = SecretService::connect(EncryptionType::Dh).await?;
            let collection = ss.get_default_collection().await?;
            collection.ensure_unlocked().await?;
            let found = ss.search_items(attrs).await?;
            let item = found.unlocked.first().or_else(|| found.locked.first());
            if let Some(item) = item {
                item.ensure_unlocked().await?;
                Ok::<_, secret_service::Error>(Some(item.get_secret().await?))
            } else {
                Ok::<_, secret_service::Error>(None)
            }
        };
        match tokio::time::timeout(SERVICE_TIMEOUT, fut).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(anyhow::anyhow!("Secret Service: {e}")),
            Err(_) => Err(anyhow::anyhow!("Secret Service timed out")),
        }
    }

    async fn save_service(&self, key: &str, secret: &[u8]) -> Result<()> {
        let attrs = self.service_attrs(key, true);
        let label = format!("beeper-lite {key}");
        let secret = secret.to_vec();
        let fut = async move {
            let ss = SecretService::connect(EncryptionType::Dh).await?;
            let collection = ss.get_default_collection().await?;
            collection.ensure_unlocked().await?;
            let found = ss.search_items(attrs.clone()).await?;
            if let Some(item) = found.unlocked.first().or_else(|| found.locked.first()) {
                item.ensure_unlocked().await?;
                item.set_secret(&secret, "application/json").await?;
            } else {
                collection
                    .create_item(&label, attrs, &secret, true, "application/json")
                    .await?;
            }
            Ok::<_, secret_service::Error>(())
        };
        match tokio::time::timeout(SERVICE_TIMEOUT, fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(anyhow::anyhow!("Secret Service: {e}")),
            Err(_) => Err(anyhow::anyhow!("Secret Service timed out")),
        }
    }

    async fn delete_service(&self, key: &str, scoped: bool) -> Result<()> {
        let attrs = self.service_attrs(key, scoped);
        let fut = async move {
            let ss = SecretService::connect(EncryptionType::Dh).await?;
            let found = ss.search_items(attrs).await?;
            for item in found.unlocked.iter().chain(found.locked.iter()) {
                item.delete().await?;
            }
            Ok::<_, secret_service::Error>(())
        };
        match tokio::time::timeout(SERVICE_TIMEOUT, fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(anyhow::anyhow!("Secret Service: {e}")),
            Err(_) => Err(anyhow::anyhow!("Secret Service timed out")),
        }
    }

    /// Delete only pre-scoping items. A plain `application+key` search also
    /// matches the scoped item (it carries both attributes), so the attributes
    /// are checked item by item before deleting anything.
    async fn delete_legacy_service(&self, key: &str) -> Result<()> {
        let attrs = self.service_attrs(key, false);
        let fut = async move {
            let ss = SecretService::connect(EncryptionType::Dh).await?;
            let found = ss.search_items(attrs).await?;
            for item in found.unlocked.iter().chain(found.locked.iter()) {
                match item.get_attributes().await {
                    Ok(attributes) if attributes.contains_key("dir") => continue,
                    Ok(_) => {}
                    Err(e) => {
                        debug!(%e, "could not read Secret Service item attributes");
                        continue;
                    }
                }
                item.delete().await?;
            }
            Ok::<_, secret_service::Error>(())
        };
        match tokio::time::timeout(SERVICE_TIMEOUT, fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(anyhow::anyhow!("Secret Service: {e}")),
            Err(_) => Err(anyhow::anyhow!("Secret Service timed out")),
        }
    }

    fn service_attrs<'a>(&'a self, key: &'a str, scoped: bool) -> HashMap<&'a str, &'a str> {
        // Keys and the scope must borrow from `self`/`key`; the map is rebuilt
        // per call and only lives for the duration of the request.
        if scoped {
            HashMap::from([
                ("application", APP_ATTR),
                ("key", key),
                ("dir", self.scope.as_str()),
            ])
        } else {
            HashMap::from([("application", APP_ATTR), ("key", key)])
        }
    }
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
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
fn write_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(unix)]
fn check_file_mode(path: &std::path::Path) -> Result<()> {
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
fn check_file_mode(_path: &std::path::Path) -> Result<()> {
    Ok(())
}
