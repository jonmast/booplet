//! Interactive emoji (SAS) self-verification for this session.
//!
//! This module is the CLI/app-facing driver for matrix-sdk's interactive
//! verification. It sends an `m.key.verification.request` to our own other
//! devices (or accepts one started from another device), runs the emoji SAS
//! flow, and afterwards waits for the cross-signing secrets and the key-backup
//! key that matrix-sdk's crypto machine requests over secret gossip. Finally it
//! waits for the key backup to download room keys.
//!
//! READ-ONLY POLICY: the only writes this module causes are the verification
//! to-device events (`m.key.verification.*`), the own-device signature upload
//! that a successful verification inherently performs, and the secret gossip
//! (`m.secret.request` / `m.secret.send`) needed to unlock cross-signing and
//! the key backup. Nothing here targets a room, sends a message, sets account
//! data/receipts/typing, or writes room state.
//!
//! The driver is deliberately UI-agnostic: it reports progress through an
//! `mpsc` channel, takes confirm/mismatch/cancel decisions from another, and
//! exposes English emoji names for terminals or a GTK label.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use matrix_sdk::{
    Client,
    config::SyncSettings,
    encryption::verification::{
        SasState, SasVerification, Verification, VerificationRequest, VerificationRequestState,
    },
    ruma::{
        OwnedUserId,
        api::client::keys::get_keys::v3::Request as KeysQueryRequest,
        events::key::verification::{
            VerificationMethod, request::ToDeviceKeyVerificationRequestEvent,
        },
        presence::PresenceState,
    },
};
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};

use crate::matrix::{RecoveryStatus, recovery_status, settle_e2ee};

/// One emoji of the seven-emoji short authentication string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct SasEmoji {
    /// The Unicode symbol, for example `🐶`.
    pub symbol: &'static str,
    /// The English name, for example `Dog`.
    pub name: &'static str,
}

impl From<matrix_sdk::encryption::verification::Emoji> for SasEmoji {
    fn from(value: matrix_sdk::encryption::verification::Emoji) -> Self {
        Self {
            symbol: value.symbol,
            name: value.description,
        }
    }
}

/// Progress reported by [`run_verification`].
#[derive(Debug, Clone)]
pub enum VerifyUpdate {
    /// The background classic `/sync` loop has started.
    SyncStarted,
    /// We sent a verification request to all our own devices.
    RequestSent,
    /// A request arrived from another device (the other device started it).
    IncomingRequest { device_id: String, flow_id: String },
    /// Both sides accepted the request; we are waiting for the SAS to start.
    Accepted,
    /// The SAS verification started (emoji keys are being exchanged).
    SasStarted,
    /// Still waiting for the other device during the SAS exchange.
    SasWaiting { seconds: u64, state: String },
    /// The seven emoji (and decimals) are ready: ask the user and reply with a
    /// [`VerifyDecision`].
    Emoji {
        emojis: Vec<SasEmoji>,
        decimals: Option<(u16, u16, u16)>,
    },
    /// Our side confirmed the emoji and is waiting for the other device.
    Confirmed,
    /// The SAS flow completed.
    Done { device_id: Option<String> },
    /// No request was answered in time; this text explains how to start one
    /// from Fractal or the Beeper app. The flow keeps listening for a while
    /// afterwards.
    Hint(String),
    /// Cross-signing and/or backup secrets arrived over secret gossip.
    SecretsReceived,
    /// Still waiting for the other device to provide the secrets and/or for the
    /// key backup; `seconds` is the elapsed wait.
    WaitingForSecrets {
        seconds: u64,
        recovery: String,
        backup: String,
    },
    /// The key backup became enabled and started downloading room keys.
    BackupEnabled,
    /// Running count of room keys imported while waiting for the backup.
    RoomKeysImported(usize),
    /// The flow was cancelled or timed out.
    Cancelled(String),
}

/// Answer to the "Do they match?" prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyDecision {
    /// The emoji matched on both devices.
    Confirm,
    /// They did not match (aborts with `m.mismatched_sas`).
    Mismatch,
    /// The user interrupted the flow.
    Cancel,
}

