//! Beeper sign-in for the live backend: email → emailed code → Matrix session
//! → recovery code (or a skip).
//!
//! This is the Rune port of `crates/app/src/live/auth.rs`, driven by
//! [`crate::backend::AuthRequest`] and reporting through
//! [`crate::backend::AuthEvent`]. It runs on [`LiveBackend`]'s tokio runtime, so
//! the UI thread never blocks on Beeper or Matrix.
//!
//! Secrets: the emailed code and the recovery code exist only as arguments to
//! the calls below. They are never logged, printed, kept in the step state or
//! written to disk; only the resulting Matrix access token + store passphrase
//! are stored, exactly like `bl login`. A failed step reports a fixed sentence
//! (never the code, never the server's echo of it).
//!
//! The old session is stopped before its store is replaced: a running Matrix
//! client holds the sqlite store open, and swapping the files under it would
//! corrupt or wedge the new session.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use beeper_lite_core::api::{ApiError, BeeperApi, matrix_login};
use beeper_lite_core::matrix::{build_client, settle_e2ee, unlock_with_recovery_code};
use beeper_lite_core::util::new_device_id;
use beeper_lite_core::{SessionRecord, record_from_login, session};
use matrix_sdk::Client;
use tokio::runtime::Handle;

use crate::backend::{AuthEvent, AuthRequest, BackendEvent};
use crate::live::SessionShared;

/// How the sign-in logs into the homeserver (shown in Element's session list).
const DEVICE_NAME: &str = "beeper-lite on macOS/Linux";

/// Where the sign-in flow currently is. Neither secret is kept here: the request
/// id is public, and a pending recovery owns only the stored record + client.
enum AuthStep {
    Idle,
    WaitingForCode {
        request: String,
    },
    WaitingForRecovery {
        record: SessionRecord,
        client: Client,
    },
}

/// The sign-in state machine for one live backend.
///
/// Held by [`crate::live::LiveBackend`] and cloned into each step's task. One
/// step at a time: a request while another is running is refused with
/// [`AuthEvent::Failed`] instead of racing it.
#[derive(Clone)]
pub(crate) struct AuthFlow {
    rt: Handle,
    shared: SessionShared,
    step: Arc<Mutex<AuthStep>>,
    busy: Arc<AtomicBool>,
}

