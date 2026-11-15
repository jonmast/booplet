//! Read-only E2EE diagnostics: what the server-side key backup contains, why
//! latest events are still undecryptable, and whether the missing sessions can
//! be pulled from the backup on demand.
//!
//! Everything here is observation plus `GET /room_keys/keys/...` requests. No
//! message, receipt, typing or account-data writes happen; the only mutation is
//! importing a downloaded room key into the local crypto store (which is what
//! `BackupDownloadStrategy::AfterDecryptionFailure` does automatically).

use anyhow::{Context, Result};
use futures_util::StreamExt;
use matrix_sdk::{
    Client,
    deserialized_responses::{TimelineEventKind, UnableToDecryptReason},
    encryption::backups::BackupState,
    ruma::{
        OwnedEventId, OwnedRoomId,
        api::client::backup::get_latest_backup_info,
        events::AnySyncTimelineEvent,
    },
};
use matrix_sdk_base::latest_event::LatestEventValue;
use serde::Serialize;
use std::collections::BTreeMap;

use crate::matrix::RecoveryStatus;

/// What `GET /room_keys/version` says about the active backup.
#[derive(Debug, Clone, Serialize)]
pub struct ServerBackup {
    pub version: String,
    pub count: u64,
    pub etag: String,
}

/// One room whose latest event could not be decrypted.
#[derive(Debug, Clone, Serialize)]
pub struct UtdRow {
    pub room_id: String,
    #[serde(skip_serializing)]
    pub event_id: Option<OwnedEventId>,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub withheld_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Result of `GET /room_keys/keys/{room}/{session}`:
    /// `downloaded` (the backup had it), `not_in_backup` (404), `no_backup_key`,
    /// `error: …`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
    /// Did a single read-only `GET /rooms/{id}/event/{eventId}` decrypt after the
    /// key was imported?
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decrypted_after: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct UtdReport {
    pub rooms: usize,
    pub latest_events: usize,
    pub decrypted: usize,
    pub plaintext: usize,
    pub utd: usize,
    /// Reason string → count (the same strings the app shows internally).
    pub reasons: BTreeMap<String, usize>,
    /// Rooms where the latest event is not a message-like event at all.
    pub other: usize,
    pub rows: Vec<UtdRow>,
    pub backup: Option<ServerBackup>,
    pub backup_error: Option<String>,
    pub local_backup_state: String,
    pub recovery: Option<RecoveryStatus>,
}

fn reason_name(reason: &UnableToDecryptReason) -> String {
    use UnableToDecryptReason as R;
    match reason {
        R::Unknown => "Unknown".to_owned(),
        R::MalformedEncryptedEvent => "MalformedEncryptedEvent".to_owned(),
        R::MissingMegolmSession { .. } => "MissingMegolmSession".to_owned(),
        R::UnknownMegolmMessageIndex => "UnknownMegolmMessageIndex".to_owned(),
        R::MegolmDecryptionFailure => "MegolmDecryptionFailure".to_owned(),
        R::PayloadDeserializationFailure => "PayloadDeserializationFailure".to_owned(),
        R::MismatchedIdentityKeys => "MismatchedIdentityKeys".to_owned(),
        R::SenderIdentityNotTrusted(_) => "SenderIdentityNotTrusted".to_owned(),
    }
}

/// Read the active backup version + key count from the homeserver.
pub async fn server_backup(client: &Client) -> Result<Option<ServerBackup>> {
    let request = get_latest_backup_info::v3::Request::new();
    match client.send(request).await {
        Ok(response) => Ok(Some(ServerBackup {
            version: response.version,
            count: u64::try_from(response.count).unwrap_or(u64::MAX),
            etag: response.etag,
        })),
        Err(e) => {
            if e.client_api_error_kind()
                == Some(&matrix_sdk::ruma::api::error::ErrorKind::NotFound)
            {
                Ok(None)
            } else {
                Err(e).context("fetching the latest key-backup info")
            }
        }
    }
}

/// Latest message-like event for a room.
///
/// `RoomInfo::latest_event` is only populated by a live sync in this process or
/// a latest-events cache subscription; a warm classic-sync store often has
/// neither, so fall back to a small read-only `GET /rooms/{id}/messages` window.
async fn latest_message_event(
    room: &matrix_sdk::Room,
) -> Option<matrix_sdk::deserialized_responses::TimelineEvent> {
    if let LatestEventValue::Remote(event) = room.latest_event()
        && is_message_event(&event)
    {
        return Some(event);
    }
    let mut options = matrix_sdk::room::MessagesOptions::backward();
    options.limit = 5u32.into();
    let messages = room.messages(options).await.ok()?;
    messages.chunk.into_iter().find(is_message_event)
}

fn is_message_event(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> bool {
    match &event.kind {
        TimelineEventKind::UnableToDecrypt { .. } => true,
        kind => matches!(
            kind.raw().deserialize(),
            Ok(AnySyncTimelineEvent::MessageLike(
                matrix_sdk::ruma::events::AnySyncMessageLikeEvent::RoomMessage(_)
            )) | Ok(AnySyncTimelineEvent::MessageLike(
                matrix_sdk::ruma::events::AnySyncMessageLikeEvent::Sticker(_)
            ))
        ),
    }
}

/// Walk every joined room's latest event, bucket the UTD reasons, and (when
/// `try_backup`) ask the key backup for each missing session by name. A
/// successful download is followed by a single read-only event refetch to see
/// whether the event now decrypts.
pub async fn utd_report(client: &Client, try_backup: bool) -> Result<UtdReport> {
    let mut report = UtdReport {
        local_backup_state: format!("{:?}", client.encryption().backups().state()),
        ..Default::default()
    };
    match server_backup(client).await {
        Ok(info) => report.backup = info,
        Err(e) => report.backup_error = Some(format!("{e:#}")),
    }
    report.recovery = Some(crate::matrix::recovery_status(client).await);

    let me = client.user_id().map(ToString::to_string).unwrap_or_default();
    let _ = me;

    let rooms: Vec<matrix_sdk::Room> = client
        .rooms()
        .into_iter()
        .filter(|room| room.state() == matrix_sdk::RoomState::Joined)
        .collect();
    report.rooms = rooms.len();
    let results = futures_util::stream::iter(rooms)
        .map(|room| async move {
            let event = latest_message_event(&room).await;
            (room.room_id().to_string(), event)
        })
        .buffered(6)
        .collect::<Vec<_>>()
        .await;

    for (room_id, event) in results {
        let Some(event) = event else {
            continue;
        };
        report.latest_events += 1;
        match &event.kind {
            TimelineEventKind::Decrypted(_) => {
                report.decrypted += 1;
            }
            TimelineEventKind::PlainText { .. } => {
                report.plaintext += 1;
            }
            TimelineEventKind::UnableToDecrypt { utd_info, .. } => {
                report.utd += 1;
                let reason = reason_name(&utd_info.reason);
                *report.reasons.entry(reason.clone()).or_default() += 1;
                let withheld_code = match &utd_info.reason {
                    UnableToDecryptReason::MissingMegolmSession { withheld_code } => {
                        withheld_code.as_ref().map(|c| format!("{c:?}"))
                    }
                    _ => None,
                };
                report.rows.push(UtdRow {
                    room_id,
                    event_id: event.event_id().map(ToOwned::to_owned),
                    reason,
                    withheld_code,
                    session_id: utd_info.session_id.clone(),
                    backup: None,
                    decrypted_after: None,
                });
            }
        }
    }

    // Keep the output deterministic (room id order).
    report.rows.sort_by(|a, b| a.room_id.cmp(&b.room_id));

    if try_backup {
        let backups = client.encryption().backups();
        let enabled = matches!(report.local_backup_state.as_str(), "Enabled" | "Downloading")
            || backups.state() == BackupState::Enabled;
        for row in &mut report.rows {
            let (Some(room_id), Some(session_id)) = (
                row.room_id
                    .parse::<OwnedRoomId>()
                    .ok(),
                row.session_id.clone(),
            ) else {
                continue;
            };
            if !enabled {
                row.backup = Some("no_backup_key".to_owned());
                continue;
            }
            match backups.download_room_key(&room_id, &session_id).await {
                Ok(true) => {
                    row.backup = Some("downloaded".to_owned());
                    if let (Some(event_id), Some(room)) =
                        (row.event_id.clone(), client.get_room(&room_id))
                    {
                        // The event is stored as an `m.room.encrypted` envelope;
                        // refetching it makes matrix-sdk decrypt it locally with
                        // the room key that was just imported.
                        match room.event(&event_id, None).await {
                            Ok(fresh) => {
                                row.decrypted_after = Some(matches!(
                                    fresh.kind,
                                    TimelineEventKind::Decrypted(_)
                                ));
                            }
                            Err(_) => row.decrypted_after = Some(false),
                        }
                    }
                }
                Ok(false) => row.backup = Some("no_backup_key".to_owned()),
                Err(e) => {
                    let not_found = e.client_api_error_kind()
                        == Some(&matrix_sdk::ruma::api::error::ErrorKind::NotFound);
                    row.backup = Some(if not_found {
                        "not_in_backup".to_owned()
                    } else {
                        format!("error: {e}")
                    });
                }
            }
        }
    }

    Ok(report)
}

/// Count the message-like latest events by event type (to spot rooms whose
/// "preview missing" state is caused by bridge metadata rather than a bug).
pub fn latest_event_types(client: &Client) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for room in client.rooms() {
        let LatestEventValue::Remote(event) = room.latest_event() else {
            continue;
        };
        let ty = match event.kind.raw().deserialize() {
            Ok(AnySyncTimelineEvent::MessageLike(ev)) => ev.event_type().to_string(),
            Ok(AnySyncTimelineEvent::State(ev)) => format!("state:{}", ev.event_type()),
            Err(_) => "undeserializable".to_owned(),
        };
        *counts.entry(ty).or_default() += 1;
    }
    counts
}