/// Knobs for [`run_verification`].
#[derive(Debug, Clone)]
pub struct VerifyOptions {
    /// Send our own verification request at the start. When false the flow only
    /// accepts a request started from another device.
    pub start_request: bool,
    /// How long to wait for the other device to accept/answer before printing
    /// the "start it from Fractal" hint. The flow then keeps waiting for one
    /// more window of this length.
    pub request_timeout: Duration,
    /// How long to wait for the SAS flow (after the request was accepted)
    /// before cancelling.
    pub sas_timeout: Duration,
    /// How long the user has to compare the emoji and answer the prompt.
    pub confirm_timeout: Duration,
    /// How long to wait after the emoji match for secrets and the key-backup
    /// download to finish.
    pub backup_timeout: Duration,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            start_request: true,
            request_timeout: Duration::from_secs(180),
            sas_timeout: Duration::from_secs(180),
            confirm_timeout: Duration::from_secs(300),
            backup_timeout: Duration::from_secs(300),
        }
    }
}

/// Final state reported by [`run_verification`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct VerifyOutcome {
    /// The SAS flow reached `Done` (the emoji matched on both sides).
    pub completed: bool,
    /// Why the flow stopped early, when it did.
    pub cancelled: Option<String>,
    /// The other device that took part, when known.
    pub other_device: Option<String>,
    /// Device id of this session.
    pub device_id: Option<String>,
    /// This session is now verified (cross-signed).
    pub device_verified: bool,
    /// All three cross-signing private keys are present locally.
    pub cross_signing_complete: bool,
    /// Number of distinct room keys imported from the backup during the wait.
    pub room_keys_imported: usize,
    /// Final E2EE/recovery/backup status.
    pub status: RecoveryStatus,
}

/// Human-readable "before you start" instructions.
pub fn before_you_start(incoming: bool) -> String {
    let intro = if incoming {
        "This client is waiting for a verification request from one of your other devices."
    } else {
        "This client will send a verification request to your other logged-in devices."
    };
    format!(
        "{intro}

Have one of your other devices ready:
  • Fractal 14.1 on this machine: it shows the request as \"Login Request\"
    under \"Verifications\" in the left sidebar.
  • Or the Beeper app on your phone: it shows a \"Verify this session\" prompt.

On that device: open the request and press \"Verify\". If it asks how to verify,
choose \"Compare Emoji\". Beeper-lite then shows the same seven emoji here; compare
them, type `y` if they match, and press Enter."
    )
}

/// Hint printed when the other device does not answer the request.
pub const FRACTAL_HINT: &str = "\
No device has answered the request yet.

If nothing appeared in Fractal 14.1, start the verification from Fractal instead:
  1. Click your avatar (top-left) and choose \"Account Settings\".
  2. Open \"Encryption\".
  3. Under \"Crypto Identity\", it says \"Crypto Identity Incomplete\";
     click \"Verify…\".
  4. On the verification screen click \"Compare Emoji\" (not \"Scan QR code\").
Beeper-lite will accept that incoming request; keep this terminal open.

In the Beeper app (phone), accept the verification prompt (a banner or a
notification) and choose the emoji comparison when asked.

Checklist if neither works:
  • Fractal/the phone must be logged in to the same Beeper account.
  • The other device must already be verified (Fractal: the same Encryption page
    should say \"Crypto Identity Enabled\").
  • Keep both devices online; the request expires after a couple of minutes.";

/// The actionable next step derived from the observed request/SAS state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowAction {
    Wait,
    AcceptRequest,
    StartSas,
    AcceptSas,
    AskUser,
    WaitForPeer,
    Succeeded,
    Failed,
}

/// Snapshot of the verification request state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RequestObservation {
    #[default]
    None,
    Created,
    Requested,
    Ready,
    Transitioned,
    Done,
    Cancelled,
}

/// Snapshot of the SAS state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SasObservation {
    #[default]
    None,
    Created,
    Started,
    Accepted,
    KeysExchanged,
    Confirmed,
    Done,
    Cancelled,
}

impl SasObservation {
    /// Short description for the "still waiting" progress line.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "no SAS yet",
            Self::Created => "started by us, waiting for the other device to accept",
            Self::Started => "waiting for us to accept",
            Self::Accepted => "accepted, waiting for the key exchange",
            Self::KeysExchanged => "emoji ready",
            Self::Confirmed => "confirmed, waiting for the other device",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Pure state of the interactive flow. Kept free of SDK types so the transition
/// rules can be unit-tested.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlowState {
    pub request: RequestObservation,
    pub sas: SasObservation,
    pub accepted_request: bool,
    pub started_sas: bool,
    pub emoji_shown: bool,
    pub confirmed: bool,
}

