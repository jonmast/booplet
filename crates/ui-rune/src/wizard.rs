//! Accounts, sign-in and the add-account wizard: one state machine.
//!
//! The GTK app kept this in two GTK windows with a key controller on each and a
//! `RefCell<Option<LoginSession>>` in between, which is where the probe's worst
//! findings came from: Escape closed the window *behind* the wizard
//! (P1-1/P2-2), Back re-entered the same flow chooser (P2-4), and a toast
//! raised by the sheet painted under it (P2-1).
//!
//! Here the layers are data. `Wizard` owns a stack of exactly two: the accounts
//! surface, and one sheet above it (sign-in or add-account). Escape pops one
//! layer per press; every layer draws its own close button; toasts are drawn by
//! the root view after every layer, so nothing can cover them.
//!
//! Two modes, chosen at compile time. A `live` build has only the real sign-in
//! sheet: it hands Email/Code/Recovery to [`Effect::Auth`] and waits for the
//! backend's [`AuthEvent`]; nothing is decided locally, and the add-account
//! scripts do not exist. A non-live build keeps the deterministic in-process
//! mock (add-account scripts, QR poll, mock email step) used by tests and
//! snapshots.

use beeper_lite_ui_model::model::Account;
#[cfg(not(feature = "live"))]
use beeper_lite_ui_model::model::{AccountAction, Network};
use beeper_lite_ui_model::{AuthEvent, AuthRequest};
#[cfg(not(feature = "live"))]
use rune::Pixels;
use rune::TextEdit;

#[cfg(not(feature = "live"))]
use crate::wizard_fields::FieldKind;
use crate::wizard_fields::FieldSpec;
#[cfg(not(feature = "live"))]
use crate::wizard_flows::{self as flows, Display, StepSpec};
use crate::wizard_login::SignIn;
pub use crate::wizard_login::SignInStage;
#[cfg(not(feature = "live"))]
use crate::wizard_qr;

/// How many 1 Hz mock polls stand in for "the phone confirmed". Eight
/// seconds of waiting is long enough to see the state and press Cancel (the
/// GTK mock advanced in ~4 s, which hid the screen entirely).
#[cfg(not(feature = "live"))]
pub const MOCK_SCAN_POLLS: u32 = 8;

/// Which layer of ours is open, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Layer {
    #[default]
    Closed,
    Accounts,
}

/// The direction of the last screen change. The view turns it into a slide
/// (`motion::step_forward` / `motion::step_back`), so Back reads as undoing the
/// step instead of as another "next".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Dir {
    #[default]
    Forward,
    Back,
}

/// What the app should do after a message, beyond the state change itself.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Effect {
    #[default]
    None,
    Toast(String),
    /// A mock login finished: add the row and tell the user. The add flows do
    /// not exist in a live build.
    #[cfg(not(feature = "live"))]
    Connected {
        network: Network,
        label: String,
        name: String,
    },
    /// Hand one live sign-in step to the backend; its answer arrives as
    /// [`AuthEvent`] through [`Wizard::auth_event`].
    Auth(AuthRequest),
}

/// Everything the wizard can be told. One variant per user action, so the
/// process is greppable and every arm is unit-testable with `Tx::default()`.
#[derive(Clone, Debug)]
pub enum WizardMsg {
    /// Open the accounts surface (Ctrl+, and the rail's avatar both land here).
    Open,
    /// Close only the topmost layer: sheet first, then the accounts surface.
    Escape,
    /// The accounts surface's own ✕.
    CloseLayer,
    /// The sheet's ✕.
    CloseSheet,
    /// Open the sign-in sheet; `recovery` picks the recovery-code variant.
    OpenSignIn {
        recovery: bool,
    },
    SignInSubmit,
    /// Finish a live sign-in without the recovery code.
    SkipRecovery,
    SignInChanged,
    SignInBack,
    /// "+ Add account" — open the network chooser. Mock-only.
    #[cfg(not(feature = "live"))]
    AddAccount,
    #[cfg(not(feature = "live"))]
    ChooseNetwork(&'static str),
    #[cfg(not(feature = "live"))]
    ChooseFlow(&'static str),
    /// A row's Reconnect / Set up, already bound to its network. Mock-only.
    #[cfg(not(feature = "live"))]
    Reconnect {
        network: &'static str,
    },
    Back,
    /// A form field was edited: clear a stale error (probe P2-3).
    FieldChanged,
    Submit,
    /// Cancel the in-progress flow and return to the chooser. Mock-only.
    #[cfg(not(feature = "live"))]
    CancelFlow,
    /// The complete step's Done. Mock-only.
    #[cfg(not(feature = "live"))]
    Done,
}

#[cfg(not(feature = "live"))]
pub fn action_for(account: &Account) -> Option<AccountAction> {
    account.state.action()
}

// -- fields -----------------------------------------------------------------

/// One text field with its spec. Rune's `TextEdit` gives real editing (caret,
/// paste, undo) without a widget; secure fields mask and refuse copy, so a code
/// cannot be copied out of the app or printed by `Debug`.
pub struct Field {
    pub spec: FieldSpec,
    pub edit: TextEdit,
}

impl Field {
    pub(crate) fn new(spec: FieldSpec, focus: bool) -> Field {
        let mut edit = TextEdit::new("");
        edit.focused = focus;
        if spec.kind.is_secret() {
            edit.set_secure(true);
        }
        Field { spec, edit }
    }

    pub fn value(&self) -> &str {
        &self.edit.text
    }
}

impl Clone for Field {
    fn clone(&self) -> Field {
        Field {
            spec: self.spec,
            edit: self.edit.clone(),
        }
    }
}

pub(crate) fn fields_for(specs: &'static [FieldSpec]) -> Vec<Field> {
    specs
        .iter()
        .enumerate()
        .map(|(i, spec)| Field::new(*spec, i == 0))
        .collect()
}

// -- add account (mock only) -------------------------------------------------

/// Cookie specs are a different struct in the wire model; the port's form only
/// needs id/label/kind, so this maps them once per step. The values themselves
/// are masked and never rendered.
#[cfg(not(feature = "live"))]
fn fields_for_cookies(specs: &'static [flows::CookieSpec]) -> Vec<Field> {
    specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            Field::new(
                FieldSpec {
                    id: spec.id,
                    label: spec.label,
                    placeholder: "Paste the cookie value",
                    kind: FieldKind::Cookie,
                    hint: "",
                },
                i == 0,
            )
        })
        .collect()
}

