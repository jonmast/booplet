//! Matrix client construction, session restore, recovery-code unlock, logout.
//!
//! READ-ONLY POLICY: nothing in this crate sends messages, reactions, typing
//! notifications, receipts/read markers, redactions, edits or account-data
//! writes. The only mutating requests are the login/logout calls themselves (and
//! the crypto key upload that verifying a device inherently requires).

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use matrix_sdk::{
    Client, RoomState, SessionMeta, SessionTokens,
    authentication::matrix::MatrixSession,
    encryption::{
        BackupDownloadStrategy, EncryptionSettings, VerificationState, backups::BackupState,
    },
    ruma::{OwnedDeviceId, OwnedUserId},
};
use serde::Serialize;
use tracing::{info, warn};

use crate::config::Config;
use crate::session::SessionRecord;

/// Which account data event carries the client-side bridge inventory.
pub struct OpenedSession {
    pub config: Config,
    pub record: SessionRecord,
    pub client: Client,
}

pub async fn build_client(config: &Config, record: &SessionRecord) -> Result<Client> {
    config.ensure_dirs()?;
    let client = Client::builder()
        .homeserver_url(&record.homeserver)
        .user_agent(format!("beeper-lite/{}", env!("CARGO_PKG_VERSION")))
        .sqlite_store_with_cache_path(
            config.state_db(),
            config.cache_db(),
            Some(&record.store_passphrase),
        )
        .with_encryption_settings(EncryptionSettings {
            // After the recovery code imports the backup key, pull all room keys
            // so old history (and latest messages) become decryptable.
            backup_download_strategy: BackupDownloadStrategy::OneShot,
            ..Default::default()
        })
        .build()
        .await
        .context("building Matrix client")?;

    let session = MatrixSession {
        meta: SessionMeta {
            user_id: OwnedUserId::try_from(record.user_id.as_str()).with_context(|| {
                format!("invalid user id in stored session: {}", record.user_id)
            })?,
            device_id: OwnedDeviceId::from(record.device_id.as_str()),
        },
        tokens: SessionTokens {
            access_token: record.access_token.clone(),
            refresh_token: None,
        },
    };
    client
        .restore_session(session)
        .await
        .context("restoring Matrix session")?;
    Ok(client)
}

pub async fn open_session(config: Config) -> Result<OpenedSession> {
    let record = crate::session::load(&config)
        .await?
        .ok_or_else(|| anyhow::anyhow!("not logged in — run `bl login` first"))?;
    let client = build_client(&config, &record).await?;
    Ok(OpenedSession {
        config,
        record,
        client,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveryStatus {
    pub recovery_state: String,
    pub cross_signing_master: bool,
    pub cross_signing_self_signing: bool,
    pub cross_signing_user_signing: bool,
    pub device_verification: String,
    pub backup_state: String,
    pub backup_enabled: bool,
}

pub async fn recovery_status(client: &Client) -> RecoveryStatus {
    let recovery_state = format!("{:?}", client.encryption().recovery().state());
    let cross = client.encryption().cross_signing_status().await;
    let verification = client.encryption().verification_state().get();
    let backup_state = client.encryption().backups().state();
    RecoveryStatus {
        recovery_state,
        cross_signing_master: cross.as_ref().is_some_and(|c| c.has_master),
        cross_signing_self_signing: cross.as_ref().is_some_and(|c| c.has_self_signing),
        cross_signing_user_signing: cross.as_ref().is_some_and(|c| c.has_user_signing),
        device_verification: format!("{verification:?}"),
        backup_state: format!("{backup_state:?}"),
        backup_enabled: matches!(
            backup_state,
            BackupState::Enabled | BackupState::Downloading | BackupState::Enabling
        ),
    }
}

pub struct UnlockReport {
    pub status: RecoveryStatus,
    pub device_verified: bool,
    pub backup_steady: bool,
}

/// Unlock secret storage with the Beeper recovery code. `import_secrets` also
/// self-signs this device with the recovered self-signing key, which is what
/// makes Beeper/Element treat this session as verified.
pub async fn unlock_with_recovery_code(client: &Client, code: &str) -> Result<UnlockReport> {
    // Make sure the Olm machine and device keys are initialised before secret
    // storage tries to import/upload cross-signing keys.
    let _ = tokio::time::timeout(
        Duration::from_secs(20),
        client.encryption().wait_for_e2ee_initialization_tasks(),
    )
    .await;

    let code = crate::util::normalize_recovery_code(code);
    client
        .encryption()
        .recovery()
        .recover(&code)
        .await
        .context("recovery code was rejected (wrong key, or secret storage is not set up)")?;

    // Device keys upload + cross-signing signatures are asynchronous.
    let _ = tokio::time::timeout(
        Duration::from_secs(20),
        client.encryption().wait_for_e2ee_initialization_tasks(),
    )
    .await;

    let mut device_verified = false;
    let verify_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < verify_deadline {
        if matches!(
            client.encryption().verification_state().get(),
            VerificationState::Verified
        ) {
            device_verified = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // With OneShot backup download, the client downloads all room keys after the
    // key is imported. Wait for steady state so `bl recover` reports the truth.
    let backup_steady = match client.encryption().backups().state() {
        BackupState::Unknown => false,
        _ => match tokio::time::timeout(
            Duration::from_secs(120),
            client.encryption().backups().wait_for_steady_state(),
        )
        .await
        {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                warn!(%e, "key backup did not reach a steady state");
                false
            }
            Err(_) => {
                warn!("timed out waiting for key backup to reach a steady state");
                false
            }
        },
    };

    Ok(UnlockReport {
        status: recovery_status(client).await,
        device_verified,
        backup_steady,
    })
}

/// Best-effort server-side logout, then local cleanup is done by the caller.
pub async fn logout(client: &Client) -> Result<()> {
    match tokio::time::timeout(Duration::from_secs(15), client.matrix_auth().logout()).await {
        Ok(Ok(_)) => info!("Matrix device logged out"),
        Ok(Err(e)) => warn!(%e, "server-side logout failed; removing local session anyway"),
        Err(_) => warn!("server-side logout timed out; removing local session anyway"),
    }
    Ok(())
}

/// Read-only ready check used by `bl status`.
pub fn session_summary(client: &Client) -> (Option<String>, Option<String>) {
    (
        client.user_id().map(ToString::to_string),
        client.device_id().map(ToString::to_string),
    )
}

/// Number of joined/invited rooms currently in the local store.
pub fn live_room_count(client: &Client) -> usize {
    client
        .rooms()
        .into_iter()
        .filter(|r| matches!(r.state(), RoomState::Joined | RoomState::Invited))
        .count()
}
