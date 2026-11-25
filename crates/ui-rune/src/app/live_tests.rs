
use super::*;
use crate::wizard::{Layer, SheetKind, SignInStage};
use booplet_ui_model::backend::AuthRequest;
use booplet_ui_model::model::Network;
use std::cell::RefCell;

fn tx() -> Tx {
    Tx::default()
}

/// A live backend for tests: records every sign-in step, and can refuse one
/// to exercise the "no sign-in in this build" fallback. It has no chats:
/// the sign-in sheet is the live empty state.
struct FakeLive {
    signed: RefCell<Vec<AuthRequest>>,
    supports: bool,
}

impl FakeLive {
    fn new(supports: bool) -> FakeLive {
        FakeLive {
            signed: RefCell::new(Vec::new()),
            supports,
        }
    }
}

impl Backend for FakeLive {
    fn label(&self) -> &str {
        "fake-live"
    }
    fn is_live(&self) -> bool {
        true
    }
    fn account_name(&self) -> String {
        String::new()
    }
    fn chats(&self) -> Vec<Chat> {
        Vec::new()
    }
    fn open_chat(&self, _: &str) -> Vec<Msg> {
        Vec::new()
    }
    fn sign_in(&self, request: AuthRequest) -> bool {
        self.signed.borrow_mut().push(request);
        self.supports
    }
}

#[test]
fn a_live_needs_login_opens_the_sign_in_sheet_not_the_mock() {
    let backend = Rc::new(FakeLive::new(true));
    let mut state = AppState::with_backend_for_test(backend, None);
    state.backend_event(
        BackendEvent::NeedsLogin(Some("The session expired".into())),
        &mut tx(),
    );
    assert!(state.chats.is_empty(), "no mock rows behind the sheet");
    assert!(state.accounts.is_empty(), "no mock accounts");
    assert_eq!(state.wizard.layer, Layer::Accounts);
    assert_eq!(state.wizard.sheet, Some(SheetKind::SignIn));
    assert_eq!(state.wizard.sign_in.stage, SignInStage::Email);
    assert!(state.wizard.live);
    assert_eq!(state.live_error.as_deref(), Some("The session expired"));
    assert!(state.toasts.is_empty(), "the mock fallback toast is gone");
}

#[test]
fn a_live_submit_reaches_the_backend_and_a_refusal_lands_on_the_field() {
    let fake = Rc::new(FakeLive::new(true));
    let backend: Rc<dyn Backend> = fake.clone();
    let mut state = AppState::with_backend_for_test(backend, None);
    state.update(
        AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
        &mut tx(),
    );
    state.wizard.sign_in.fields[0].edit.text = "you@example.com".into();
    // Enter in a field routes to the sign-in submit even though the add
    // sheet does not exist in a live build.
    state.update(AppMsg::Wizard(WizardMsg::Submit), &mut tx());
    assert_eq!(
        fake.signed.borrow().as_slice(),
        &[AuthRequest::Email("you@example.com".into())]
    );
    assert!(state.wizard.sign_in.busy);

    // A backend without a sign-in path answers as a failure, on the field.
    let refusing = Rc::new(FakeLive::new(false));
    let mut state = AppState::with_backend_for_test(refusing, None);
    state.update(
        AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
        &mut tx(),
    );
    state.wizard.sign_in.fields[0].edit.text = "you@example.com".into();
    state.update(AppMsg::Wizard(WizardMsg::SignInSubmit), &mut tx());
    let issue = state.wizard.sign_in.issue.clone().unwrap_or_default();
    assert!(issue.contains("isn't available"), "issue was {issue:?}");
    assert!(!state.wizard.sign_in.busy);
}

#[test]
fn needs_recovery_clears_the_previous_accounts_rows() {
    let backend = Rc::new(FakeLive::new(true));
    let mut state = AppState::with_backend_for_test(backend, None);
    state.chats = vec![Chat::empty("old", "Old chat", Network::Other)];
    state.selected = "old".into();
    state.timeline = vec![Msg::new("m1", "You", "old message", true, 0)];
    state.account_name = "Old account".into();

    state.backend_event(
        BackendEvent::Auth(AuthEvent::NeedsRecovery {
            recovery_enabled: true,
        }),
        &mut tx(),
    );
    assert!(state.chats.is_empty());
    assert!(state.timeline.is_empty());
    assert!(state.selected.is_empty());
    assert!(state.account_name.is_empty());
    assert_eq!(state.wizard.sheet, Some(SheetKind::SignIn));
    assert_eq!(state.wizard.sign_in.stage, SignInStage::Recovery);
    assert!(state.wizard.sign_in.after_login);
}