#[cfg(not(feature = "live"))]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AddStage {
    Networks,
    /// The flow chooser (WhatsApp's two methods).
    Flows,
    /// One scripted step; the index is into `flows::script`.
    Step(usize),
    Complete,
}

/// A place Back can return to, with the values typed there. Cloning the fields
/// is what makes "2FA → Back → Apple ID" show the Apple ID again (the GTK app
/// got this right; it is easy to lose in a rewrite).
#[cfg(not(feature = "live"))]
#[derive(Clone)]
struct Snapshot {
    network: &'static str,
    flow: Option<&'static str>,
    stage: AddStage,
    fields: Vec<Field>,
}

#[cfg(not(feature = "live"))]
pub struct Add {
    pub network: &'static str,
    pub flow: Option<&'static str>,
    pub stage: AddStage,
    pub fields: Vec<Field>,
    pub issue: Option<String>,
    pub issue_field: Option<&'static str>,
    pub polls: u32,
    history: Vec<Snapshot>,
}

#[cfg(not(feature = "live"))]
impl Add {
    fn new() -> Add {
        Add {
            network: "",
            flow: None,
            stage: AddStage::Networks,
            fields: Vec::new(),
            issue: None,
            issue_field: None,
            polls: 0,
            history: Vec::new(),
        }
    }

    pub fn step(&self) -> Option<StepSpec> {
        let AddStage::Step(i) = self.stage else {
            return None;
        };
        self.flow
            .and_then(|flow| flows::script(self.network, flow).get(i).copied())
    }

    pub fn script(&self) -> &'static [StepSpec] {
        self.flow
            .map(|flow| flows::script(self.network, flow))
            .unwrap_or(&[])
    }

    /// 1-based position in the script, for the "Step 2 of 3" line.
    pub fn position(&self) -> (usize, usize) {
        match self.stage {
            AddStage::Step(i) => (i + 1, self.script().len()),
            AddStage::Complete => (self.script().len(), self.script().len()),
            _ => (0, self.script().len()),
        }
    }

    pub fn waiting(&self) -> bool {
        matches!(self.step(), Some(StepSpec::Wait { .. }))
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            network: self.network,
            flow: self.flow,
            stage: self.stage.clone(),
            fields: self.fields.clone(),
        }
    }

    fn restore(&mut self, snap: Snapshot) -> bool {
        self.network = snap.network;
        self.flow = snap.flow;
        self.stage = snap.stage;
        self.fields = snap.fields;
        self.issue = None;
        self.issue_field = None;
        self.polls = 0;
        true
    }

    fn clear_issue(&mut self) {
        self.issue = None;
        self.issue_field = None;
    }

    /// Enter step `i` of the current flow, mounting its fields.
    fn goto_step(&mut self, i: usize) {
        let Some(spec) = self.script().get(i).copied() else {
            self.stage = AddStage::Complete;
            self.fields.clear();
            return;
        };
        match spec {
            StepSpec::Form { fields, .. } => {
                self.fields = fields_for(fields);
                self.stage = AddStage::Step(i);
            }
            StepSpec::Cookies { fields, .. } => {
                self.fields = fields_for_cookies(fields);
                self.stage = AddStage::Step(i);
            }
            StepSpec::Wait { .. } => {
                self.fields.clear();
                self.stage = AddStage::Step(i);
                self.polls = 0;
            }
            StepSpec::Complete { .. } => {
                self.fields.clear();
                self.stage = AddStage::Complete;
            }
        }
    }

    fn advance(&mut self) {
        let AddStage::Step(i) = self.stage else {
            return;
        };
        self.history.push(self.snapshot());
        self.goto_step(i + 1);
    }
}

// -- the wizard -------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SheetKind {
    SignIn,
    /// The add-account sheet is a mock script; the variant does not exist live.
    #[cfg(not(feature = "live"))]
    Add,
}