impl FlowState {
    /// What the driver should do next.
    pub fn action(&self) -> FlowAction {
        use RequestObservation as R;
        use SasObservation as S;

        if matches!(self.request, R::Cancelled) || matches!(self.sas, S::Cancelled) {
            return FlowAction::Failed;
        }
        if matches!(self.sas, S::Done) || matches!(self.request, R::Done) {
            return FlowAction::Succeeded;
        }
        if self.confirmed || matches!(self.sas, S::Confirmed) {
            return FlowAction::WaitForPeer;
        }
        if matches!(self.sas, S::KeysExchanged) {
            return if self.emoji_shown {
                FlowAction::Wait
            } else {
                FlowAction::AskUser
            };
        }
        // A SAS started by the other side must be accepted. A SAS we started is
        // in `Created` and needs no accept from us; after the peer accepts it
        // moves to `Accepted`. Being in `Started` means the peer started (or
        // replaced) the flow, and `accept()` is a no-op once accepted.
        if matches!(self.sas, S::Started) {
            return FlowAction::AcceptSas;
        }
        if matches!(self.request, R::Ready) && !self.started_sas {
            return FlowAction::StartSas;
        }
        if matches!(self.request, R::Requested) && !self.accepted_request {
            return FlowAction::AcceptRequest;
        }
        FlowAction::Wait
    }
}

/// Render the seven emoji as a readable, one-per-line list.
pub fn render_emoji(emojis: &[SasEmoji], decimals: Option<(u16, u16, u16)>) -> String {
    let mut out = String::new();
    for (index, emoji) in emojis.iter().enumerate() {
        out.push_str(&format!(
            "{:>2}.  {:<3}  {}\n",
            index + 1,
            emoji.symbol,
            emoji.name
        ));
    }
    if let Some((a, b, c)) = decimals {
        out.push_str(&format!("\nDecimals: {a} {b} {c}\n"));
    }
    out
}

/// Parse the answer to `Do they match? [y/N]`.
///
/// Empty input means "no" (the prompt is `[y/N]`). Returns `None` for input
/// that is neither yes nor no, so the caller can ask again.
pub fn parse_match_answer(answer: &str) -> Option<VerifyDecision> {
    match answer.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Some(VerifyDecision::Confirm),
        "" | "n" | "no" => Some(VerifyDecision::Mismatch),
        _ => None,
    }
}

fn observe_request(state: &VerificationRequestState) -> RequestObservation {
    match state {
        VerificationRequestState::Created { .. } => RequestObservation::Created,
        VerificationRequestState::Requested { .. } => RequestObservation::Requested,
        VerificationRequestState::Ready { .. } => RequestObservation::Ready,
        VerificationRequestState::Transitioned { .. } => RequestObservation::Transitioned,
        VerificationRequestState::Done => RequestObservation::Done,
        VerificationRequestState::Cancelled(_) => RequestObservation::Cancelled,
    }
}

fn observe_sas(state: &SasState) -> SasObservation {
    match state {
        SasState::Created { .. } => SasObservation::Created,
        SasState::Started { .. } => SasObservation::Started,
        SasState::Accepted { .. } => SasObservation::Accepted,
        SasState::KeysExchanged { .. } => SasObservation::KeysExchanged,
        SasState::Confirmed => SasObservation::Confirmed,
        SasState::Done { .. } => SasObservation::Done,
        SasState::Cancelled(_) => SasObservation::Cancelled,
    }
}

fn cancel_reason(request: &Option<VerificationRequest>, sas: &Option<SasVerification>) -> String {
    if let Some(info) = sas.as_ref().and_then(SasVerification::cancel_info) {
        return info.reason().to_owned();
    }
    if let Some(info) = request.as_ref().and_then(VerificationRequest::cancel_info) {
        return info.reason().to_owned();
    }
    "the other device cancelled or the request expired".to_owned()
}

async fn own_identity(
    client: &Client,
    own: &OwnedUserId,
) -> Result<matrix_sdk::encryption::identities::UserIdentity> {
    let identity = match client.encryption().get_user_identity(own).await? {
        Some(identity) => Some(identity),
        None => client.encryption().request_user_identity(own).await?,
    };
    identity.ok_or_else(|| {
        anyhow!(
            "this account has no cross-signing identity yet; \
             another device must set up encryption first"
        )
    })
}

