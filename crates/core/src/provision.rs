//! bridgev2 provisioning login flows, as a UI-agnostic step machine.
//!
//! The wire protocol is documented in `docs/research/02-beeper-protocol.md`
//! §2.4: `GET /v3/login/flows`, `POST /v3/login/start/{flow}`, then
//! `POST /v3/login/step/{login}/{step}/{type}` for every step until `complete`.
//!
//! [`Provisioning`] is the HTTP boundary. This crate ships a deterministic
//! [`MockProvisioner`] (used by the app's mock backend and by the tests) and,
//! behind the default-off `live-send` feature, a real HTTP client.
//!
//! Everything here is read-only by default: the real client only exists when
//! the `live-send` feature is enabled, because starting a login mutates the
//! live account (it creates a bridge login).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// bridgev2 login processes time out after 30 minutes.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginFlow {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

impl LoginFlow {
    /// A network label suitable for a flow-choice button.
    pub fn display_name(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepType {
    UserInput,
    Cookies,
    DisplayAndWait,
    Webauthn,
    ClientHttp,
    Complete,
}

impl StepType {
    pub fn as_str(self) -> &'static str {
        match self {
            StepType::UserInput => "user_input",
            StepType::Cookies => "cookies",
            StepType::DisplayAndWait => "display_and_wait",
            StepType::Webauthn => "webauthn",
            StepType::ClientHttp => "client_http",
            StepType::Complete => "complete",
        }
    }
}

/// Upper-case comparison for the state machines in the wild.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputField {
    pub id: String,
    #[serde(default, rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default, rename = "initialValue")]
    pub initial_value: String,
    #[serde(default)]
    pub optional: bool,
}

impl InputField {
    fn ty(&self) -> &str {
        if self.field_type.is_empty() {
            "text"
        } else {
            self.field_type.as_str()
        }
    }

    pub fn is_password(&self) -> bool {
        matches!(self.ty(), "password" | "secret")
    }

    pub fn is_phone(&self) -> bool {
        matches!(self.ty(), "phone" | "tel" | "telephone")
    }

    pub fn is_numeric_code(&self) -> bool {
        matches!(
            self.ty(),
            "code" | "2fa" | "totp" | "otp" | "pin" | "verification_code"
        )
    }

    pub fn is_email(&self) -> bool {
        matches!(self.ty(), "email")
    }

