//! macOS Keychain backend.
//!
//! `keyring` maps an (service, account) pair onto a generic Keychain password
//! item. The service is the app id; the account is the secret key plus the
//! data-dir scope, so a throwaway `BOOPLET_DATA_DIR` cannot read the normal
//! store (the same isolation the Linux backend gets from its `dir` attribute).
//!
//! Keychain access is blocking, fast and local; calls are made inline just like
//! the file fallback's I/O.

use anyhow::Result;
use keyring::{Entry, Error as KeyringError};
use tracing::{debug, warn};

use super::{APP_ATTR, FileStore, LEGACY_APP_ATTR, SecretStore, Storage};
use crate::config::Config;

pub(super) struct MacStore {
    file: FileStore,
    /// Keychain service name (`booplet`, or `beeper-lite` for the migration).
    service: &'static str,
    scope: String,
}

impl MacStore {
    pub(super) fn new(config: &Config) -> Self {
        Self {
            file: FileStore::new(config),
            service: APP_ATTR,
            scope: config.data_dir_scope(),
        }
    }

    /// A read-only view of the pre-rename service. `scope` is the canonical
    /// data dir the old build used, captured before the directory moved.
    pub(super) fn legacy(config: &Config, scope: String) -> Self {
        Self {
            file: FileStore::new(config),
            service: LEGACY_APP_ATTR,
            scope,
        }
    }

    fn entry(&self, key: &str) -> Result<Entry> {
        // Neither service nor account may be empty on macOS. `key` is always a
        // fixed identifier ("session"); the scope distinguishes data dirs.
        let account = format!("{key}|{}", self.scope);
        Entry::new(self.service, &account).map_err(|e| anyhow::anyhow!("Keychain: {e}"))
    }

    async fn lookup(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match self.entry(key)?.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(e) => Err(anyhow::anyhow!("Keychain: {e}")),
        }
    }
}

impl SecretStore for MacStore {
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
        match self.lookup(key).await {
            Ok(Some(secret)) => return Ok(Some(secret)),
            Ok(None) => {}
            Err(e) => debug!(%e, "Keychain lookup failed; trying file fallback"),
        }
        self.file.load(key)
    }

    async fn load_service(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.lookup(key).await
    }

    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
        let saved = self.entry(key).and_then(|entry| {
            entry
                .set_secret(secret)
                .map_err(|e| anyhow::anyhow!("Keychain: {e}"))
        });
        match saved {
            Ok(()) => {
                debug!("secret `{key}` stored in the macOS Keychain");
                // A stale file fallback must not shadow the fresh Keychain item.
                let _ = self.file.delete(key);
                Ok(Storage::Keychain)
            }
            Err(e) => {
                debug!(%e, "Keychain unavailable; using file fallback");
                self.file.save(key, secret)?;
                Ok(Storage::File)
            }
        }
    }

    async fn delete(&self, key: &str) -> Result<()> {
        if let Ok(entry) = self.entry(key)
            && let Err(e) = entry.delete_credential()
            && !matches!(e, KeyringError::NoEntry)
        {
            warn!(%e, "could not delete Keychain item");
        }
        self.file.delete(key)
    }
}
