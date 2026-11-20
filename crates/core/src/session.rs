//! Persisted login session. The access token and the sqlite store passphrase
//! only ever live in the Secret Service, or in a 0600 file fallback.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::config::Config;
use crate::secrets::{PlatformStore, SecretStore, Storage};
use crate::util::now_ms;

pub const SESSION_KEY: &str = "session";
const SESSION_VERSION: u32 = 1;

/// Everything needed to reopen the client. Deliberately no recovery code and
/// no email code: those are used once and dropped.
#[derive(Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub version: u32,
    pub domain: String,
    pub homeserver: String,
    pub user_id: String,
    pub device_id: String,
    pub access_token: String,
    /// Passphrase for the encrypted sqlite state/cache stores.
    pub store_passphrase: String,
    pub created_at_ms: i64,
}

impl std::fmt::Debug for SessionRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRecord")
            .field("domain", &self.domain)
            .field("homeserver", &self.homeserver)
            .field("user_id", &self.user_id)
            .field("device_id", &self.device_id)
            .field("created_at_ms", &self.created_at_ms)
            .finish_non_exhaustive()
    }
}

impl SessionRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: &Config,
        user_id: String,
        device_id: String,
        access_token: String,
        store_passphrase: String,
    ) -> Self {
        Self {
            version: SESSION_VERSION,
            domain: config.domain.clone(),
            homeserver: config.homeserver(),
            user_id,
            device_id,
            access_token,
            store_passphrase,
            created_at_ms: now_ms(),
        }
    }

    pub fn api_base(&self) -> String {
        format!("https://api.{}", self.domain)
    }
}

pub async fn save(config: &Config, record: &SessionRecord) -> Result<Storage> {
    config.ensure_dirs()?;
    let bytes = serde_json::to_vec(record).context("serialising session")?;
    let storage = PlatformStore::new(config).save(SESSION_KEY, &bytes).await?;
    info!(backend = %storage, "session saved");
    Ok(storage)
}

pub async fn load(config: &Config) -> Result<Option<SessionRecord>> {
    // No migration here: `session::load` runs in tests and read-only tooling
    // too, and the Secret Service is the user's real store. The binaries call
    // `crate::migrate::run` once at startup, before the first load.
    let Some(bytes) = PlatformStore::new(config).load(SESSION_KEY).await? else {
        return Ok(None);
    };
    let record: SessionRecord =
        serde_json::from_slice(&bytes).context("parsing stored session record")?;
    if record.version != SESSION_VERSION {
        anyhow::bail!(
            "stored session has version {} (this build expects {SESSION_VERSION}); run `booplet logout` and log in again",
            record.version
        );
    }
    Ok(Some(record))
}

pub async fn delete(config: &Config) -> Result<()> {
    PlatformStore::new(config).delete(SESSION_KEY).await
}
