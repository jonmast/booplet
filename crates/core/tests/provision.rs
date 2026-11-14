//! Provisioning step-machine tests built from the fixture JSON files in
//! `tests/fixtures/provisioning/` (one per bridgev2 step type).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use beeper_lite_core::provision::{
    CompleteInfo, DisplayKind, LOGIN_TIMEOUT, LoginFlow, LoginSession, ProvisionStep, Provisioning,
    ProvisioningError, SessionStatus, StepType,
};

const USER_INPUT: &str = include_str!("fixtures/provisioning/user_input.json");
const DISPLAY_QR: &str = include_str!("fixtures/provisioning/display_and_wait_qr.json");
const DISPLAY_CODE: &str = include_str!("fixtures/provisioning/display_and_wait_code.json");
const COOKIES: &str = include_str!("fixtures/provisioning/cookies.json");
const COMPLETE: &str = include_str!("fixtures/provisioning/complete.json");
const ERROR: &str = include_str!("fixtures/provisioning/error.json");

fn step(json: &str) -> ProvisionStep {
    serde_json::from_str(json).expect("fixture parses")
}

fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// A provisioner that replays one fixed script, so the test exercises the
/// generic machine rather than `MockProvisioner`'s script tables.
struct Scripted {
    steps: Vec<ProvisionStep>,
    state: Mutex<usize>,
}

impl Scripted {
    fn new(steps: Vec<ProvisionStep>) -> Self {
        Self {
            steps,
            state: Mutex::new(0),
        }
    }

    fn current(&self) -> ProvisionStep {
        let i = *self.state.lock().unwrap();
        self.steps[i.min(self.steps.len() - 1)].clone()
    }

    fn next(&self) -> ProvisionStep {
        let mut i = self.state.lock().unwrap();
        *i = (*i + 1).min(self.steps.len() - 1);
        self.steps[*i].clone()
    }
}

impl Provisioning for Scripted {
    fn flows(&self, _network: &str) -> Result<Vec<LoginFlow>, ProvisioningError> {
        Ok(vec![LoginFlow {
            id: "fixture".into(),
            name: "Fixture flow".into(),
            description: String::new(),
        }])
    }

    fn start(
        &self,
        _network: &str,
        _flow: &str,
        _existing_login: Option<&str>,
    ) -> Result<ProvisionStep, ProvisioningError> {
        *self.state.lock().unwrap() = 0;
        Ok(self.current())
    }

    fn submit_user_input(
        &self,
        step: &ProvisionStep,
        values: &BTreeMap<String, String>,
    ) -> Result<ProvisionStep, ProvisioningError> {
        assert_eq!(step.step_type, StepType::UserInput);
        let fields = step.user_input.as_ref().unwrap();
        for field in &fields.fields {
            if !field.optional && values.get(&field.id).is_none_or(|v| v.is_empty()) {
                return Err(ProvisioningError::Protocol("required field".into()));
            }
        }
        Ok(self.next())
    }

    fn submit_cookies(
        &self,
        step: &ProvisionStep,
        values: &BTreeMap<String, String>,
    ) -> Result<ProvisionStep, ProvisioningError> {
        assert_eq!(step.step_type, StepType::Cookies);
        let cookies = step.cookies.as_ref().unwrap();
        for field in &cookies.fields {
            if !field.optional && values.get(&field.id).is_none_or(|v| v.is_empty()) {
                return Err(ProvisioningError::Protocol("required cookie".into()));
            }
        }
        Ok(self.next())
    }