/// Compare this session's local ed25519 device key with the key the homeserver
/// currently publishes for the same device id.
///
/// A mismatch means another client replaced the device's server-side keys (for
/// example by opening the same account from a throwaway store): SAS would sign
/// with a key the other side does not know, and encrypted to-device replies
/// would be undecryptable. Returns `(local, server)` when they differ.
pub async fn device_key_mismatch(client: &Client) -> Result<Option<(String, String)>> {
    let Some(own) = client.user_id() else {
        return Ok(None);
    };
    let Some(device_id) = client.device_id() else {
        return Ok(None);
    };
    let Some(local) = client.encryption().get_own_device().await? else {
        return Ok(None);
    };
    let Some(local_key) = local.ed25519_key() else {
        return Ok(None);
    };

    let mut request = KeysQueryRequest::default();
    request.device_keys.insert(own.to_owned(), Vec::new());
    let response = client.send(request).await?;
    let Some(raw) = response
        .device_keys
        .get(own)
        .and_then(|devices| devices.get(device_id))
    else {
        return Ok(None);
    };
    let keys = raw.deserialize()?;
    let server_key = keys
        .keys
        .iter()
        .find(|(id, _)| id.as_str().starts_with("ed25519:"))
        .map(|(_, key)| key.clone());

    Ok(server_key
        .filter(|key| *key != local_key.to_string())
        .map(|key| (local_key.to_string(), key)))
}