pub struct Wizard {
    pub layer: Layer,
    pub sheet: Option<SheetKind>,
    pub sign_in: SignIn,
    #[cfg(not(feature = "live"))]
    pub add: Add,
    pub dir: Dir,
    /// The backend is the real one, so the sign-in sheet talks to it and the
    /// add-account scripts are refused. Set from `Backend::is_live` before each
    /// apply, so a state built before the backend was replaced cannot stale.
    pub live: bool,
    /// Bumped on every screen change; it is the wizard body's key, so a new
    /// screen mounts and the old one leaves on the step transition.
    pub seq: u64,
    /// The mock QR panel and its 1 Hz poll. Mock-only.
    #[cfg(not(feature = "live"))]
    pub qr: Option<Pixels>,
    #[cfg(not(feature = "live"))]
    pub qr_key: String,
    /// Wakes the mock scan poll at 1 Hz; `None` when no step is waiting.
    #[cfg(not(feature = "live"))]
    wait_next: Option<f64>,
    /// The mock "phone" confirms the scan after [`MOCK_SCAN_POLLS`] polls.
    /// Scenes and tests turn it off to sit on the waiting screen.
    #[cfg(not(feature = "live"))]
    pub auto_scan: bool,
}

impl Wizard {
    pub fn new() -> Wizard {
        Wizard {
            layer: Layer::Closed,
            sheet: None,
            sign_in: SignIn::new(false),
            #[cfg(not(feature = "live"))]
            add: Add::new(),
            dir: Dir::Forward,
            live: cfg!(feature = "live"),
            seq: 0,
            #[cfg(not(feature = "live"))]
            qr: None,
            #[cfg(not(feature = "live"))]
            qr_key: String::new(),
            #[cfg(not(feature = "live"))]
            wait_next: None,
            #[cfg(not(feature = "live"))]
            auto_scan: true,
        }
    }

    /// A wizard that stays on the waiting step: for snapshots and tests.
    #[cfg(not(feature = "live"))]
    pub fn still() -> Wizard {
        Wizard {
            auto_scan: false,
            ..Wizard::new()
        }
    }

    pub fn any_layer(&self) -> bool {
        self.layer != Layer::Closed || self.sheet.is_some()
    }

    fn bump(&mut self, dir: Dir) {
        self.dir = dir;
        self.seq = self.seq.wrapping_add(1);
        #[cfg(not(feature = "live"))]
        {
            self.wait_next = None;
        }
    }

    // -- derived state ------------------------------------------------------

    #[cfg(not(feature = "live"))]
    pub fn add_step(&self) -> Option<StepSpec> {
        self.add.step()
    }

    /// The add-account sheet is on a `display_and_wait` step. Mock-only.
    #[cfg(not(feature = "live"))]
    pub fn waiting(&self) -> bool {
        matches!(self.sheet, Some(SheetKind::Add))
            && matches!(self.add_step(), Some(StepSpec::Wait { .. }))
    }

    /// When the mock poll should next run, or `None` when nothing is waiting —
    /// and nothing at all when the mock scan is off, so a still QR screen asks
    /// for no frames (scenes, tests and the trace lint rely on that).
    #[cfg(not(feature = "live"))]
    pub fn wake_at(&self, t: f64) -> Option<f64> {
        if !self.waiting() || !self.auto_scan {
            return None;
        }
        Some(self.wait_next.unwrap_or(t + 1.0))
    }

    /// One mock poll. Returns true when the screen changed.
    #[cfg(not(feature = "live"))]
    pub fn tick(&mut self, t: f64) -> bool {
        if !self.waiting() {
            return false;
        }
        let Some(due) = self.wait_next else {
            // First poll of a waiting step: start the 1 Hz clock. The screen
            // did not change, so the frame that set it can rest.
            self.wait_next = Some(t + 1.0);
            return false;
        };
        if t < due {
            return false;
        }
        self.wait_next = Some(t + 1.0);
        if !self.auto_scan {
            return false;
        }
        self.add.polls = self.add.polls.saturating_add(1);
        if self.add.polls < MOCK_SCAN_POLLS {
            return false;
        }
        self.add.history.push(self.add.snapshot());
        self.bump(Dir::Forward);
        if let AddStage::Step(i) = self.add.stage {
            self.add.goto_step(i + 1);
        }
        self.refresh_qr();
        true
    }

    #[cfg(not(feature = "live"))]
    fn refresh_qr(&mut self) {
        let Some(StepSpec::Wait { id, display, .. }) = self.add_step() else {
            self.qr = None;
            self.qr_key.clear();
            return;
        };
        if display != Display::Qr {
            self.qr = None;
            self.qr_key.clear();
            return;
        }
        let key = format!("{}:{}", self.add.network, id);
        if self.qr.is_some() && self.qr_key == key {
            return;
        }
        // 480 px: 20 px per module for a 25-module code at 2× — sharp at the
        // 240 pt panel size in both themes.
        self.qr = Some(wizard_qr::code_pixels(&key, 480));
        self.qr_key = key;
    }

    // -- update -------------------------------------------------------------