impl AuthFlow {
    pub(crate) fn new(rt: Handle, shared: SessionShared) -> Self {
        Self {
            rt,
            shared,
            step: Arc::new(Mutex::new(AuthStep::Idle)),
            busy: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Run one step. The outcome (and any later step's outcome) arrives as
    /// [`BackendEvent::Auth`] on the backend's event channel.
    pub(crate) fn handle(&self, request: AuthRequest) {
        match request {
            AuthRequest::Email(email) => self.request_code(email),
            AuthRequest::Code(code) => self.submit_code(code),
            AuthRequest::Recovery(code) => self.submit_recovery(code),
            AuthRequest::SkipRecovery => self.skip_recovery(),
        }
    }

    fn send(&self, event: AuthEvent) {
        self.shared.events.send(BackendEvent::Auth(event));
    }

    fn step(&self) -> MutexGuard<'_, AuthStep> {
        self.step.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Claim the single in-flight slot, or tell the UI a step is already
    /// running. Validation that needs no I/O happens before this.
    fn begin(&self) -> bool {
        match self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => true,
            Err(_) => {
                self.send(AuthEvent::Failed(
                    "A sign-in step is already running — wait for it to finish.".into(),
                ));
                false
            }
        }
    }

    fn finish(&self) {
        self.busy.store(false, Ordering::SeqCst);
    }

    /// Step 1+2: ask Beeper to email a code to this address.
    fn request_code(&self, email: String) {
        let email = email.trim().to_owned();
        if email.is_empty() || !email.contains('@') {
            self.send(AuthEvent::Failed(
                "Enter the email address on your Beeper account.".into(),
            ));
            return;
        }
        if !self.begin() {
            return;
        }
        // A new code invalidates any previous one.
        *self.step() = AuthStep::Idle;
        let this = self.clone();
        self.rt.spawn(async move {
            let api_base = this.shared.config.api_base();
            match request_code_step(&api_base, &email).await {
                Ok(request) => {
                    *this.step() = AuthStep::WaitingForCode { request };
                    this.send(AuthEvent::CodeSent);
                }
                Err(event) => this.send(event),
            }
            this.finish();
        });
    }

    /// Step 3: exchange the emailed code for a JWT and a Matrix device.
    fn submit_code(&self, code: String) {
        let code = code.trim().to_owned();
        let request = match &*self.step() {
            AuthStep::WaitingForCode { request } => request.clone(),
            _ => {
                self.send(AuthEvent::Failed(
                    "Request a code first, then enter the digits Beeper emailed.".into(),
                ));
                return;
            }
        };
        if code.len() < 4 {
            self.send(AuthEvent::Failed("Enter the code Beeper emailed.".into()));
            return;
        }
        if !self.begin() {
            return;
        }
        let this = self.clone();
        self.rt.spawn(async move {
            this.code_step(request, code).await;
            this.finish();
        });
    }

    async fn code_step(&self, request: String, code: String) {
        let jwt = match exchange_code(&self.shared.config.api_base(), &request, &code).await {
            Ok(jwt) => jwt,
            Err(event) => {
                // A rejected code keeps `WaitingForCode`: the next attempt uses
                // the same login request, and Beeper counts the retries.
                self.send(event);
                return;
            }
        };
        let login = match matrix_login(
            &self.shared.config.homeserver(),
            &jwt,
            &new_device_id(),
            DEVICE_NAME,
        )
        .await
        {
            Ok(login) => login,
            Err(e) => {
                self.send(AuthEvent::Failed(format!(
                    "Could not sign in to Beeper's Matrix server: {e:#}"
                )));
                return;
            }
        };
        let record = record_from_login(&self.shared.config, login);
        // Stop the current session before touching the store it holds open,
        // and wait for its tasks to finish: the old store belongs to the
        // session being replaced, so it goes too (a broken or legacy store
        // must not block the new login).
        self.shared.stop_session_and_wait().await;
        let _ = self.shared.config.remove_stores();
        if let Err(e) = session::save(&self.shared.config, &record).await {
            self.send(AuthEvent::Failed(format!(
                "Could not store the new session: {e:#}"
            )));
            return;
        }
        let client = match build_client(&self.shared.config, &record).await {
            Ok(client) => client,
            Err(e) => {
                self.send(AuthEvent::Failed(format!(
                    "Could not open the new session: {e:#}"
                )));
                return;
            }
        };
        // Wait for E2EE setup so the recovery hint is real, not Unknown.
        let status = settle_e2ee(&client).await;
        let recovery_enabled = status.recovery_state == "Enabled";
        *self.step() = AuthStep::WaitingForRecovery { record, client };
        self.send(AuthEvent::NeedsRecovery { recovery_enabled });
    }

    /// Unlock encrypted messages with the Beeper recovery code: for the login
    /// that just completed, or for the session that is already open.
    fn submit_recovery(&self, code: String) {
        let code = code.trim().to_owned();
        if code.is_empty() {
            self.send(AuthEvent::Failed("Enter your recovery code.".into()));
            return;
        }
        let pending = match &*self.step() {
            AuthStep::WaitingForRecovery { record, client } => {
                Some((record.clone(), client.clone()))
            }
            _ => None,
        };
        let open = if pending.is_none() {
            self.shared.client.lock().ok().and_then(|c| c.clone())
        } else {
            None
        };
        if pending.is_none() && open.is_none() {
            self.send(AuthEvent::Failed(
                "Sign in first, then enter your recovery code.".into(),
            ));
            return;
        }
        if !self.begin() {
            return;
        }
        let this = self.clone();
        self.rt.spawn(async move {
            let (client, pending) = match (pending, open) {
                (Some((record, client)), _) => (client, Some(record)),
                (None, Some(client)) => (client, None),
                (None, None) => unreachable!("checked above"),
            };
            match unlock_with_recovery_code(&client, &code).await {
                Ok(report) => {
                    let message = recovery_message(&report);
                    match pending {
                        Some(record) => {
                            // The login that just completed: open its inbox now.
                            *this.step() = AuthStep::Idle;
                            this.send(AuthEvent::SignedIn { message });
                            this.shared.start_session(&this.rt, record, client);
                        }
                        // An already-open session was unlocked in place; it is
                        // already syncing, so do not restart it.
                        None => this.send(AuthEvent::SignedIn { message }),
                    }
                }
                Err(_) => this.send(AuthEvent::Failed(
                    "That recovery code was not accepted — check it and try again.".into(),
                )),
            }
            this.finish();
        });
    }

    /// Continue without the recovery code: sync still works, but encrypted
    /// history may stay unreadable until the code is entered later.
    fn skip_recovery(&self) {
        let pending = match &*self.step() {
            AuthStep::WaitingForRecovery { record, client } => {
                Some((record.clone(), client.clone()))
            }
            _ => None,
        };
        let Some((record, client)) = pending else {
            self.send(AuthEvent::Failed(
                "The account is not waiting for a recovery code.".into(),
            ));
            return;
        };
        if !self.begin() {
            return;
        }
        *self.step() = AuthStep::Idle;
        self.send(AuthEvent::SignedIn {
            message: Some(
                "Signed in — encrypted history may not open until you enter your recovery code."
                    .into(),
            ),
        });
        self.shared.start_session(&self.rt, record, client);
        self.finish();
    }
}

/// The confirmation the sheet shows after a successful unlock.
fn recovery_message(report: &beeper_lite_core::matrix::UnlockReport) -> Option<String> {
    if report.device_verified {
        Some("Recovery code accepted — this device is verified.".to_owned())
    } else if report.status.recovery_state == "Enabled" {
        Some("Recovery code accepted.".to_owned())
    } else {
        Some("Recovery code accepted, but key backup is not ready yet.".to_owned())
    }
}

/// Step 1+2 against one API base: create a login request, then ask Beeper to
/// email the code. Returns the request id the code step needs.
async fn request_code_step(api_base: &str, email: &str) -> Result<String, AuthEvent> {
    let api = BeeperApi::new(api_base)
        .map_err(|e| AuthEvent::Failed(format!("Could not reach Beeper: {e:#}")))?;
    let request = api
        .start_login()
        .await
        .map_err(|e| AuthEvent::Failed(format!("Could not start the Beeper sign-in: {e:#}")))?;
    api.request_email(&request, email)
        .await
        .map_err(|e| AuthEvent::Failed(format!("Could not send the code: {e:#}")))?;
    Ok(request)
}

/// Step 3's first half: exchange the emailed code for a Beeper JWT. A wrong code
/// is reported as [`AuthEvent::CodeRejected`] with Beeper's own retry count.
async fn exchange_code(api_base: &str, request: &str, code: &str) -> Result<String, AuthEvent> {
    let api = BeeperApi::new(api_base)
        .map_err(|e| AuthEvent::Failed(format!("Could not reach Beeper: {e:#}")))?;
    match api.submit_code(request, code).await {
        Ok(token) => Ok(token.jwt),
        Err(ApiError::CodeRejected { retries }) => Err(AuthEvent::CodeRejected {
            retries: Some(retries),
        }),
        Err(e) => Err(AuthEvent::Failed(format!(
            "Beeper refused the sign-in: {e:#}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// The email step against a local fake Beeper API: two requests, in order,
    /// and the request id handed to the code step. Nothing leaves the machine.
    #[tokio::test]
    async fn the_email_step_returns_the_login_request_id() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/user/login"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "request": "req-1" })),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/user/login/email"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let request = request_code_step(&server.uri(), "user@example.com")
            .await
            .expect("the email step succeeds");
        assert_eq!(request, "req-1");
    }

    /// A wrong code is not a dead end: the retry count is passed through so the
    /// sheet can say how many attempts Beeper will still accept.
    #[tokio::test]
    async fn a_wrong_code_reports_beeper_retries() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/user/login/response"))
            .respond_with(
                ResponseTemplate::new(403)
                    .set_body_json(serde_json::json!({"error": "invalid code", "retries": 2})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let event = exchange_code(&server.uri(), "req-1", "000000")
            .await
            .expect_err("403 is a rejected code");
        assert_eq!(
            event,
            AuthEvent::CodeRejected {
                retries: Some("2".to_owned())
            }
        );
    }

    /// The accepted-code half of step 3: the JWT is what `matrix_login` needs.
    #[tokio::test]
    async fn an_accepted_code_returns_the_jwt() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/user/login/response"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"token": "jwt-value"})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let jwt = exchange_code(&server.uri(), "req-1", "123456")
            .await
            .expect("the code is accepted");
        assert_eq!(jwt, "jwt-value");
    }

    fn flow() -> (
        AuthFlow,
        tokio::runtime::Runtime,
        std::sync::mpsc::Receiver<BackendEvent>,
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let (shared, rx) = SessionShared::test_fixture("example.invalid");
        let flow = AuthFlow::new(rt.handle().clone(), shared);
        (flow, rt, rx)
    }

    fn next_auth(rx: &std::sync::mpsc::Receiver<BackendEvent>) -> AuthEvent {
        match rx.recv().expect("an auth event") {
            BackendEvent::Auth(event) => event,
            other => panic!("expected an auth event, got {other:?}"),
        }
    }

    /// Validation is local: no network, and the sheet stays on the email step.
    #[test]
    fn an_invalid_email_fails_without_a_request() {
        let (flow, _rt, rx) = flow();
        flow.handle(AuthRequest::Email("not-an-email".into()));
        assert_eq!(
            next_auth(&rx),
            AuthEvent::Failed("Enter the email address on your Beeper account.".into())
        );
    }

    /// A code with no request behind it is refused locally, so the UI can point
    /// at the right step instead of showing a network error.
    #[test]
    fn a_code_before_an_email_is_refused() {
        let (flow, _rt, rx) = flow();
        flow.handle(AuthRequest::Code("123456".into()));
        assert_eq!(
            next_auth(&rx),
            AuthEvent::Failed("Request a code first, then enter the digits Beeper emailed.".into())
        );
    }

    /// Unlocking with no pending login and no open session is refused locally.
    #[test]
    fn recovery_without_a_session_is_refused() {
        let (flow, _rt, rx) = flow();
        flow.handle(AuthRequest::Recovery("recovery-code".into()));
        assert_eq!(
            next_auth(&rx),
            AuthEvent::Failed("Sign in first, then enter your recovery code.".into())
        );
    }

    /// Skipping is only meaningful for a login that is waiting for the code.
    #[test]
    fn skip_without_a_pending_login_is_refused() {
        let (flow, _rt, rx) = flow();
        flow.handle(AuthRequest::SkipRecovery);
        assert_eq!(
            next_auth(&rx),
            AuthEvent::Failed("The account is not waiting for a recovery code.".into())
        );
    }
}