    /// The label to show above the entry when the bridge sent none.
    pub fn effective_label(&self) -> String {
        if !self.label.trim().is_empty() {
            return self.label.clone();
        }
        if self.is_password() {
            return "Password".into();
        }
        if self.is_phone() {
            return "Phone number".into();
        }
        if self.is_numeric_code() {
            return "Verification code".into();
        }
        if self.is_email() {
            return "Email".into();
        }
        self.id.clone()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInput {
    #[serde(default)]
    pub fields: Vec<InputField>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieField {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub optional: bool,
}

impl CookieField {
    pub fn kind(&self) -> &str {
        if self.field_type.is_empty() {
            "cookie"
        } else {
            self.field_type.as_str()
        }
    }

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookies {
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "expectedFinalURLRegex")]
    pub expected_final_url_regex: String,
    #[serde(default, rename = "extractJS")]
    pub extract_js: String,
    #[serde(default, rename = "userAgent")]
    pub user_agent: String,
    #[serde(default)]
    pub fields: Vec<CookieField>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayKind {
    Qr,
    Code,
    Emoji,
    #[default]
    Nothing,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayAndWait {
    #[serde(default, rename = "type")]
    pub display_type: DisplayKind,
    #[serde(default)]
    pub data: String,
    #[serde(default, rename = "imageURL")]
    pub image_url: Option<String>,
}

impl DisplayAndWait {
    /// The QR payload, if this is a QR step.
    pub fn qr_payload(&self) -> Option<&str> {
        (self.display_type == DisplayKind::Qr && !self.data.is_empty())
            .then_some(self.data.as_str())
    }

    /// Pairing code, if this step shows one (WhatsApp / Signal style).
    pub fn pairing_code(&self) -> Option<&str> {
        (self.display_type == DisplayKind::Code && !self.data.is_empty())
            .then_some(self.data.as_str())
    }

    /// Emoji verification payload.
    pub fn emoji(&self) -> Option<&str> {
        (self.display_type == DisplayKind::Emoji && !self.data.is_empty())
            .then_some(self.data.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompleteInfo {
    #[serde(default)]
    pub login_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default, rename = "remote_id")]
    pub remote_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionErrorInfo {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionStep {
    #[serde(default)]
    pub login_id: String,
    #[serde(default)]
    pub step_id: String,
    #[serde(default)]
    pub txn_id: String,
    #[serde(rename = "type")]
    pub step_type: StepType,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub user_input: Option<UserInput>,
    #[serde(default)]
    pub cookies: Option<Cookies>,
    #[serde(default, rename = "display_and_wait")]
    pub display_and_wait: Option<DisplayAndWait>,
    #[serde(default)]
    pub complete: Option<CompleteInfo>,
    #[serde(default)]
    pub error: Option<ProvisionErrorInfo>,
}

impl Default for ProvisionStep {
    fn default() -> Self {
        Self {
            login_id: String::new(),
            step_id: String::new(),
            txn_id: String::new(),
            step_type: StepType::Complete,
            instructions: String::new(),
            user_input: None,
            cookies: None,
            display_and_wait: None,
            complete: None,
            error: None,
        }
    }
}

impl ProvisionStep {
    pub fn is_complete(&self) -> bool {
        self.step_type == StepType::Complete && self.error.is_none()
    }

    pub fn is_error(&self) -> bool {
        self.error.is_some()
    }

    /// Short human description used in the wizard header / tests.
    pub fn summary(&self) -> String {
        if let Some(err) = &self.error {
            return if err.message.is_empty() {
                format!("Login failed ({})", err.code)
            } else {
                err.message.clone()
            };
        }
        match self.step_type {
            StepType::UserInput => self
                .user_input
                .as_ref()
                .map(|u| format!("{} field(s)", u.fields.len()))
                .unwrap_or_default(),
            StepType::Cookies => "Cookies".into(),
            StepType::DisplayAndWait => self
                .display_and_wait
                .as_ref()
                .map(|d| format!("{:?}", d.display_type))
                .unwrap_or_default(),
            StepType::Complete => "Complete".into(),
            other => other.as_str().to_owned(),
        }
    }
}

// ---------------------------------------------------------------------------
// Errors + the HTTP boundary
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ProvisioningError {
    #[error("network error: {0}")]
    Http(String),
    #[error("not logged in: {0}")]
    NotAuthorized(String),
    #[error("too many logins on this network")]
    TooManyLogins,
    #[error("login was cancelled")]
    Cancelled,
    #[error("login timed out")]
    TimedOut,
    #[error("login already finished")]
    AlreadyFinished,
    #[error("login not found")]
    NotFound,
    #[error("provisioning protocol error: {0}")]
    Protocol(String),
}

/// The provisioner for one bridge network.
///
/// Implementations are synchronous: the wizard calls them from the GTK thread
/// (the mock is instant; the real client can block for a round-trip and is
/// only reachable with `live-send` enabled).
pub trait Provisioning {
    /// `login/flows` for a bridge network key (`whatsapp`, `signal`, …).
    fn flows(&self, network: &str) -> Result<Vec<LoginFlow>, ProvisioningError>;

    /// `login/start/{flow}`; `existing_login` re-binds a broken login.
    fn start(
        &self,
        network: &str,
        flow: &str,
        existing_login: Option<&str>,
    ) -> Result<ProvisionStep, ProvisioningError>;

    /// Submit a `user_input` step and return the next step.
    fn submit_user_input(
        &self,
        step: &ProvisionStep,
        values: &BTreeMap<String, String>,
    ) -> Result<ProvisionStep, ProvisioningError>;

    /// Submit a `cookies` step and return the next step.
    fn submit_cookies(
        &self,
        step: &ProvisionStep,
        values: &BTreeMap<String, String>,
    ) -> Result<ProvisionStep, ProvisioningError>;

    /// Poll a `display_and_wait` step; the bridge advances when the user scans.
    fn poll(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError>;

    /// Go back one step inside the login process.
    fn cancel_step(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError>;

    /// Abort the whole login process.
    fn cancel(&self, login_id: &str) -> Result<(), ProvisioningError>;
}

// ---------------------------------------------------------------------------
// The step machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    WaitingForInput,
    WaitingForCookies,
    WaitingForDisplay,
    Complete,
    Cancelled,
    Failed,
}

impl SessionStatus {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            SessionStatus::Complete | SessionStatus::Cancelled | SessionStatus::Failed
        )
    }

    /// Desktop API-shaped status name (`waiting_for_input`, …), useful in logs.
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::WaitingForInput => "waiting_for_input",
            SessionStatus::WaitingForCookies => "waiting_for_cookies",
            SessionStatus::WaitingForDisplay => "waiting_for_display",
            SessionStatus::Complete => "complete",
            SessionStatus::Cancelled => "cancelled",
            SessionStatus::Failed => "failed",
        }
    }
}

/// A login in progress: the current step plus its 30-minute deadline.
///
/// The UI polls [`LoginSession::poll`] while displaying a QR code and calls
/// [`LoginSession::submit`] for forms. [`LoginSession::timed_out`] implements
/// bridgev2's 30-minute process timeout (the bridge itself would then return
/// `FI.MAU.BRIDGE.LOGIN_TIMED_OUT`).
pub struct LoginSession {
    pub network: String,
    pub flow: String,
    pub login_id: String,
    pub step: ProvisionStep,
    pub history: Vec<ProvisionStep>,
    pub started: Instant,
    pub timeout: Duration,
    pub status: SessionStatus,
}

impl LoginSession {
    pub fn start(
        provisioner: &dyn Provisioning,
        network: &str,
        flow: &str,
        existing_login: Option<&str>,
    ) -> Result<Self, ProvisioningError> {
        let step = provisioner.start(network, flow, existing_login)?;
        Ok(Self::with_step(network, flow, step))
    }

    pub fn with_step(network: &str, flow: &str, step: ProvisionStep) -> Self {
        let mut session = Self {
            network: network.to_owned(),
            flow: flow.to_owned(),
            login_id: step.login_id.clone(),
            status: status_for(&step),
            step,
            history: Vec::new(),
            started: Instant::now(),
            timeout: LOGIN_TIMEOUT,
        };
        if session.login_id.is_empty() {
            session.login_id = session.step.login_id.clone();
        }
        session
    }

    /// Override the deadline (tests use a zero/short timeout).
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn remaining_at(&self, now: Instant) -> Duration {
        self.timeout
            .saturating_sub(now.saturating_duration_since(self.started))
    }

    /// bridgev2 times a login process out after 30 minutes.
    pub fn timed_out_at(&self, now: Instant) -> bool {
        !self.status.is_terminal() && now.saturating_duration_since(self.started) >= self.timeout
    }

    pub fn timed_out(&self) -> bool {
        self.timed_out_at(Instant::now())
    }

    /// Mark the session timed out; returns true if it changed state.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.timed_out_at(now) {
            self.status = SessionStatus::Failed;
            self.step.error = Some(ProvisionErrorInfo {
                code: "FI.MAU.BRIDGE.LOGIN_TIMED_OUT".into(),
                message: "This login took too long and expired. Start again to reconnect.".into(),
            });
            true
        } else {
            false
        }
    }

    fn advance(&mut self, next: ProvisionStep) {
        self.history.push(std::mem::take(&mut self.step));
        self.step = next;
        if self.login_id.is_empty() {
            self.login_id = self.step.login_id.clone();
        }
        self.status = status_for(&self.step);
    }

    pub fn submit(
        &mut self,
        provisioner: &dyn Provisioning,
        values: &BTreeMap<String, String>,
    ) -> Result<&ProvisionStep, ProvisioningError> {
        if self.status.is_terminal() {
            return Err(ProvisioningError::AlreadyFinished);
        }
        if self.timed_out() {
            self.expire(Instant::now());
            return Err(ProvisioningError::TimedOut);
        }
        let next = match self.step.step_type {
            StepType::UserInput => provisioner.submit_user_input(&self.step, values)?,
            StepType::Cookies => provisioner.submit_cookies(&self.step, values)?,
            StepType::DisplayAndWait => provisioner.poll(&self.step)?,
            StepType::Complete => return Err(ProvisioningError::AlreadyFinished),
            other => {
                return Err(ProvisioningError::Protocol(format!(
                    "step type {} cannot be submitted",
                    other.as_str()
                )));
            }
        };
        self.advance(next);
        Ok(&self.step)
    }

    /// Poll a `display_and_wait` step. Safe to call for other step types (no-op).
    pub fn poll(
        &mut self,
        provisioner: &dyn Provisioning,
    ) -> Result<&ProvisionStep, ProvisioningError> {
        if self.status.is_terminal() {
            return Ok(&self.step);
        }
        if self.timed_out() {
            self.expire(Instant::now());
            return Err(ProvisioningError::TimedOut);
        }
        if self.step.step_type != StepType::DisplayAndWait {
            return Ok(&self.step);
        }
        let next = provisioner.poll(&self.step)?;
        if next != self.step {
            self.advance(next);
        }
        Ok(&self.step)
    }

    /// "Back" inside a login process: return to the previous step.
    pub fn back(
        &mut self,
        provisioner: &dyn Provisioning,
    ) -> Result<&ProvisionStep, ProvisioningError> {
        if let Some(previous) = self.history.pop() {
            // Ask the bridge to cancel the step we are leaving too.
            let _ = provisioner.cancel_step(&self.step);
            self.step = previous;
            self.status = status_for(&self.step);
            return Ok(&self.step);
        }
        let next = provisioner.cancel_step(&self.step)?;
        self.step = next;
        self.status = status_for(&self.step);
        Ok(&self.step)
    }

    pub fn cancel(&mut self, provisioner: &dyn Provisioning) -> Result<(), ProvisioningError> {
        if self.login_id.is_empty() {
            self.status = SessionStatus::Cancelled;
            return Ok(());
        }
        provisioner.cancel(&self.login_id)?;
        self.status = SessionStatus::Cancelled;
        Ok(())
    }

    /// UI label for the current step.
    pub fn status_label(&self) -> String {
        match self.status {
            SessionStatus::Complete => "Connected".into(),
            SessionStatus::Cancelled => "Cancelled".into(),
            SessionStatus::Failed => self
                .step
                .error
                .as_ref()
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "Login failed".into()),
            SessionStatus::WaitingForInput => "Waiting for your details".into(),
            SessionStatus::WaitingForCookies => "Waiting for cookies".into(),
            SessionStatus::WaitingForDisplay => "Waiting for your phone".into(),
        }
    }
}

fn status_for(step: &ProvisionStep) -> SessionStatus {
    if step.error.is_some() {
        return SessionStatus::Failed;
    }
    match step.step_type {
        StepType::Complete => SessionStatus::Complete,
        StepType::UserInput => SessionStatus::WaitingForInput,
        StepType::Cookies => SessionStatus::WaitingForCookies,
        StepType::DisplayAndWait => SessionStatus::WaitingForDisplay,
        _ => SessionStatus::Failed,
    }
}

/// Best-effort mapping of bridgev2 error codes from an HTTP status/body.
pub fn map_error_code(status: u16, code: &str, message: &str) -> ProvisioningError {
    match code {
        "FI.MAU.BRIDGE.TOO_MANY_LOGINS" => ProvisioningError::TooManyLogins,
        "FI.MAU.BRIDGE.LOGIN_CANCELLED" => ProvisioningError::Cancelled,
        "FI.MAU.BRIDGE.LOGIN_TIMED_OUT" => ProvisioningError::TimedOut,
        "FI.MAU.BRIDGE.LOGIN_ALREADY_FINISHED" => ProvisioningError::AlreadyFinished,
        "M_NOT_FOUND" => ProvisioningError::NotFound,
        _ if status == 401 || status == 403 => {
            let detail = if message.is_empty() { code } else { message };
            ProvisioningError::NotAuthorized(detail.to_owned())
        }
        _ => ProvisioningError::Http(if message.is_empty() {
            format!("HTTP {status} ({code})")
        } else {
            message.to_owned()
        }),
    }
}

// ---------------------------------------------------------------------------
// Mock provisioner (deterministic, no network)
// ---------------------------------------------------------------------------

/// Network keys in the order the wizard lists them.
pub const WIZARD_NETWORKS: &[&str] = &[
    "whatsapp",
    "signal",
    "gmessages",
    "imessage",
    "telegram",
    "discord",
    "slack",
];

pub fn network_label(network: &str) -> String {
    crate::bridges::network_display_name(network)
}

struct MockLogin {
    steps: Vec<ProvisionStep>,
    index: usize,
    polls: u32,
    cancelled: bool,
}

/// Deterministic provisioning server used by beeper-lite's mock backend and
/// by the step-machine tests. Each network/flow has a small scripted sequence
/// covering the real step types (QR + pairing code for WhatsApp, QR for Signal
/// and Google Messages, Apple ID + 2FA for iMessage, cookies for Slack).
#[derive(Default)]
pub struct MockProvisioner {
    logins: std::sync::Mutex<std::collections::HashMap<String, MockLogin>>,
    next: std::sync::atomic::AtomicU64,
}

impl MockProvisioner {
    pub fn new() -> Self {
        Self::default()
    }