/// Start the emoji SAS flow and drive it to completion.
///
/// `updates` receives progress; `decisions` must receive a [`VerifyDecision`]
/// after [`VerifyUpdate::Emoji`]; `cancel` aborts the flow and still performs a
/// clean shutdown (cancel message, sync flush, E2EE settle) before returning.
pub async fn run_verification(
    client: Client,
    options: VerifyOptions,
    updates: mpsc::UnboundedSender<VerifyUpdate>,
    mut decisions: mpsc::Receiver<VerifyDecision>,
    mut cancel: watch::Receiver<bool>,
) -> Result<VerifyOutcome> {
    let own = client
        .user_id()
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("not logged in"))?;
    let device_id = client.device_id().map(ToString::to_string);

    // Incoming requests (started from Fractal / the Beeper app) are delivered as
    // to-device events. Capture their flow id so the request object can be
    // looked up in the SDK.
    let (incoming_tx, mut incoming_rx) = mpsc::unbounded_channel::<(OwnedUserId, String, String)>();
    let _incoming_handler = client.add_event_handler({
        let incoming_tx = incoming_tx.clone();
        move |ev: ToDeviceKeyVerificationRequestEvent| {
            let incoming_tx = incoming_tx.clone();
            async move {
                let _ = incoming_tx.send((
                    ev.sender,
                    ev.content.transaction_id.to_string(),
                    ev.content.from_device.to_string(),
                ));
            }
        }
    });

    // Keep receiving to-device events (and let matrix-sdk flush its outgoing
    // verification/secret requests) for the whole interactive flow.
    let (stop_tx, mut stop_rx) = watch::channel(false);
    let sync_client = client.clone();
    let sync_task = tokio::spawn(async move {
        let settings = SyncSettings::new()
            .timeout(Duration::from_secs(30))
            .ignore_timeout_on_first_sync(true)
            // A test build must not advertise the account as online.
            .set_presence(PresenceState::Offline);
        loop {
            if *stop_rx.borrow() {
                break;
            }
            tokio::select! {
                _ = stop_rx.changed() => break,
                result = sync_client.sync_once(settings.clone()) => {
                    if let Err(e) = result {
                        warn!(%e, "verification sync failed; retrying");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }
    });
    let _ = updates.send(VerifyUpdate::SyncStarted);

    let mut request: Option<VerificationRequest> = None;
    if options.start_request {
        match own_identity(&client, &own).await {
            Ok(identity) => match identity
                .request_verification_with_methods(vec![VerificationMethod::SasV1])
                .await
            {
                Ok(started) => {
                    info!("sent self-verification request");
                    request = Some(started);
                    let _ = updates.send(VerifyUpdate::RequestSent);
                }
                Err(e) => {
                    warn!(%e, "could not send a verification request");
                    let _ = updates.send(VerifyUpdate::Hint(format!(
                        "Could not send a verification request: {e}. \
                         Start the verification from Fractal instead.\n\n{FRACTAL_HINT}"
                    )));
                }
            },
            Err(e) => {
                warn!(%e, "no cross-signing identity");
                let _ = updates.send(VerifyUpdate::Hint(format!("{e}\n\n{FRACTAL_HINT}")));
            }
        }
    }

    let mut flow = FlowState::default();
    let mut sas: Option<SasVerification> = None;
    let mut other_device: Option<String> = None;
    let mut cancelled: Option<String> = None;
    let mut completed = false;

    let mut wait_deadline = Instant::now() + options.request_timeout;
    let mut hint_sent = false;
    let mut sas_started: Option<Instant> = None;
    let mut last_sas_report: Option<Instant> = None;

    loop {
        if *cancel.borrow() {
            cancelled = Some("cancelled from the terminal".to_owned());
            break;
        }

        // A request started from another device: prefer it over ours (the SDK
        // cancels two concurrent requests for the same user).
        while let Ok((sender, flow_id, from_device)) = incoming_rx.try_recv() {
            if sender != own {
                continue;
            }
            if request.as_ref().is_some_and(|r| r.flow_id() == flow_id) {
                continue;
            }
            if sas.is_some() {
                continue;
            }
            match client
                .encryption()
                .get_verification_request(&sender, &flow_id)
                .await
            {
                Some(incoming) if incoming.is_self_verification() => {
                    debug!(flow_id, "received incoming self-verification request");
                    request = Some(incoming);
                    flow = FlowState::default();
                    sas = None;
                    other_device = Some(from_device.clone());
                    let _ = updates.send(VerifyUpdate::IncomingRequest {
                        device_id: from_device,
                        flow_id,
                    });
                }
                Some(_) => debug!(flow_id, "ignoring non-self verification request"),
                None => debug!(flow_id, "incoming verification request already expired"),
            }
        }

        let previous = (flow.request, flow.sas);
        flow.request = request
            .as_ref()
            .map(|r| observe_request(&r.state()))
            .unwrap_or(RequestObservation::None);

        // Always take the SAS object from the request's current Transitioned
        // state. Under glare both sides send `m.key.verification.start`; the
        // crypto machine keeps one and replaces the other, so a handle obtained
        // earlier can be stale forever (the classic "spinner in Fractal" hang).
        if let Some(req) = &request
            && let VerificationRequestState::Transitioned { verification } = req.state()
        {
            match verification {
                Verification::SasV1(v) => {
                    if sas.is_none() {
                        info!("verification transitioned to SAS");
                        sas_started.get_or_insert_with(Instant::now);
                        last_sas_report = None;
                        let _ = updates.send(VerifyUpdate::SasStarted);
                    }
                    sas = Some(v);
                }
                _ => {
                    cancelled = Some("the other device chose an unsupported method".to_owned());
                    break;
                }
            }
        }
        if let Some(v) = &sas {
            flow.sas = observe_sas(&v.state());
        } else {
            flow.sas = SasObservation::None;
        }

        if (flow.request, flow.sas) != previous {
            // Any progress restarts the "is the other device alive?" clock.
            wait_deadline = Instant::now() + options.sas_timeout;
        }

        match flow.action() {
            FlowAction::Succeeded => {
                completed = true;
                let _ = updates.send(VerifyUpdate::Done {
                    device_id: other_device.clone(),
                });
                break;
            }
            FlowAction::Failed => {
                cancelled = Some(cancel_reason(&request, &sas));
                break;
            }
            FlowAction::AcceptRequest => {
                if let Some(req) = &request {
                    match req
                        .accept_with_methods(vec![VerificationMethod::SasV1])
                        .await
                    {
                        Ok(()) => {
                            flow.accepted_request = true;
                            let _ = updates.send(VerifyUpdate::Accepted);
                        }
                        Err(e) => {
                            cancelled = Some(format!("could not accept the request: {e}"));
                            break;
                        }
                    }
                }
            }
            FlowAction::StartSas => {
                if let Some(req) = &request {
                    match req.start_sas().await {
                        Ok(started) => {
                            flow.started_sas = true;
                            if let Some(v) = started {
                                sas = Some(v);
                                sas_started.get_or_insert_with(Instant::now);
                                last_sas_report = None;
                                let _ = updates.send(VerifyUpdate::SasStarted);
                            }
                        }
                        Err(e) => {
                            cancelled = Some(format!("could not start SAS: {e}"));
                            break;
                        }
                    }
                }
            }
            FlowAction::AcceptSas => {
                if let Some(v) = sas.clone() {
                    match v.accept().await {
                        Ok(()) => {}
                        Err(e) => {
                            cancelled = Some(format!("could not accept SAS: {e}"));
                            break;
                        }
                    }
                }
            }
            FlowAction::AskUser => {
                let Some(v) = sas.clone() else {
                    continue;
                };
                let emojis: Vec<SasEmoji> = v
                    .emoji()
                    .map(|emojis| emojis.iter().cloned().map(SasEmoji::from).collect())
                    .unwrap_or_default();
                let decimals = v.decimals();
                if emojis.is_empty() && decimals.is_none() {
                    cancelled = Some("the other device did not offer emoji or decimals".to_owned());
                    break;
                }
                let _ = updates.send(VerifyUpdate::Emoji { emojis, decimals });
                flow.emoji_shown = true;

                let decision = tokio::select! {
                    _ = tokio::time::sleep(options.confirm_timeout) => None,
                    decision = decisions.recv() => decision,
                    _ = cancel.changed() => Some(VerifyDecision::Cancel),
                };
                match decision {
                    Some(VerifyDecision::Confirm) => match v.confirm().await {
                        Ok(()) => {
                            flow.confirmed = true;
                            let _ = updates.send(VerifyUpdate::Confirmed);
                        }
                        Err(e) => {
                            cancelled = Some(format!("could not confirm: {e}"));
                            break;
                        }
                    },
                    Some(VerifyDecision::Mismatch) => {
                        let _ = v.mismatch().await;
                        cancelled = Some("the emoji did not match".to_owned());
                        break;
                    }
                    Some(VerifyDecision::Cancel) => {
                        let _ = v.cancel().await;
                        cancelled = Some("cancelled before confirming".to_owned());
                        break;
                    }
                    None => {
                        let _ = v.cancel().await;
                        cancelled = Some("timed out waiting for the emoji confirmation".to_owned());
                        break;
                    }
                }
            }
            FlowAction::Wait | FlowAction::WaitForPeer => {
                if sas.is_some()
                    && last_sas_report.is_none_or(|at| at.elapsed() >= Duration::from_secs(15))
                {
                    last_sas_report = Some(Instant::now());
                    let state = if flow.confirmed {
                        "confirmed, waiting for the other device".to_owned()
                    } else {
                        flow.sas.label().to_owned()
                    };
                    let _ = updates.send(VerifyUpdate::SasWaiting {
                        seconds: sas_started.map(|at| at.elapsed().as_secs()).unwrap_or(0),
                        state,
                    });
                }
                if Instant::now() >= wait_deadline {
                    if !hint_sent
                        && matches!(
                            flow.request,
                            RequestObservation::Created | RequestObservation::None
                        )
                    {
                        let _ = updates.send(VerifyUpdate::Hint(FRACTAL_HINT.to_owned()));
                        hint_sent = true;
                        // Give the user time to start it from Fractal.
                        wait_deadline = Instant::now() + options.request_timeout;
                    } else {
                        cancelled = Some("timed out waiting for the other device".to_owned());
                        if let Some(v) = &sas {
                            let _ = v.cancel().await;
                        } else if let Some(req) = &request {
                            let _ = req.cancel().await;
                        }
                        break;
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                    _ = cancel.changed() => {}
                }
            }
        }
    }

    // Best-effort cancel of a still-open flow (no-op when already finished or
    // cancelled), so the other device does not keep a stale request around.
    if !completed {
        if let Some(v) = &sas {
            let _ = v.cancel().await;
        } else if let Some(req) = &request {
            let _ = req.cancel().await;
        }
    }

    // After a successful SAS, matrix-sdk uploads the new device signature and
    // requests the missing cross-signing/backup secrets over gossip. Keep
    // syncing while waiting for the secrets and the room-key download.
    let mut room_keys_imported = 0usize;
    if completed {
        room_keys_imported =
            wait_for_secrets_and_backup(&client, &options, &updates, &mut cancel).await;
    } else if let Some(reason) = &cancelled {
        let _ = updates.send(VerifyUpdate::Cancelled(reason.clone()));
    }

    // Give queued to-device traffic (signature upload, secret requests, cancel)
    // a moment, then stop the long-poll and flush once more.
    tokio::time::sleep(Duration::from_secs(2)).await;

    // If the backup download is still running (e.g. the user interrupted the
    // post-verification wait), let it finish instead of aborting the sync
    // handler mid-download.
    let backup_deadline = Instant::now() + Duration::from_secs(60);
    while matches!(
        client.encryption().backups().state(),
        matrix_sdk::encryption::backups::BackupState::Enabling
            | matrix_sdk::encryption::backups::BackupState::Downloading
    ) && Instant::now() < backup_deadline
    {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    let _ = stop_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(10), sync_task).await;

    let _ = tokio::time::timeout(
        Duration::from_secs(20),
        client.sync_once(
            SyncSettings::new()
                .timeout(Duration::from_secs(0))
                .set_presence(PresenceState::Offline),
        ),
    )
    .await;

    // Never leave E2EE setup/backup tasks in flight when the caller exits (that
    // is what used to abort sqlite work and produce Unknown states).
    let status = settle_e2ee(&client).await;
    let device_verified = status.device_verification == "Verified";
    let cross_signing_complete = status.cross_signing_master
        && status.cross_signing_self_signing
        && status.cross_signing_user_signing;

    Ok(VerifyOutcome {
        completed,
        cancelled,
        other_device,
        device_id,
        device_verified,
        cross_signing_complete,
        room_keys_imported,
        status,
    })
}

/// Wait for gossiped secrets and the key-backup download, returning the number
/// of distinct room keys imported.
async fn wait_for_secrets_and_backup(
    client: &Client,
    options: &VerifyOptions,
    updates: &mpsc::UnboundedSender<VerifyUpdate>,
    cancel: &mut watch::Receiver<bool>,
) -> usize {
    // Subscribe before the backup download starts, otherwise the first batch of
    // imported keys is missed.
    let (keys_tx, mut keys_rx) = mpsc::unbounded_channel::<Vec<(String, String)>>();
    let key_client = client.clone();
    let key_task = tokio::spawn(async move {
        let Some(mut stream) = key_client.encryption().room_keys_received_stream().await else {
            return;
        };
        while let Some(item) = stream.next().await {
            match item {
                Ok(keys) => {
                    let batch: Vec<(String, String)> = keys
                        .into_iter()
                        .map(|key| (key.room_id.to_string(), key.session_id))
                        .collect();
                    if keys_tx.send(batch).is_err() {
                        break;
                    }
                }
                Err(e) => warn!(%e, "room-key notification stream lagged"),
            }
        }
    });

    let mut keys: BTreeSet<(String, String)> = BTreeSet::new();
    let mut keys_open = true;
    let mut secrets_reported = false;
    let mut backup_reported = false;
    let mut last_key_at = Instant::now();
    let mut last_report_at = Instant::now();
    let mut last_reported_count = 0usize;
    let wait_started = Instant::now();
    let mut last_wait_report: Option<Instant> = None;
    let deadline = Instant::now() + options.backup_timeout;

    loop {
        if *cancel.borrow() {
            info!("stopped waiting for secrets/backup on user request");
            break;
        }

        if keys_open {
            tokio::select! {
                batch = keys_rx.recv() => match batch {
                    Some(batch) => {
                        keys.extend(batch);
                        last_key_at = Instant::now();
                    }
                    None => keys_open = false,
                },
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        } else {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        // Report the count at most every two seconds; a large backup imports
        // hundreds of keys in many batches.
        if keys.len() != last_reported_count
            && (last_reported_count == 0 || last_report_at.elapsed() >= Duration::from_secs(2))
        {
            last_reported_count = keys.len();
            last_report_at = Instant::now();
            let _ = updates.send(VerifyUpdate::RoomKeysImported(keys.len()));
        }

        let status = recovery_status(client).await;
        if status.recovery_state == "Enabled" && !secrets_reported {
            secrets_reported = true;
            let _ = updates.send(VerifyUpdate::SecretsReceived);
        }
        if status.backup_enabled && !backup_reported {
            backup_reported = true;
            let _ = updates.send(VerifyUpdate::BackupEnabled);
        }

        // Say something every 15 s while waiting, so a quiet gossip round trip
        // does not look like a hang.
        if last_wait_report.is_none_or(|at| at.elapsed() >= Duration::from_secs(15))
            && !(status.recovery_state == "Enabled" && status.backup_enabled)
        {
            last_wait_report = Some(Instant::now());
            let _ = updates.send(VerifyUpdate::WaitingForSecrets {
                seconds: wait_started.elapsed().as_secs(),
                recovery: status.recovery_state.clone(),
                backup: status.backup_state.clone(),
            });
        }

        // Enabled (not Enabling/Downloading), the device signature accepted,
        // and a quiet key stream for two seconds is a good "done" signal.
        let backup_settled = status.backup_state == "Enabled";
        let device_verified = status.device_verification == "Verified";
        if backup_settled && device_verified && last_key_at.elapsed() >= Duration::from_secs(2) {
            break;
        }
        if Instant::now() >= deadline {
            warn!("timed out waiting for secrets / key-backup download");
            break;
        }
    }

    key_task.abort();
    keys.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(request: RequestObservation, sas: SasObservation) -> FlowState {
        FlowState {
            request,
            sas,
            ..Default::default()
        }
    }

    #[test]
    fn incoming_request_is_accepted_once() {
        let mut state = state(RequestObservation::Requested, SasObservation::None);
        assert_eq!(state.action(), FlowAction::AcceptRequest);
        state.accepted_request = true;
        assert_eq!(state.action(), FlowAction::Wait);
    }

    #[test]
    fn ready_request_starts_sas_once() {
        let mut state = state(RequestObservation::Ready, SasObservation::None);
        assert_eq!(state.action(), FlowAction::StartSas);
        state.started_sas = true;
        assert_eq!(state.action(), FlowAction::Wait);
    }

    #[test]
    fn own_sas_is_started_when_ready() {
        let mut state = state(RequestObservation::Ready, SasObservation::None);
        state.emoji_shown = true; // unrelated flags must not change the decision
        assert_eq!(state.action(), FlowAction::StartSas);
    }

    #[test]
    fn sas_is_accepted_before_emoji_are_shown() {
        let mut state = state(RequestObservation::Transitioned, SasObservation::Started);
        assert_eq!(state.action(), FlowAction::AcceptSas);
        // Accepting moves the SDK state to `Accepted`.
        state.sas = SasObservation::Accepted;
        assert_eq!(state.action(), FlowAction::Wait);
    }

    #[test]
    fn keys_exchanged_asks_for_confirmation_once() {
        let mut state = state(
            RequestObservation::Transitioned,
            SasObservation::KeysExchanged,
        );
        assert_eq!(state.action(), FlowAction::AskUser);
        state.emoji_shown = true;
        assert_eq!(state.action(), FlowAction::Wait);
        state.confirmed = true;
        assert_eq!(state.action(), FlowAction::WaitForPeer);
    }

    #[test]
    fn peer_confirmation_also_waits_for_done() {
        let state = state(RequestObservation::Transitioned, SasObservation::Confirmed);
        assert_eq!(state.action(), FlowAction::WaitForPeer);
    }

    #[test]
    fn done_wins_over_other_flags() {
        let first = state(RequestObservation::Done, SasObservation::Confirmed);
        assert_eq!(first.action(), FlowAction::Succeeded);
        let second = state(RequestObservation::Transitioned, SasObservation::Done);
        assert_eq!(second.action(), FlowAction::Succeeded);
    }

    #[test]
    fn cancellation_is_failed() {
        assert_eq!(
            state(RequestObservation::Cancelled, SasObservation::None).action(),
            FlowAction::Failed
        );
        assert_eq!(
            state(RequestObservation::Transitioned, SasObservation::Cancelled).action(),
            FlowAction::Failed
        );
    }

    #[test]
    fn emoji_render_one_per_line_with_names() {
        let emojis = [
            SasEmoji {
                symbol: "🐶",
                name: "Dog",
            },
            SasEmoji {
                symbol: "🎩",
                name: "Hat",
            },
            SasEmoji {
                symbol: "🦋",
                name: "Butterfly",
            },
        ];
        let text = render_emoji(&emojis, Some((1234, 5678, 9012)));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 5);
        assert!(lines[0].contains("🐶") && lines[0].contains("Dog"));
        assert!(lines[1].contains("🎩") && lines[1].contains("Hat"));
        assert!(lines[2].contains("🦋") && lines[2].contains("Butterfly"));
        assert!(lines[3].is_empty());
        assert!(lines[4].contains("1234 5678 9012"));
    }

    #[test]
    fn emoji_render_without_decimals() {
        let emojis = [SasEmoji {
            symbol: "🐶",
            name: "Dog",
        }];
        assert_eq!(render_emoji(&emojis, None), " 1.  🐶    Dog\n");
    }

    #[test]
    fn match_answer_accepts_yes_no_and_empty() {
        assert_eq!(parse_match_answer("y"), Some(VerifyDecision::Confirm));
        assert_eq!(parse_match_answer(" YES "), Some(VerifyDecision::Confirm));
        assert_eq!(parse_match_answer("n"), Some(VerifyDecision::Mismatch));
        assert_eq!(parse_match_answer("No"), Some(VerifyDecision::Mismatch));
        assert_eq!(parse_match_answer(""), Some(VerifyDecision::Mismatch));
        assert_eq!(parse_match_answer("maybe"), None);
    }

    #[test]
    fn hints_name_the_actual_fractal_ui() {
        assert!(FRACTAL_HINT.contains("Account Settings"));
        assert!(FRACTAL_HINT.contains("Encryption"));
        assert!(FRACTAL_HINT.contains("Verify…"));
        assert!(FRACTAL_HINT.contains("Compare Emoji"));
        assert!(before_you_start(true).contains("waiting for a verification request"));
        assert!(before_you_start(false).contains("send a verification request"));
    }
}
