//! Linux Secret Service backend (`org.freedesktop.secrets`).
//!
//! The attribute layout and item label are load-bearing: the user's live
//! session record was written by earlier builds and must keep loading. Do not
//! rename `application`, `key` or `dir`, and do not change the data-dir scope
//! value. The `application` value moved from `beeper-lite` to `booplet` with
//! the product rename; [`crate::migrate`] copies the old item across.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use secret_service::{EncryptionType, SecretService};
use tracing::{debug, warn};

use super::{APP_ATTR, FileStore, LEGACY_APP_ATTR, SecretStore, Storage};
use crate::config::Config;

const SERVICE_TIMEOUT: Duration = Duration::from_secs(4);

pub(super) struct LinuxStore {
    file: FileStore,
    /// Secret Service `application` attribute.
    service: &'static str,
    /// Data-dir scope for Secret Service attributes. Two stores with different
    /// data dirs must never see each other's session record.
    scope: String,
    /// A pre-scoping record exists only for the default data dir; nothing else
    /// may adopt (or delete) it.
    allow_legacy: bool,
}

impl LinuxStore {
    pub(super) fn new(config: &Config) -> Self {
        Self::for_service(
            config,
            APP_ATTR,
            config.data_dir_scope(),
            config.is_default_data_dir(),
        )
    }

    /// A view of the pre-rename service, used only by the migration. `scope`
    /// is the canonical data dir the old build used, captured before the
    /// directory moved.
    pub(super) fn legacy(config: &Config, scope: String) -> Self {
        Self::for_service(config, LEGACY_APP_ATTR, scope, true)
    }

    fn for_service(
        config: &Config,
        service: &'static str,
        scope: String,
        allow_legacy: bool,
    ) -> Self {
        Self {
            file: FileStore::new(config),
            service,
            scope,
            allow_legacy,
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
        let label = format!("{} {key}", self.service);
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
                ("application", self.service),
                ("key", key),
                ("dir", self.scope.as_str()),
            ])
        } else {
            HashMap::from([("application", self.service), ("key", key)])
        }
    }
}

impl SecretStore for LinuxStore {
    async fn load_service(&self, key: &str) -> Result<Option<Vec<u8>>> {
        LinuxStore::load_service(self, key, true).await
    }

    /// Tries the data-dir-scoped Secret Service item first, then (only for the
    /// normal store) the legacy unscoped item, then the file fallback.
    async fn load(&self, key: &str) -> Result<Option<Vec<u8>>> {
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

        self.file.load(key)
    }

    async fn save(&self, key: &str, secret: &[u8]) -> Result<Storage> {
        match self.save_service(key, secret).await {
            Ok(()) => {
                debug!("secret `{key}` stored in Secret Service");
                // A stale file fallback must not shadow the fresh service entry.
                let _ = self.file.delete(key);
                // Keep exactly one Secret Service record for this store.
                if self.allow_legacy {
                    let _ = self.delete_legacy_service(key).await;
                }
                Ok(Storage::SecretService)
            }
            Err(e) => {
                debug!(%e, "Secret Service unavailable; using file fallback");
                self.file.save(key, secret)?;
                Ok(Storage::File)
            }
        }
    }

    async fn delete(&self, key: &str) -> Result<()> {
        if let Err(e) = self.delete_service(key, true).await {
            debug!(%e, "could not delete Secret Service item");
        }
        if self.allow_legacy
            && let Err(e) = self.delete_legacy_service(key).await
        {
            debug!(%e, "could not delete legacy Secret Service item");
        }
        self.file.delete(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The session record is looked up with these exact attributes. Any change
    /// here silently orphans the record written by this build.
    #[test]
    fn lookup_attributes_are_byte_identical_to_the_live_record() {
        let config = Config::for_test("/home/user/.local/share/booplet");
        let store = LinuxStore::new(&config);

        let scoped = store.service_attrs("session", true);
        let mut got: Vec<(String, String)> = scoped
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("application".to_owned(), "booplet".to_owned()),
                (
                    "dir".to_owned(),
                    "/home/user/.local/share/booplet".to_owned()
                ),
                ("key".to_owned(), "session".to_owned()),
            ],
            "Secret Service lookup attributes changed; the existing session record would be lost"
        );

        // The legacy lookup is exactly application+key, no `dir` attribute.
        let legacy = store.service_attrs("session", false);
        let mut got: Vec<(String, String)> = legacy
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("application".to_owned(), "booplet".to_owned()),
                ("key".to_owned(), "session".to_owned()),
            ]
        );
    }

    #[test]
    fn legacy_lookup_uses_the_old_service_and_scope() {
        let config = Config::for_test("/home/user/.local/share/booplet");
        let store = LinuxStore::legacy(&config, "/home/user/.local/share/beeper-lite".to_owned());

        let scoped = store.service_attrs("session", true);
        let mut got: Vec<(String, String)> = scoped
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                ("application".to_owned(), "beeper-lite".to_owned()),
                (
                    "dir".to_owned(),
                    "/home/user/.local/share/beeper-lite".to_owned()
                ),
                ("key".to_owned(), "session".to_owned()),
            ],
            "the migration must read the service name and scope the old build wrote"
        );
    }

    #[test]
    fn item_label_uses_the_new_service() {
        assert_eq!(format!("{APP_ATTR} {}", "session"), "booplet session");
    }
}
