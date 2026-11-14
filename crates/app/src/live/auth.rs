//! Beeper email → 6-digit code → Matrix session → recovery code.
//!
//! The email and recovery codes are entered in the app UI (never logged or
//! persisted). Only the resulting Matrix access token + encrypted-store
//! passphrase are stored, exactly like `bl login`.

use std::sync::{Arc, Mutex};

use beeper_lite_core::api::{ApiError, BeeperApi, matrix_login};
use beeper_lite_core::matrix::{build_client, settle_e2ee, unlock_with_recovery_code};
use beeper_lite_core::util::new_device_id;
use beeper_lite_core::{SessionRecord, record_from_login, session};
use matrix_sdk::Client;

use super::proto::{AuthEvent, BackendEvent};
use super::{Shared, begin_session};

enum Step {
    Idle,
    WaitingForCode {
        request: String,
    },
    WaitingForRecovery {
        record: SessionRecord,
        client: Client,
    },
}

pub struct AuthFlow {
    shared: Arc<Shared>,
    step: Mutex<Step>,
}

impl AuthFlow {
    pub fn new(shared: Arc<Shared>) -> Arc<Self> {
        Arc::new(Self {
            shared,
            step: Mutex::new(Step::Idle),
        })
    }

    fn send(&self, event: AuthEvent) {
        let _ = self.shared.tx.send(BackendEvent::Auth(event));
    }

    /// Step 1+2: ask Beeper to email a code.
    pub fn request_code(self: &Arc<Self>, email: String) {
        if !email.contains('@') || email.trim().is_empty() {
            self.send(AuthEvent::Error(
                "Enter the email address on your Beeper account.".into(),
            ));
            return;
        }
        let this = self.clone();
        {
            let mut step = self.step.lock().unwrap();
            *step = Step::Idle;
        }
        self.shared.rt.spawn(async move {
            let api = match BeeperApi::new(this.shared.config.api_base()) {
                Ok(api) => api,
                Err(e) => {
                    this.send(AuthEvent::Error(format!("network setup failed: {e}")));
                    return;
                }
            };
            let request = match api.start_login().await {
                Ok(r) => r,
                Err(e) => {
                    this.send(AuthEvent::Error(format!("Beeper login failed: {e}")));
                    return;
                }
            };
            if let Err(e) = api.request_email(&request, email.trim()).await {
                this.send(AuthEvent::Error(format!("could not send the code: {e}")));
                return;
            }
            *this.step.lock().unwrap() = Step::WaitingForCode { request };
            this.send(AuthEvent::CodeSent);
        });
    }

    /// Step 3: exchange the emailed code for a JWT and a Matrix device.
    pub fn submit_code(self: &Arc<Self>, code: String) {
        let code = code.trim().to_owned();
        let request = {
            let step = self.step.lock().unwrap();
            match &*step {
                Step::WaitingForCode { request } => request.clone(),
                _ => {
                    drop(step);
                    self.send(AuthEvent::Error(
                        "Request a code first, then enter the 6 digits.".into(),
                    ));
                    return;
                }
            }
        };
        if code.len() < 4 {
            self.send(AuthEvent::Error("Enter the 6-digit code.".into()));
            return;
        }
        let this = self.clone();
        self.shared.rt.spawn(async move {
            let api = match BeeperApi::new(this.shared.config.api_base()) {
                Ok(api) => api,
                Err(e) => {
                    this.send(AuthEvent::Error(format!("network setup failed: {e}")));
                    return;
                }
            };
            let token = match api.submit_code(&request, &code).await {
                Ok(token) => token,
                Err(ApiError::CodeRejected { retries }) => {
                    this.send(AuthEvent::CodeRejected(retries));
                    return;
                }
                Err(e) => {
                    this.send(AuthEvent::CodeFailed(format!("{e}")));
                    return;
                }
            };
            let device_id = new_device_id();
            let login = match matrix_login(
                &this.shared.config.homeserver(),
                &token.jwt,
                &device_id,
                "beeper-lite on Linux",
            )
            .await
            {
                Ok(login) => login,
                Err(e) => {
                    this.send(AuthEvent::CodeFailed(format!("Matrix sign-in failed: {e}")));
                    return;
                }
            };
            let record = record_from_login(&this.shared.config, login);
            // A previous (possibly broken/legacy) store must not block the new
            // login; the old store belongs to the replaced session anyway.
            let _ = this.shared.config.remove_stores();
            if let Err(e) = session::save(&this.shared.config, &record).await {
                this.send(AuthEvent::Error(format!(
                    "could not store the session: {e}"
                )));
                return;
            }
            let client = match build_client(&this.shared.config, &record).await {
                Ok(client) => client,
                Err(e) => {
                    this.send(AuthEvent::Error(format!(
                        "could not open the new session: {e}"
                    )));
                    return;
                }
            };
            // Wait for E2EE setup so the recovery hint is real, not Unknown.
            let status = settle_e2ee(&client).await;
            let recovery_enabled = status.recovery_state == "Enabled";
            *this.step.lock().unwrap() = Step::WaitingForRecovery { record, client };
            this.send(AuthEvent::NeedsRecovery { recovery_enabled });
        });
    }

    /// Unlock E2EE with the Beeper recovery code, then open the inbox.
    pub fn submit_recovery(self: &Arc<Self>, code: String) {
        let code = code.trim().to_owned();
        if code.is_empty() {
            self.send(AuthEvent::RecoveryFailed(
                "Enter your recovery code.".into(),
            ));
            return;
        }
        let (record, client) = {
            let step = self.step.lock().unwrap();
            match &*step {
                Step::WaitingForRecovery { record, client } => (record.clone(), client.clone()),
                _ => {
                    drop(step);
                    self.send(AuthEvent::RecoveryFailed(
                        "The account is not waiting for a recovery code.".into(),
                    ));
                    return;
                }
            }
        };
        let this = self.clone();
        self.shared.rt.spawn(async move {
            match unlock_with_recovery_code(&client, &code).await {
                Ok(report) => {
                    let message = if report.device_verified {
                        Some("Recovery code accepted — this device is verified.".to_owned())
                    } else if report.status.recovery_state == "Enabled" {
                        Some("Recovery code accepted.".to_owned())
                    } else {
                        Some("Recovery code accepted, but key backup is not ready yet.".to_owned())
                    };
                    this.send(AuthEvent::RecoveryDone { message });
                    begin_session(this.shared.clone(), record, client).await;
                }
                Err(e) => {
                    this.send(AuthEvent::RecoveryFailed(format!(
                        "That recovery code was not accepted: {e}"
                    )));
                }
            }
        });
    }

    /// Continue without the recovery code: sync still works, old messages may
    /// stay encrypted until the code is entered later.
    pub fn skip_recovery(self: &Arc<Self>) {
        let (record, client) = {
            let step = self.step.lock().unwrap();
            match &*step {
                Step::WaitingForRecovery { record, client } => (record.clone(), client.clone()),
                _ => {
                    drop(step);
                    self.send(AuthEvent::Error(
                        "The account is not waiting for a recovery code.".into(),
                    ));
                    return;
                }
            }
        };
        let this = self.clone();
        this.send(AuthEvent::RecoveryDone {
            message: Some(
                "Continuing without message keys; encrypted history may not open.".into(),
            ),
        });
        self.shared.rt.spawn(async move {
            begin_session(this.shared.clone(), record, client).await;
        });
    }
}