    /// Apply one message. `accounts` is read only for Reconnect, which needs the
    /// login behind the network (the same handoff the GTK app's `Reconnect` did).
    pub fn apply(&mut self, msg: WizardMsg, accounts: &[Account]) -> Effect {
        #[cfg(feature = "live")]
        let _ = accounts;
        match msg {
            WizardMsg::Open => {
                self.layer = Layer::Accounts;
                self.sheet = None;
                self.bump(Dir::Forward);
            }
            WizardMsg::Escape => {
                if self.sheet.is_some() {
                    return self.close_sheet();
                }
                self.close_layer();
            }
            WizardMsg::CloseLayer => self.close_layer(),
            WizardMsg::CloseSheet => return self.close_sheet(),
            WizardMsg::OpenSignIn { recovery } => {
                self.sign_in = SignIn::new(recovery);
                self.open_sheet(SheetKind::SignIn);
            }
            WizardMsg::SignInChanged => {
                self.sign_in.issue = None;
                self.sign_in.issue_field = None;
            }
            WizardMsg::SignInBack => {
                if self.live && self.sign_in.after_login {
                    return Effect::None;
                }
                match self.sign_in.stage {
                    SignInStage::Email => return Effect::None,
                    _ => {
                        self.sign_in.set_stage(SignInStage::Email);
                        self.sign_in.busy = false;
                        self.bump(Dir::Back);
                    }
                }
            }
            WizardMsg::SignInSubmit => return self.submit_sign_in(),
            WizardMsg::SkipRecovery => {
                if !self.live {
                    return Effect::None;
                }
                // Clear the flag first: closing the sheet must not send the
                // skip a second time.
                self.sign_in.after_login = false;
                self.sign_in.busy = true;
                let effect = self.close_sheet();
                debug_assert_eq!(effect, Effect::None);
                return Effect::Auth(AuthRequest::SkipRecovery);
            }
            #[cfg(not(feature = "live"))]
            WizardMsg::AddAccount => {
                self.add = Add::new();
                self.open_sheet(SheetKind::Add);
            }
            #[cfg(not(feature = "live"))]
            WizardMsg::ChooseNetwork(key) => {
                let Some(spec) = flows::network(key) else {
                    return Effect::Toast("That network isn't available in this build.".into());
                };
                let offered = flows::flows(spec.key);
                self.add.history.push(self.add.snapshot());
                self.add.network = spec.key;
                self.add.flow = offered.first().map(|f| f.id);
                self.add.issue = None;
                self.add.issue_field = None;
                self.bump(Dir::Forward);
                if offered.len() > 1 {
                    self.add.stage = AddStage::Flows;
                } else {
                    self.add.goto_step(0);
                }
                self.refresh_qr();
            }
            #[cfg(not(feature = "live"))]
            WizardMsg::ChooseFlow(id) => {
                if !flows::flows(self.add.network).iter().any(|f| f.id == id) {
                    return Effect::None;
                }
                self.add.history.push(self.add.snapshot());
                self.add.flow = Some(id);
                self.add.issue = None;
                self.add.issue_field = None;
                self.bump(Dir::Forward);
                self.add.goto_step(0);
                self.refresh_qr();
            }
            #[cfg(not(feature = "live"))]
            WizardMsg::Reconnect { network } => {
                let Some(spec) = flows::network(network) else {
                    return Effect::None;
                };
                // The GTK app opened the wizard already bound to the broken
                // login; keeping that handoff means Reconnect is one press
                // rather than "Add account, then find the network again".
                let _known = accounts.iter().any(|a| a.network.id() == spec.key);
                self.add = Add::new();
                self.add.network = spec.key;
                let offered = flows::flows(spec.key);
                self.add.flow = offered.first().map(|f| f.id);
                self.open_sheet(SheetKind::Add);
                if offered.len() > 1 {
                    self.add.stage = AddStage::Flows;
                } else {
                    self.add.goto_step(0);
                }
                self.refresh_qr();
            }
            WizardMsg::Back => {
                if matches!(self.sheet, Some(SheetKind::SignIn)) {
                    return self.apply(WizardMsg::SignInBack, accounts);
                }
                #[cfg(not(feature = "live"))]
                if let Some(snap) = self.add.history.pop() {
                    self.add.restore(snap);
                    self.bump(Dir::Back);
                    self.refresh_qr();
                }
            }
            WizardMsg::FieldChanged => {
                #[cfg(not(feature = "live"))]
                self.add.clear_issue();
                self.sign_in.issue = None;
                self.sign_in.issue_field = None;
            }
            WizardMsg::Submit => {
                // Enter in a field: the sign-in sheet's own submit when it is
                // the open sheet (the bug was this always going to the add flow).
                if matches!(self.sheet, Some(SheetKind::SignIn)) {
                    return self.submit_sign_in();
                }
                #[cfg(not(feature = "live"))]
                {
                    return self.submit_add();
                }
                #[cfg(feature = "live")]
                {
                    return Effect::None;
                }
            }
            #[cfg(not(feature = "live"))]
            WizardMsg::CancelFlow => {
                // Cancel abandons the flow and returns to the chooser, keeping
                // the sheet open (the GTK Cancel closed the whole wizard; the
                // probe called that the only reliable way out, but it loses
                // the chooser).
                self.add = Add::new();
                self.bump(Dir::Back);
                self.refresh_qr();
            }
            #[cfg(not(feature = "live"))]
            WizardMsg::Done => {
                if self.add.stage != AddStage::Complete {
                    return Effect::None;
                }
                let label = flows::label(self.add.network).to_string();
                let network = Network::from_bridge_id(self.add.network);
                let _ = self.close_sheet();
                return Effect::Connected {
                    network,
                    name: label.clone(),
                    label,
                };
            }
        }
        Effect::None
    }

    /// Open the accounts surface with the sign-in sheet on top: the live
    /// build's response to `NeedsLogin`, before there is an account at all.
    pub fn prompt_sign_in(&mut self) {
        self.layer = Layer::Accounts;
        self.sign_in = SignIn::new(false);
        self.open_sheet(SheetKind::SignIn);
    }