    fn login_id(&self) -> String {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("mock-login-{n}")
    }

    /// Deterministic script for a network/flow pair.
    pub fn script(network: &str, flow: &str) -> Vec<ProvisionStep> {
        let step = |kind: StepType,
                    step_id: &str,
                    instructions: &str,
                    user_input: Option<UserInput>,
                    cookies: Option<Cookies>,
                    display: Option<DisplayAndWait>| ProvisionStep {
            login_id: String::new(),
            step_id: step_id.into(),
            txn_id: format!("txn-{step_id}"),
            step_type: kind,
            instructions: instructions.into(),
            user_input,
            cookies,
            display_and_wait: display,
            complete: None,
            error: None,
        };
        let complete = |step_id: &str| ProvisionStep {
            step_type: StepType::Complete,
            step_id: step_id.into(),
            instructions: "You're connected.".into(),
            complete: Some(CompleteInfo {
                login_id: "mock-login".into(),
                remote_id: "mock-remote".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        match (network, flow) {
            ("whatsapp", "pairing") => vec![
                step(
                    StepType::UserInput,
                    "fi.mau.whatsapp.phone",
                    "Enter the phone number WhatsApp should call.",
                    Some(UserInput {
                        fields: vec![InputField {
                            id: "phone".into(),
                            field_type: "phone".into(),
                            label: "Phone number".into(),
                            placeholder: "+1 415 555 0100".into(),
                            ..Default::default()
                        }],
                    }),
                    None,
                    None,
                ),
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.whatsapp.pairing",
                    "On your phone open WhatsApp → Linked devices → Link with phone number.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Code,
                        data: "ABCD-EFGH".into(),
                        image_url: None,
                    }),
                ),
                complete("fi.mau.whatsapp.complete"),
            ],
            ("whatsapp", _) => vec![
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.whatsapp.qr",
                    "Scan this QR code with WhatsApp on your phone.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Qr,
                        data: "https://wa.me/qr/BEEPERLITE-DEMO-TOKEN".into(),
                        image_url: None,
                    }),
                ),
                step(
                    StepType::UserInput,
                    "fi.mau.whatsapp.2fa",
                    "Two-step verification is on. Enter the 6-digit code from your phone.",
                    Some(UserInput {
                        fields: vec![InputField {
                            id: "code".into(),
                            field_type: "2fa".into(),
                            label: "Two-step verification code".into(),
                            placeholder: "123456".into(),
                            ..Default::default()
                        }],
                    }),
                    None,
                    None,
                ),
                complete("fi.mau.whatsapp.complete"),
            ],
            ("signal", _) => vec![
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.signal.qr",
                    "Open Signal → Settings → Linked devices → Link new device.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Qr,
                        data: "sgnl://linkdevice?uuid=BEEPERLITE-SIGNAL-DEMO".into(),
                        image_url: None,
                    }),
                ),
                complete("fi.mau.signal.complete"),
            ],
            ("gmessages", _) => vec![
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.gmessages.qr",
                    "On your Android phone open Google Messages → Device pairing and scan this code.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Qr,
                        data: "https://messages.google.com/web/pairing?token=BEEPERLITE-GM-DEMO"
                            .into(),
                        image_url: None,
                    }),
                ),
                complete("fi.mau.gmessages.complete"),
            ],
            ("imessage", _) => vec![
                step(
                    StepType::UserInput,
                    "fi.mau.imessage.apple_id",
                    "Sign in with the Apple ID that iMessage uses.",
                    Some(UserInput {
                        fields: vec![
                            InputField {
                                id: "apple_id".into(),
                                field_type: "email".into(),
                                label: "Apple ID".into(),
                                placeholder: "you@example.com".into(),
                                ..Default::default()
                            },
                            InputField {
                                id: "password".into(),
                                field_type: "password".into(),
                                label: "Password".into(),
                                ..Default::default()
                            },
                        ],
                    }),
                    None,
                    None,
                ),
                step(
                    StepType::UserInput,
                    "fi.mau.imessage.2fa",
                    "Apple sent a 6-digit code to your devices.",
                    Some(UserInput {
                        fields: vec![InputField {
                            id: "code".into(),
                            field_type: "2fa".into(),
                            label: "Verification code".into(),
                            placeholder: "123456".into(),
                            ..Default::default()
                        }],
                    }),
                    None,
                    None,
                ),
                complete("fi.mau.imessage.complete"),
            ],
            ("slack", _) => vec![
                step(
                    StepType::UserInput,
                    "fi.mau.slack.workspace",
                    "Sign in to your Slack workspace.",
                    Some(UserInput {
                        fields: vec![
                            InputField {
                                id: "workspace".into(),
                                field_type: "text".into(),
                                label: "Workspace URL".into(),
                                placeholder: "your-team.slack.com".into(),
                                ..Default::default()
                            },
                            InputField {
                                id: "email".into(),
                                field_type: "email".into(),
                                label: "Email".into(),
                                ..Default::default()
                            },
                        ],
                    }),
                    None,
                    None,
                ),
                step(
                    StepType::Cookies,
                    "fi.mau.slack.cookies",
                    "Beeper reads your Slack session cookies after signing in in a browser.",
                    None,
                    Some(Cookies {
                        url: "https://app.slack.com/client".into(),
                        expected_final_url_regex: "^https://app\\.slack\\.com/".into(),
                        extract_js: String::new(),
                        user_agent: "Mozilla/5.0 (beeper-lite)".into(),
                        fields: vec![
                            CookieField {
                                id: "d".into(),
                                name: "d".into(),
                                field_type: "cookie".into(),
                                optional: false,
                            },
                            CookieField {
                                id: "d-s".into(),
                                name: "d-s".into(),
                                field_type: "cookie".into(),
                                optional: false,
                            },
                        ],
                    }),
                    None,
                ),
                complete("fi.mau.slack.complete"),
            ],
            ("telegram", _) => vec![
                step(
                    StepType::UserInput,
                    "fi.mau.telegram.phone",
                    "Enter your Telegram phone number.",
                    Some(UserInput {
                        fields: vec![InputField {
                            id: "phone".into(),
                            field_type: "phone".into(),
                            label: "Phone number".into(),
                            placeholder: "+1 415 555 0100".into(),
                            ..Default::default()
                        }],
                    }),
                    None,
                    None,
                ),
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.telegram.code",
                    "Telegram sent a login code. Enter it in the app.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Code,
                        data: "12345".into(),
                        image_url: None,
                    }),
                ),
                complete("fi.mau.telegram.complete"),
            ],
            ("discord", _) => vec![
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.discord.qr",
                    "Scan with Discord on your phone.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Qr,
                        data: "https://discord.com/ra/BEEPERLITE-DEMO".into(),
                        image_url: None,
                    }),
                ),
                complete("fi.mau.discord.complete"),
            ],
            _ => vec![
                step(
                    StepType::DisplayAndWait,
                    "fi.mau.generic.qr",
                    "Scan this QR code with the app on your phone.",
                    None,
                    None,
                    Some(DisplayAndWait {
                        display_type: DisplayKind::Qr,
                        data: format!("https://example.invalid/login/{network}"),
                        image_url: None,
                    }),
                ),
                complete("fi.mau.generic.complete"),
            ],
        }
    }

    fn flows_for(network: &str) -> Vec<LoginFlow> {
        let label = network_label(network);
        match network {
            "whatsapp" => vec![
                LoginFlow {
                    id: "qr".into(),
                    name: "Scan QR code".into(),
                    description: "Link WhatsApp by scanning a code with your phone.".into(),
                },
                LoginFlow {
                    id: "pairing".into(),
                    name: "Use phone number".into(),
                    description: "Enter your number and type an 8-character code on your phone."
                        .into(),
                },
            ],
            _ => vec![LoginFlow {
                id: "default".into(),
                name: match network {
                    "imessage" => "Sign in with Apple ID".into(),
                    "slack" => "Sign in with cookies".into(),
                    _ => format!("Connect {label}"),
                },
                description: format!("Start the {label} login."),
            }],
        }
    }
}