    fn poll(&self, step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError> {
        assert_eq!(step.step_type, StepType::DisplayAndWait);
        Ok(self.next())
    }

    fn cancel_step(&self, _step: &ProvisionStep) -> Result<ProvisionStep, ProvisioningError> {
        Ok(self.current())
    }

    fn cancel(&self, _login_id: &str) -> Result<(), ProvisioningError> {
        Ok(())
    }
}

#[test]
fn fixtures_cover_each_step_type() {
    let input = step(USER_INPUT);
    assert_eq!(input.step_type, StepType::UserInput);
    let fields = input.user_input.as_ref().unwrap();
    assert_eq!(fields.fields.len(), 2);
    assert!(fields.fields[0].is_phone());
    assert!(fields.fields[1].is_numeric_code());
    assert!(fields.fields[1].optional);

    let qr = step(DISPLAY_QR);
    assert_eq!(qr.step_type, StepType::DisplayAndWait);
    assert_eq!(
        qr.display_and_wait.as_ref().unwrap().display_type,
        DisplayKind::Qr
    );
    assert_eq!(
        qr.display_and_wait.as_ref().unwrap().qr_payload(),
        Some("https://wa.me/qr/FIXTURE-TOKEN")
    );

    let code = step(DISPLAY_CODE);
    assert_eq!(
        code.display_and_wait.as_ref().unwrap().pairing_code(),
        Some("ABCD-EFGH")
    );

    let cookies = step(COOKIES);
    assert_eq!(cookies.step_type, StepType::Cookies);
    let c = cookies.cookies.as_ref().unwrap();
    assert_eq!(c.fields.len(), 2);
    assert_eq!(c.fields[0].display_name(), "d");

    let complete = step(COMPLETE);
    assert!(complete.is_complete());
    assert_eq!(
        complete.complete.as_ref().map(|c| c.remote_id.as_str()),
        Some("15551234567@s.whatsapp.net")
    );

    let error = step(ERROR);
    assert!(error.is_error());
    assert!(!error.is_complete());
    assert_eq!(
        error.error.as_ref().unwrap().code,
        "FI.MAU.BRIDGE.LOGIN_TIMED_OUT"
    );
}

#[test]
fn machine_walks_input_qr_and_complete() {
    let prov = Scripted::new(vec![step(USER_INPUT), step(DISPLAY_QR), step(COMPLETE)]);
    let mut session = LoginSession::start(&prov, "whatsapp", "fixture", None).unwrap();
    assert_eq!(session.status, SessionStatus::WaitingForInput);

    session
        .submit(&prov, &values(&[("phone", "+14155550100")]))
        .unwrap();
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
    assert_eq!(session.status, SessionStatus::Complete);
    assert_eq!(session.status_label(), "Connected");
    assert_eq!(session.history.len(), 2);
}

#[test]
fn machine_shows_a_pairing_code_step() {
    let prov = Scripted::new(vec![step(DISPLAY_CODE), step(COMPLETE)]);
    let mut session = LoginSession::start(&prov, "whatsapp", "pairing", None).unwrap();
    let code = session
        .step
        .display_and_wait
        .as_ref()
        .unwrap()
        .pairing_code()
        .unwrap();
    assert_eq!(code, "ABCD-EFGH");
    session.poll(&prov).unwrap();
    assert_eq!(session.status, SessionStatus::Complete);
}

#[test]
fn machine_accepts_cookies_and_completes() {
    let prov = Scripted::new(vec![step(COOKIES), step(COMPLETE)]);
    let mut session = LoginSession::start(&prov, "slack", "fixture", None).unwrap();
    assert_eq!(session.status, SessionStatus::WaitingForCookies);
    assert!(session.submit(&prov, &values(&[])).is_err());
    session
        .submit(&prov, &values(&[("d", "a"), ("d-s", "b")]))
        .unwrap();
    assert_eq!(session.status, SessionStatus::Complete);
}

#[test]
fn machine_surfaces_error_steps() {
    let prov = Scripted::new(vec![step(ERROR)]);
    let session = LoginSession::start(&prov, "whatsapp", "fixture", None).unwrap();
    assert_eq!(session.status, SessionStatus::Failed);
    assert!(session.status_label().contains("too long"));
}

#[test]
fn machine_enforces_the_thirty_minute_timeout() {
    let prov = Scripted::new(vec![step(DISPLAY_QR), step(COMPLETE)]);
    let mut session = LoginSession::start(&prov, "signal", "fixture", None).unwrap();
    assert_eq!(session.timeout, LOGIN_TIMEOUT);
    assert_eq!(LOGIN_TIMEOUT, Duration::from_secs(1800));
    let later = session.started + Duration::from_secs(1801);
    assert!(session.expire(later));
    assert_eq!(session.status, SessionStatus::Failed);
}

#[test]
fn machine_stops_accepting_input_after_cancel() {
    let prov = Scripted::new(vec![step(USER_INPUT), step(COMPLETE)]);
    let mut session = LoginSession::start(&prov, "imessage", "fixture", None).unwrap();
    session.cancel(&prov).unwrap();
    assert_eq!(session.status, SessionStatus::Cancelled);
    assert!(matches!(
        session.submit(&prov, &values(&[("phone", "1"), ("code", "2")])),
        Err(ProvisioningError::AlreadyFinished)
    ));
}

#[test]
fn complete_info_defaults_are_stable() {
    let info = CompleteInfo::default();
    assert!(info.login_id.is_empty());
    assert!(info.remote_id.is_empty());
}