    fn open_sheet(&mut self, kind: SheetKind) {
        self.sheet = Some(kind);
        self.bump(Dir::Forward);
    }

    /// Close the sheet, returning the one effect a close can mean: a live
    /// recovery step that follows a successful sign-in closes as "skip".
    fn close_sheet(&mut self) -> Effect {
        let skip =
            self.live && self.sign_in.after_login && self.sign_in.stage == SignInStage::Recovery;
        self.sheet = None;
        #[cfg(not(feature = "live"))]
        {
            self.qr = None;
            self.qr_key.clear();
            self.wait_next = None;
        }
        self.bump(Dir::Back);
        if skip {
            self.sign_in.after_login = false;
            self.sign_in.busy = true;
            return Effect::Auth(AuthRequest::SkipRecovery);
        }
        Effect::None
    }

    fn close_layer(&mut self) {
        self.sheet = None;
        self.layer = Layer::Closed;
        #[cfg(not(feature = "live"))]
        {
            self.qr = None;
            self.qr_key.clear();
            self.wait_next = None;
        }
        self.bump(Dir::Back);
    }

    fn submit_sign_in(&mut self) -> Effect {
        if self.sign_in.busy {
            return Effect::None;
        }
        if let Some(issue) = validate_fields(&self.sign_in.fields).err() {
            self.sign_in.issue = Some(issue.0);
            self.sign_in.issue_field = Some(issue.1);
            return Effect::None;
        }
        let value = self
            .sign_in
            .fields
            .first()
            .map(|f| f.value().trim().to_string())
            .unwrap_or_default();
        match self.sign_in.stage {
            SignInStage::Email => {
                self.sign_in.email = value.clone();
                #[cfg(not(feature = "live"))]
                if !self.live {
                    self.sign_in.set_stage(SignInStage::Code);
                    self.bump(Dir::Forward);
                    return Effect::None;
                }
                self.sign_in.busy = true;
                Effect::Auth(AuthRequest::Email(value))
            }
            SignInStage::Code => {
                #[cfg(not(feature = "live"))]
                if !self.live {
                    let _ = self.close_sheet();
                    return Effect::Toast("Signed in (mock). No live session was opened.".into());
                }
                self.sign_in.busy = true;
                Effect::Auth(AuthRequest::Code(value))
            }
            SignInStage::Recovery => {
                #[cfg(not(feature = "live"))]
                if !self.live {
                    let _ = self.close_sheet();
                    return Effect::Toast("Signed in (mock). No live session was opened.".into());
                }
                self.sign_in.busy = true;
                Effect::Auth(AuthRequest::Recovery(value))
            }
        }
    }

    /// Apply one answer from a live backend. The code and the recovery code are
    /// only ever in the request/event; this never formats them.
    pub fn auth_event(&mut self, event: AuthEvent) -> Effect {
        match event {
            AuthEvent::CodeSent => {
                self.sign_in.busy = false;
                self.sign_in.set_stage(SignInStage::Code);
                self.bump(Dir::Forward);
                Effect::None
            }
            AuthEvent::CodeRejected { retries } => {
                self.sign_in.busy = false;
                let mut issue = "Beeper did not accept that code.".to_string();
                if let Some(retries) = retries.filter(|r| !r.is_empty()) {
                    issue.push_str(&format!(" {retries} tries left."));
                }
                self.issue_on_current_field(issue);
                Effect::None
            }
            AuthEvent::Failed(error) => {
                self.sign_in.busy = false;
                self.issue_on_current_field(error);
                Effect::None
            }
            AuthEvent::NeedsRecovery { recovery_enabled } => {
                // The account is signed in; the session still needs the
                // recovery code (or a skip) before encrypted messages open.
                self.layer = Layer::Accounts;
                self.sign_in.busy = false;
                self.sign_in.after_login = true;
                self.sign_in.recovery_enabled = recovery_enabled;
                self.sign_in.set_stage(SignInStage::Recovery);
                self.open_sheet(SheetKind::SignIn);
                Effect::None
            }
            AuthEvent::SignedIn { message } => {
                self.sign_in.busy = false;
                self.sign_in.after_login = false;
                self.close_layer();
                Effect::Toast(message.unwrap_or_else(|| "Signed in".into()))
            }
        }
    }

    fn issue_on_current_field(&mut self, issue: String) {
        let id = self
            .sign_in
            .fields
            .first()
            .map(|f| f.spec.id)
            .unwrap_or("email");
        self.sign_in.issue = Some(issue);
        self.sign_in.issue_field = Some(id);
    }

    #[cfg(not(feature = "live"))]
    fn submit_add(&mut self) -> Effect {
        let AddStage::Step(_) = self.add.stage else {
            return Effect::None;
        };
        if let Some((issue, id)) = validate_fields(&self.add.fields).err() {
            self.add.issue = Some(issue);
            self.add.issue_field = Some(id);
            // A friendlier third part: say where the problem is once.
            return Effect::None;
        }
        self.add.clear_issue();
        self.add.advance();
        self.bump(Dir::Forward);
        self.refresh_qr();
        Effect::None
    }

    // -- presentation helpers ----------------------------------------------

    /// The sheet's title, for the header and the snapshot.
    #[cfg(feature = "live")]
    pub fn title(&self) -> String {
        match self.sheet {
            Some(SheetKind::SignIn) => self.sign_in.stage.title().to_string(),
            None => "Accounts".into(),
        }
    }