impl Provisioning for MockProvisioner {
    fn flows(&self, network: &str) -> Result<Vec<LoginFlow>, ProvisioningError> {
        Ok(Self::flows_for(network))
    }

    fn start(
        &self,
        network: &str,
        flow: &str,
        existing_login: Option<&str>,
    ) -> Result<ProvisionStep, ProvisioningError> {
        let login_id = existing_login
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.login_id());
        let mut steps = Self::script(network, flow);
        for step in &mut steps {
            step.login_id = login_id.clone();
        }
        let first = steps[0].clone();
        self.logins.lock().unwrap().insert(
            login_id.clone(),
            MockLogin {
                steps,
                index: 0,
                polls: 0,
                cancelled: false,
            },
        );
        Ok(first)
    }

    fn submit_user_input(
        &self,
        step: &ProvisionStep,
        values: &BTreeMap<String, String>,
    ) -> Result<ProvisionStep, ProvisioningError> {
        if step.step_type != StepType::UserInput {
            return Err(ProvisioningError::Protocol("not a user_input step".into()));
        }
        let fields = step
            .user_input
            .as_ref()
            .map(|u| u.fields.as_slice())
            .unwrap_or_default();
        for field in fields {
            if !field.optional && values.get(&field.id).is_none_or(|v| v.trim().is_empty()) {
                return Err(ProvisioningError::Protocol(format!(
                    "field {} is required",
                    field.effective_label()
                )));
            }
        }
        let mut logins = self.logins.lock().unwrap();
        let login = logins
            .get_mut(&step.login_id)
            .ok_or(ProvisioningError::NotFound)?;
        if login.cancelled {
            return Err(ProvisioningError::Cancelled);
        }
        login.index = (login.index + 1).min(login.steps.len() - 1);
        Ok(login.steps[login.index].clone())
    }

    fn submit_cookies(
        &self,
        step: &ProvisionStep,
        values: &BTreeMap<String, String>,
    ) -> Result<ProvisionStep, ProvisioningError> {
        if step.step_type != StepType::Cookies {
            return Err(ProvisioningError::Protocol("not a cookies step".into()));
        }
        let fields = step
            .cookies
            .as_ref()
            .map(|c| c.fields.as_slice())
            .unwrap_or_default();
        for field in fields {
            if !field.optional && values.get(&field.id).is_none_or(|v| v.trim().is_empty()) {
                return Err(ProvisioningError::Protocol(format!(
                    "cookie {} is required",
                    field.display_name()
                )));
            }
        }
        let mut logins = self.logins.lock().unwrap();
        let login = logins
            .get_mut(&step.login_id)
            .ok_or(ProvisioningError::NotFound)?;
        if login.cancelled {
            return Err(ProvisioningError::Cancelled);
        }
        login.index = (login.index + 1).min(login.steps.len() - 1);
        Ok(login.steps[login.index].clone())
    }

    fn poll(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError> {
        if step.step_type != StepType::DisplayAndWait {
            return Err(ProvisioningError::Protocol(
                "not a display_and_wait step".into(),
            ));
        }
        let mut logins = self.logins.lock().unwrap();
        let login = logins
            .get_mut(&step.login_id)
            .ok_or(ProvisioningError::NotFound)?;
        if login.cancelled {
            return Err(ProvisioningError::Cancelled);
        }
        login.polls += 1;
        // Two polls (the wizard polls every two seconds) simulate the scan.
        if login.polls >= 2 {
            login.index = (login.index + 1).min(login.steps.len() - 1);
            login.polls = 0;
        }
        Ok(login.steps[login.index].clone())
    }

    fn cancel_step(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError> {
        let mut logins = self.logins.lock().unwrap();
        let login = logins
            .get_mut(&step.login_id)
            .ok_or(ProvisioningError::NotFound)?;
        login.index = login.index.saturating_sub(1);
        Ok(login.steps[login.index].clone())
    }

    fn cancel(&self, login_id: &str) -> Result<(), ProvisioningError> {
        let mut logins = self.logins.lock().unwrap();
        let login = logins
            .get_mut(login_id)
            .ok_or(ProvisioningError::NotFound)?;
        login.cancelled = true;
        Ok(())
    }
}

#[cfg(feature = "live-send")]
pub use http::HttpProvisioner;

#[cfg(feature = "live-send")]
mod http {
    //! Real bridgev2 provisioning client. Compiled only with `live-send`
    //! because starting a login writes to the live account.

    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct FlowsResponse {
        #[serde(default)]
        flows: Vec<LoginFlow>,
    }

    pub struct HttpProvisioner {
        base: String,
        token: String,
        rt: tokio::runtime::Runtime,
        client: reqwest::Client,
    }

    impl HttpProvisioner {
        /// `base` is the bridge provisioning root, e.g.
        /// `https://api.beeper.com/_matrix/provision` or an appservice URL.
        pub fn new(base: impl Into<String>, token: impl Into<String>) -> anyhow::Result<Self> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            Ok(Self {
                base: base.into().trim_end_matches('/').to_owned(),
                token: token.into(),
                rt,
                client: reqwest::Client::new(),
            })
        }

        fn call(
            &self,
            method: reqwest::Method,
            path: &str,
            body: Option<serde_json::Value>,
        ) -> Result<serde_json::Value, ProvisioningError> {
            let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
            let token = self.token.clone();
            let client = self.client.clone();
            self.rt.block_on(async move {
                let mut req = client
                    .request(method, url)
                    .header("Authorization", format!("Bearer {token}"))
                    .header("Accept", "application/json");
                if let Some(body) = body {
                    req = req.json(&body);
                }
                let res = req
                    .send()
                    .await
                    .map_err(|e| ProvisioningError::Http(e.to_string()))?;
                let status = res.status().as_u16();
                let value: serde_json::Value =
                    res.json().await.unwrap_or_else(|_| serde_json::json!({}));
                if status >= 400 {
                    let code = value
                        .get("errcode")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    let message = value
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    return Err(map_error_code(status, code, message));
                }
                Ok(value)
            })
        }
    }

    impl Provisioning for HttpProvisioner {
        fn flows(&self, network: &str) -> Result<Vec<LoginFlow>, ProvisioningError> {
            let value = self.call(
                reqwest::Method::GET,
                &format!("v3/login/flows?network={network}"),
                None,
            )?;
            let parsed: FlowsResponse = serde_json::from_value(value)
                .map_err(|e| ProvisioningError::Protocol(e.to_string()))?;
            Ok(parsed.flows)
        }

        fn start(
            &self,
            _network: &str,
            flow: &str,
            existing_login: Option<&str>,
        ) -> Result<ProvisionStep, ProvisioningError> {
            let path = match existing_login {
                Some(login) if !login.is_empty() => {
                    format!("v3/login/start/{flow}?login_id={login}")
                }
                _ => format!("v3/login/start/{flow}"),
            };
            let value = self.call(reqwest::Method::POST, &path, None)?;
            serde_json::from_value(value).map_err(|e| ProvisioningError::Protocol(e.to_string()))
        }

        fn submit_user_input(
            &self,
            step: &ProvisionStep,
            values: &BTreeMap<String, String>,
        ) -> Result<ProvisionStep, ProvisioningError> {
            let value = self.call(
                reqwest::Method::POST,
                &format!(
                    "v3/login/step/{}/{}/user_input?txn_id={}",
                    step.login_id, step.step_id, step.txn_id
                ),
                Some(serde_json::to_value(values).unwrap_or_default()),
            )?;
            serde_json::from_value(value).map_err(|e| ProvisioningError::Protocol(e.to_string()))
        }

        fn submit_cookies(
            &self,
            step: &ProvisionStep,
            values: &BTreeMap<String, String>,
        ) -> Result<ProvisionStep, ProvisioningError> {
            let value = self.call(
                reqwest::Method::POST,
                &format!(
                    "v3/login/step/{}/{}/cookies?txn_id={}",
                    step.login_id, step.step_id, step.txn_id
                ),
                Some(serde_json::to_value(values).unwrap_or_default()),
            )?;
            serde_json::from_value(value).map_err(|e| ProvisioningError::Protocol(e.to_string()))
        }

        fn poll(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError> {
            let value = self.call(
                reqwest::Method::POST,
                &format!(
                    "v3/login/step/{}/{}/display_and_wait?txn_id={}",
                    step.login_id, step.step_id, step.txn_id
                ),
                None,
            )?;
            serde_json::from_value(value).map_err(|e| ProvisioningError::Protocol(e.to_string()))
        }

        fn cancel_step(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError> {
            let value = self.call(
                reqwest::Method::POST,
                &format!(
                    "v3/login/step/{}/{}/cancel?txn_id={}",
                    step.login_id, step.step_id, step.txn_id
                ),
                None,
            )?;
            serde_json::from_value(value).map_err(|e| ProvisioningError::Protocol(e.to_string()))
        }

        fn cancel(&self, login_id: &str) -> Result<(), ProvisioningError> {
            self.call(
                reqwest::Method::POST,
                &format!("v3/login/cancel/{login_id}"),
                None,
            )?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn mock_scripts_cover_every_priority_network() {
        for network in WIZARD_NETWORKS {
            let flows = MockProvisioner::new().flows(network).unwrap();
            assert!(!flows.is_empty(), "{network} has no flow");
            for flow in flows {
                let session =
                    LoginSession::start(&MockProvisioner::new(), network, &flow.id, None).unwrap();
                assert!(
                    matches!(
                        session.status,
                        SessionStatus::WaitingForInput
                            | SessionStatus::WaitingForDisplay
                            | SessionStatus::WaitingForCookies
                    ),
                    "{network}/{} started at {:?}",
                    flow.id,
                    session.status
                );
            }
        }
    }

    #[test]
    fn user_input_is_validated_and_advances() {
        let prov = MockProvisioner::new();
        let mut session = LoginSession::start(&prov, "imessage", "default", None).unwrap();
        assert_eq!(session.status, SessionStatus::WaitingForInput);
        let fields = session.step.user_input.as_ref().unwrap();
        assert_eq!(fields.fields.len(), 2);
        assert!(fields.fields[1].is_password());
        let err = session.submit(&prov, &values(&[])).unwrap_err();
        assert!(matches!(err, ProvisioningError::Protocol(_)));
        session
            .submit(
                &prov,
                &values(&[("apple_id", "a@b.c"), ("password", "hunter2")]),
            )
            .unwrap();
        assert_eq!(session.status, SessionStatus::WaitingForInput);
        assert!(session.step.instructions.contains("6-digit"));
    }

    #[test]
    fn polling_a_qr_advances_to_complete() {
        let prov = MockProvisioner::new();
        let mut session = LoginSession::start(&prov, "signal", "default", None).unwrap();
        assert_eq!(session.status, SessionStatus::WaitingForDisplay);
        assert!(
            session
                .step
                .display_and_wait
                .as_ref()
                .unwrap()
                .qr_payload()
                .is_some()
        );
        session.poll(&prov).unwrap();
        assert_eq!(session.status, SessionStatus::WaitingForDisplay);
        session.poll(&prov).unwrap();
        assert_eq!(session.status, SessionStatus::Complete);
    }

    #[test]
    fn pairing_code_flow_starts_with_a_phone_form() {
        let prov = MockProvisioner::new();
        let mut session = LoginSession::start(&prov, "whatsapp", "pairing", None).unwrap();
        let field = &session.step.user_input.as_ref().unwrap().fields[0];
        assert!(field.is_phone());
        session
            .submit(&prov, &values(&[("phone", "+14155550100")]))
            .unwrap();
        let display = session.step.display_and_wait.as_ref().unwrap();
        assert_eq!(display.pairing_code(), Some("ABCD-EFGH"));
    }

    #[test]
    fn cookies_flow_requires_the_declared_cookies() {
        let prov = MockProvisioner::new();
        let mut session = LoginSession::start(&prov, "slack", "default", None).unwrap();
        session
            .submit(&prov, &values(&[("workspace", "x"), ("email", "a@b.c")]))
            .unwrap();
        assert_eq!(session.status, SessionStatus::WaitingForCookies);
        assert!(session.submit(&prov, &values(&[])).is_err());
        session
            .submit(&prov, &values(&[("d", "cookie-1"), ("d-s", "cookie-2")]))
            .unwrap();
        assert_eq!(session.status, SessionStatus::Complete);
    }

    #[test]
    fn timeout_expires_the_session() {
        let prov = MockProvisioner::new();
        let mut session = LoginSession::start(&prov, "signal", "default", None).unwrap();
        let future = session.started + LOGIN_TIMEOUT + Duration::from_secs(1);
        assert!(!session.timed_out_at(session.started));
        assert!(session.timed_out_at(future));
        assert!(session.expire(future));
        assert_eq!(session.status, SessionStatus::Failed);
        assert_eq!(
            session.step.error.as_ref().unwrap().code,
            "FI.MAU.BRIDGE.LOGIN_TIMED_OUT"
        );
    }

    #[test]
    fn cancel_is_terminal() {
        let prov = MockProvisioner::new();
        let mut session = LoginSession::start(&prov, "signal", "default", None).unwrap();
        session.cancel(&prov).unwrap();
        assert_eq!(session.status, SessionStatus::Cancelled);
        assert!(session.submit(&prov, &values(&[])).is_err());
    }
}