    /// The sheet's title, for the header and the snapshot.
    #[cfg(not(feature = "live"))]
    pub fn title(&self) -> String {
        match (self.layer, self.sheet) {
            (_, Some(SheetKind::SignIn)) => self.sign_in.stage.title().to_string(),
            (_, Some(SheetKind::Add)) => match self.add.stage {
                AddStage::Networks => "Add an account".into(),
                AddStage::Flows => format!("Connect {}", flows::label(self.add.network)),
                AddStage::Step(_) => {
                    let network = flows::label(self.add.network);
                    match self.add_step() {
                        Some(step) => format!("{network} · {}", step.title()),
                        None => network.into(),
                    }
                }
                AddStage::Complete => "All set".to_string(),
            },
            (Layer::Accounts, None) => "Accounts".into(),
            _ => "Accounts".into(),
        }
    }

    /// The subtle second line under the title.
    #[cfg(feature = "live")]
    pub fn subtitle(&self) -> String {
        match self.sheet {
            Some(SheetKind::SignIn) => match self.sign_in.stage {
                SignInStage::Email => "Beeper emails a 6-digit code.".into(),
                SignInStage::Code => format!("Sent to {}", mask_email(&self.sign_in.email)),
                SignInStage::Recovery => "Unlock with the recovery code, no email needed.".into(),
            },
            None => String::new(),
        }
    }

    /// The subtle second line under the title.
    #[cfg(not(feature = "live"))]
    pub fn subtitle(&self) -> String {
        match (self.sheet, self.add.stage.clone()) {
            (Some(SheetKind::SignIn), _) => match self.sign_in.stage {
                SignInStage::Email => "Beeper emails a 6-digit code.".into(),
                SignInStage::Code => format!("Sent to {}", mask_email(&self.sign_in.email)),
                SignInStage::Recovery => "Unlock with the recovery code, no email needed.".into(),
            },
            (Some(SheetKind::Add), AddStage::Step(_)) => {
                let (at, of) = self.add.position();
                if self.add.waiting() {
                    format!("Step {at} of {of} · waiting for your phone")
                } else {
                    format!("Step {at} of {of}")
                }
            }
            (Some(SheetKind::Add), AddStage::Complete) => {
                "Your chats arrive as the bridge imports them.".into()
            }
            _ => String::new(),
        }
    }

    pub fn can_go_back(&self) -> bool {
        match self.sheet {
            Some(SheetKind::SignIn) => {
                self.sign_in.stage != SignInStage::Email && !(self.live && self.sign_in.after_login)
            }
            // Done is the only way off the complete screen: Back would re-open
            // a login that already succeeded.
            #[cfg(not(feature = "live"))]
            Some(SheetKind::Add) => {
                self.add.stage != AddStage::Complete && !self.add.history.is_empty()
            }
            None => false,
        }
    }
}

impl Default for Wizard {
    fn default() -> Self {
        Wizard::new()
    }
}

fn validate_fields(fields: &[Field]) -> Result<(), (String, &'static str)> {
    for field in fields {
        if let Err(issue) = crate::wizard_fields::validate(&field.spec, field.value()) {
            return Err((issue, field.spec.id));
        }
    }
    Ok(())
}

/// `j•••@example.com`: the sign-in code screen names the inbox without putting
/// the whole address on screen.
fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return email.to_string();
    };
    let first = local.chars().next().unwrap_or('•');
    format!("{first}•••@{domain}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts() -> Vec<Account> {
        Vec::new()
    }

    fn opened() -> Wizard {
        let mut w = Wizard::new();
        w.apply(WizardMsg::Open, &accounts());
        w
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn escape_pops_exactly_one_layer() {
        let mut w = opened();
        w.apply(WizardMsg::AddAccount, &accounts());
        assert_eq!(w.layer, Layer::Accounts);
        assert_eq!(w.sheet, Some(SheetKind::Add));
        w.apply(WizardMsg::Escape, &accounts());
        assert_eq!(w.sheet, None, "the sheet closed");
        assert_eq!(w.layer, Layer::Accounts, "the surface stayed");
        w.apply(WizardMsg::Escape, &accounts());
        assert_eq!(w.layer, Layer::Closed, "the second escape closed it");
        assert!(!w.any_layer());
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn back_walks_the_flow_chooser_to_the_network_list() {
        let mut w = opened();
        w.apply(WizardMsg::AddAccount, &accounts());
        w.apply(WizardMsg::ChooseNetwork("whatsapp"), &accounts());
        assert_eq!(w.add.stage, AddStage::Flows);
        w.apply(WizardMsg::ChooseFlow("qr"), &accounts());
        assert_eq!(w.add.stage, AddStage::Step(0));
        // Back from the first step returns to the chooser, not to the network.
        w.apply(WizardMsg::Back, &accounts());
        assert_eq!(w.add.stage, AddStage::Flows);
        // And back from the chooser returns to the network list (GTK P2-4).
        w.apply(WizardMsg::Back, &accounts());
        assert_eq!(w.add.stage, AddStage::Networks);
        assert_eq!(w.add.network, "");
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn back_keeps_what_was_typed() {
        let mut w = opened();
        w.apply(WizardMsg::AddAccount, &accounts());
        w.apply(WizardMsg::ChooseNetwork("imessage"), &accounts());
        let Some(step) = w.add_step() else {
            return;
        };
        assert!(matches!(step, StepSpec::Form { .. }));
        // Type an Apple ID, continue to 2FA, go back: the value is still there.
        if let Some(field) = w.add.fields.first_mut() {
            field.edit.text = "you@example.com".into();
        }
        if let Some(field) = w.add.fields.get_mut(1) {
            field.edit.text = "correct-horse".into();
        }
        w.apply(WizardMsg::Submit, &accounts());
        assert_eq!(w.add.stage, AddStage::Step(1));
        w.apply(WizardMsg::Back, &accounts());
        assert_eq!(w.add.stage, AddStage::Step(0));
        assert_eq!(
            w.add.fields.first().map(Field::value),
            Some("you@example.com")
        );
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn an_empty_form_reports_a_friendly_issue_and_clears_it_on_typing() {
        let mut w = opened();
        w.apply(WizardMsg::AddAccount, &accounts());
        w.apply(WizardMsg::ChooseNetwork("imessage"), &accounts());
        w.apply(WizardMsg::Submit, &accounts());
        let issue = w.add.issue.clone().unwrap_or_default();
        assert_eq!(issue, "Enter your email address.");
        assert!(!issue.contains("protocol"));
        assert_eq!(w.add.stage, AddStage::Step(0), "an error does not advance");
        w.apply(WizardMsg::FieldChanged, &accounts());
        assert!(w.add.issue.is_none(), "typing clears the stale error");
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn a_single_flow_network_goes_straight_to_its_step_and_back_to_the_list() {
        let mut w = opened();
        w.apply(WizardMsg::AddAccount, &accounts());
        w.apply(WizardMsg::ChooseNetwork("signal"), &accounts());
        assert_eq!(w.add.stage, AddStage::Step(0));
        w.apply(WizardMsg::Back, &accounts());
        assert_eq!(w.add.stage, AddStage::Networks);
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn the_mock_scan_advances_after_three_polls_and_then_stops_asking() {
        let mut w = opened();
        w.auto_scan = true;
        w.apply(WizardMsg::AddAccount, &accounts());
        w.apply(WizardMsg::ChooseNetwork("signal"), &accounts());
        assert!(w.waiting());
        // The first tick only starts the 1 Hz clock; each poll after it counts.
        assert!(!w.tick(0.0));
        for i in 1..=MOCK_SCAN_POLLS {
            let t = f64::from(i);
            assert!(w.wake_at(t).is_some(), "a waiting step asks for frames");
            let _ = i;
            w.tick(t);
        }
        let t = f64::from(MOCK_SCAN_POLLS);
        assert!(!w.waiting(), "the mock scan finished");
        assert_eq!(w.add.stage, AddStage::Complete);
        assert_eq!(w.wake_at(t), None, "a complete step asks for no frames");
        assert!(!w.tick(t + 30.0));
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn sign_in_walks_email_then_code_and_never_echoes_the_code() {
        let mut w = opened();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        assert_eq!(w.sign_in.stage, SignInStage::Email);
        w.apply(WizardMsg::SignInSubmit, &accounts());
        assert!(w.sign_in.issue.is_some(), "empty email is rejected");
        if let Some(field) = w.sign_in.fields.first_mut() {
            field.edit.text = "you@example.com".into();
        }
        w.apply(WizardMsg::SignInSubmit, &accounts());
        assert_eq!(w.sign_in.stage, SignInStage::Code);
        assert_eq!(w.subtitle(), "Sent to y•••@example.com");
        if let Some(field) = w.sign_in.fields.first_mut() {
            field.edit.text = "12345".into();
        }
        w.apply(WizardMsg::SignInSubmit, &accounts());
        assert!(w.sign_in.issue.is_some(), "five digits is not a code");
        if let Some(field) = w.sign_in.fields.first_mut() {
            field.edit.text = "123456".into();
        }
        assert!(w.sign_in.fields[0].edit.is_secure(), "the code field masks");
        let effect = w.apply(WizardMsg::SignInSubmit, &accounts());
        assert!(matches!(effect, Effect::Toast(_)));
        assert_eq!(w.sheet, None);
    }

    #[test]
    fn recovery_is_a_different_entry_point() {
        let mut w = opened();
        w.apply(WizardMsg::OpenSignIn { recovery: true }, &accounts());
        assert_eq!(w.sign_in.stage, SignInStage::Recovery);
        assert!(w.can_go_back(), "recovery can go back to the email form");
        w.apply(WizardMsg::Back, &accounts());
        assert_eq!(w.sign_in.stage, SignInStage::Email);
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn msgs_that_need_a_sheet_do_nothing_without_one() {
        let mut w = Wizard::new();
        assert!(w.add_step().is_none());
        assert_eq!(w.apply(WizardMsg::Submit, &accounts()), Effect::None);
        assert_eq!(w.apply(WizardMsg::Done, &accounts()), Effect::None);
        assert!(!w.any_layer());
    }

    // -- live sign-in -------------------------------------------------------

    fn live_wizard() -> Wizard {
        let mut w = opened();
        w.live = true;
        w
    }

    fn type_sign_in(w: &mut Wizard, text: &str) {
        if let Some(field) = w.sign_in.fields.first_mut() {
            field.edit.text = text.into();
        }
    }

    #[cfg(not(feature = "live"))]
    #[test]
    fn enter_in_a_sign_in_field_routes_to_the_sign_in_submit() {
        // The bug: `Submit` (Enter in a field) always ran the add-account
        // submit, so Enter on the sign-in sheet did nothing.
        let mut w = opened();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        type_sign_in(&mut w, "you@example.com");
        assert_eq!(w.apply(WizardMsg::Submit, &accounts()), Effect::None);
        assert_eq!(w.sign_in.stage, SignInStage::Code);
        w.apply(WizardMsg::SignInSubmit, &accounts());
        assert_eq!(w.sign_in.stage, SignInStage::Code);
    }

    #[test]
    fn a_live_sign_in_is_driven_by_backend_events() {
        let mut w = live_wizard();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        type_sign_in(&mut w, "you@example.com");
        assert_eq!(
            w.apply(WizardMsg::SignInSubmit, &accounts()),
            Effect::Auth(AuthRequest::Email("you@example.com".into()))
        );
        assert!(w.sign_in.busy, "the sheet waits for the backend");
        assert_eq!(
            w.apply(WizardMsg::SignInSubmit, &accounts()),
            Effect::None,
            "a second submit while busy is ignored"
        );

        assert_eq!(w.auth_event(AuthEvent::CodeSent), Effect::None);
        assert_eq!(w.sign_in.stage, SignInStage::Code);
        assert!(!w.sign_in.busy);

        type_sign_in(&mut w, "123456");
        assert_eq!(
            w.apply(WizardMsg::SignInSubmit, &accounts()),
            Effect::Auth(AuthRequest::Code("123456".into()))
        );
        assert!(w.sign_in.busy);

        assert_eq!(
            w.auth_event(AuthEvent::NeedsRecovery {
                recovery_enabled: true
            }),
            Effect::None
        );
        assert_eq!(w.layer, Layer::Accounts);
        assert_eq!(w.sheet, Some(SheetKind::SignIn));
        assert_eq!(w.sign_in.stage, SignInStage::Recovery);
        assert!(w.sign_in.after_login);
        assert!(!w.sign_in.busy);
        assert!(
            !w.can_go_back(),
            "Back would re-open a login that already succeeded"
        );

        type_sign_in(&mut w, "the-recovery-code");
        assert_eq!(
            w.apply(WizardMsg::SignInSubmit, &accounts()),
            Effect::Auth(AuthRequest::Recovery("the-recovery-code".into()))
        );
        assert_eq!(
            w.auth_event(AuthEvent::SignedIn {
                message: Some("Welcome back".into())
            }),
            Effect::Toast("Welcome back".into())
        );
        assert!(!w.any_layer(), "a finished sign-in closes every layer");
    }

    #[test]
    fn a_rejected_code_clears_busy_and_names_the_retries_in_place() {
        let mut w = live_wizard();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        type_sign_in(&mut w, "you@example.com");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        w.auth_event(AuthEvent::CodeSent);
        type_sign_in(&mut w, "123456");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        assert!(w.sign_in.busy);

        w.auth_event(AuthEvent::CodeRejected {
            retries: Some("2".into()),
        });
        assert!(!w.sign_in.busy);
        assert_eq!(w.sign_in.stage, SignInStage::Code);
        let issue = w.sign_in.issue.clone().unwrap_or_default();
        assert!(issue.contains("2 tries left"), "issue was {issue:?}");
        assert_eq!(w.sign_in.issue_field, Some("code"));
    }

    #[test]
    fn a_live_failure_clears_busy_and_stays_on_the_current_field() {
        let mut w = live_wizard();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        type_sign_in(&mut w, "you@example.com");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        w.auth_event(AuthEvent::Failed("Beeper is unreachable".into()));
        assert!(!w.sign_in.busy);
        assert_eq!(w.sign_in.issue.as_deref(), Some("Beeper is unreachable"));
        assert_eq!(w.sign_in.issue_field, Some("email"));
        assert_eq!(w.sign_in.stage, SignInStage::Email);
    }

    #[test]
    fn closing_a_live_recovery_after_login_skips_it() {
        let mut w = live_wizard();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        type_sign_in(&mut w, "you@example.com");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        w.auth_event(AuthEvent::CodeSent);
        type_sign_in(&mut w, "123456");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        w.auth_event(AuthEvent::NeedsRecovery {
            recovery_enabled: true,
        });

        // The sheet's ✕ and Escape both mean "finish without the code".
        assert_eq!(
            w.apply(WizardMsg::Escape, &accounts()),
            Effect::Auth(AuthRequest::SkipRecovery)
        );
        assert_eq!(w.sheet, None);
        assert_eq!(w.layer, Layer::Accounts);
        assert!(!w.sign_in.after_login);
    }

    #[test]
    fn the_skip_button_also_finishes_the_sign_in() {
        let mut w = live_wizard();
        w.apply(WizardMsg::OpenSignIn { recovery: false }, &accounts());
        type_sign_in(&mut w, "you@example.com");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        w.auth_event(AuthEvent::CodeSent);
        type_sign_in(&mut w, "123456");
        w.apply(WizardMsg::SignInSubmit, &accounts());
        w.auth_event(AuthEvent::NeedsRecovery {
            recovery_enabled: false,
        });
        assert_eq!(
            w.apply(WizardMsg::SkipRecovery, &accounts()),
            Effect::Auth(AuthRequest::SkipRecovery)
        );
        assert_eq!(w.sheet, None, "the sheet closes while the backend finishes");
        assert_eq!(w.layer, Layer::Accounts);
        assert!(!w.sign_in.after_login);
    }
}
