//! Accounts, sign-in and the add-account wizard: one state machine, mock only.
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
//! Everything is mock. No network, no `beeper_lite_core::provision` session, no
//! token, no code that did not come from [`crate::wizard_flows`]. The scripts
//! are walked in-process and the QR step is confirmed by a 1 Hz mock poll, so a
//! snapshot at a fixed virtual time is reproducible.

use beeper_lite_ui_model::model::{Account, AccountAction, Network};
use rune::{Pixels, TextEdit};

use crate::wizard_flows::{self as flows, Display, FieldKind, FieldSpec, StepSpec};
use crate::wizard_login::SignIn;
pub use crate::wizard_login::SignInStage;
use crate::wizard_qr;

/// How many 1 Hz mock polls stand in for "the phone confirmed". Eight
/// seconds of waiting is long enough to see the state and press Cancel (the
/// GTK mock advanced in ~4 s, which hid the screen entirely).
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
    /// A mock login finished: add the row and tell the user.
    Connected {
        network: Network,
        label: String,
        name: String,
    },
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
    SignInChanged,
    SignInBack,
    /// "+ Add account" — open the network chooser.
    AddAccount,
    ChooseNetwork(&'static str),
    ChooseFlow(&'static str),
    /// A row's Reconnect / Set up, already bound to its network.
    Reconnect {
        network: &'static str,
    },
    Back,
    /// A form field was edited: clear a stale error (probe P2-3).
    FieldChanged,
    Submit,
    /// Cancel the in-progress flow and return to the chooser.
    CancelFlow,
    /// The complete step's Done.
    Done,
}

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

// -- add account ------------------------------------------------------------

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
#[derive(Clone)]
struct Snapshot {
    network: &'static str,
    flow: Option<&'static str>,
    stage: AddStage,
    fields: Vec<Field>,
}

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

/// Cookie specs are a different struct in the wire model; the port's form only
/// needs id/label/kind, so this maps them once per step. The values themselves
/// are masked and never rendered.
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

// -- the wizard -------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SheetKind {
    SignIn,
    Add,
}

pub struct Wizard {
    pub layer: Layer,
    pub sheet: Option<SheetKind>,
    pub sign_in: SignIn,
    pub add: Add,
    pub dir: Dir,
    /// Bumped on every screen change; it is the wizard body's key, so a new
    /// screen mounts and the old one leaves on the step transition.
    pub seq: u64,
    pub qr: Option<Pixels>,
    pub qr_key: String,
    /// Wakes the mock scan poll at 1 Hz; `None` when no step is waiting.
    wait_next: Option<f64>,
    /// The mock "phone" confirms the scan after [`MOCK_SCAN_POLLS`] polls.
    /// Scenes and tests turn it off to sit on the waiting screen.
    pub auto_scan: bool,
}

impl Wizard {
    pub fn new() -> Wizard {
        Wizard {
            layer: Layer::Closed,
            sheet: None,
            sign_in: SignIn::new(false),
            add: Add::new(),
            dir: Dir::Forward,
            seq: 0,
            qr: None,
            qr_key: String::new(),
            wait_next: None,
            auto_scan: true,
        }
    }

    /// A wizard that stays on the waiting step: for snapshots and tests.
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
        self.wait_next = None;
    }

    // -- derived state ------------------------------------------------------

    pub fn add_step(&self) -> Option<StepSpec> {
        self.add.step()
    }

    /// The add-account sheet is on a `display_and_wait` step.
    pub fn waiting(&self) -> bool {
        matches!(self.sheet, Some(SheetKind::Add))
            && matches!(self.add_step(), Some(StepSpec::Wait { .. }))
    }

    /// When the mock poll should next run, or `None` when nothing is waiting —
    /// and nothing at all when the mock scan is off, so a still QR screen asks
    /// for no frames (scenes, tests and the trace lint rely on that).
    pub fn wake_at(&self, t: f64) -> Option<f64> {
        if !self.waiting() || !self.auto_scan {
            return None;
        }
        Some(self.wait_next.unwrap_or(t + 1.0))
    }

    /// One mock poll. Returns true when the screen changed.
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
        match msg {
            WizardMsg::Open => {
                self.layer = Layer::Accounts;
                self.sheet = None;
                self.bump(Dir::Forward);
            }
            WizardMsg::Escape => {
                if self.sheet.is_some() {
                    self.close_sheet();
                } else {
                    self.close_layer();
                }
            }
            WizardMsg::CloseLayer => self.close_layer(),
            WizardMsg::CloseSheet => self.close_sheet(),
            WizardMsg::OpenSignIn { recovery } => {
                self.sign_in = SignIn::new(recovery);
                self.open_sheet(SheetKind::SignIn);
            }
            WizardMsg::SignInChanged => {
                self.sign_in.issue = None;
                self.sign_in.issue_field = None;
            }
            WizardMsg::SignInBack => match self.sign_in.stage {
                SignInStage::Email => return Effect::None,
                _ => {
                    self.sign_in.set_stage(SignInStage::Email);
                    self.bump(Dir::Back);
                }
            },
            WizardMsg::SignInSubmit => return self.submit_sign_in(),
            WizardMsg::AddAccount => {
                self.add = Add::new();
                self.open_sheet(SheetKind::Add);
            }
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
                if let Some(snap) = self.add.history.pop() {
                    self.add.restore(snap);
                    self.bump(Dir::Back);
                    self.refresh_qr();
                }
            }
            WizardMsg::FieldChanged => {
                self.add.clear_issue();
                self.sign_in.issue = None;
                self.sign_in.issue_field = None;
            }
            WizardMsg::Submit => return self.submit_add(),
            WizardMsg::CancelFlow => {
                // Cancel abandons the flow and returns to the chooser, keeping
                // the sheet open (the GTK Cancel closed the whole wizard; the
                // probe called that the only reliable way out, but it loses
                // the chooser).
                self.add = Add::new();
                self.bump(Dir::Back);
                self.refresh_qr();
            }
            WizardMsg::Done => {
                if self.add.stage != AddStage::Complete {
                    return Effect::None;
                }
                let label = flows::label(self.add.network).to_string();
                let network = Network::from_bridge_id(self.add.network);
                self.close_sheet();
                return Effect::Connected {
                    network,
                    name: label.clone(),
                    label,
                };
            }
        }
        Effect::None
    }

    fn open_sheet(&mut self, kind: SheetKind) {
        self.sheet = Some(kind);
        self.bump(Dir::Forward);
    }

    fn close_sheet(&mut self) {
        self.sheet = None;
        self.qr = None;
        self.qr_key.clear();
        self.wait_next = None;
        self.bump(Dir::Back);
    }

    fn close_layer(&mut self) {
        self.sheet = None;
        self.layer = Layer::Closed;
        self.qr = None;
        self.qr_key.clear();
        self.wait_next = None;
        self.bump(Dir::Back);
    }

    fn submit_sign_in(&mut self) -> Effect {
        if let Some(issue) = validate_fields(&self.sign_in.fields).err() {
            self.sign_in.issue = Some(issue.0);
            self.sign_in.issue_field = Some(issue.1);
            return Effect::None;
        }
        match self.sign_in.stage {
            SignInStage::Email => {
                let email = self
                    .sign_in
                    .fields
                    .first()
                    .map(|f| f.value().trim().to_string())
                    .unwrap_or_default();
                self.sign_in.email = email;
                self.sign_in.set_stage(SignInStage::Code);
                self.bump(Dir::Forward);
                Effect::None
            }
            SignInStage::Code | SignInStage::Recovery => {
                self.close_sheet();
                Effect::Toast("Signed in (mock). No live session was opened.".into())
            }
        }
    }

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
            Some(SheetKind::SignIn) => self.sign_in.stage != SignInStage::Email,
            // Done is the only way off the complete screen: Back would re-open
            // a login that already succeeded.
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
        if let Err(issue) = flows::validate(&field.spec, field.value()) {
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
        let mut w = Wizard::still();
        w.apply(WizardMsg::Open, &accounts());
        w
    }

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

    #[test]
    fn a_single_flow_network_goes_straight_to_its_step_and_back_to_the_list() {
        let mut w = opened();
        w.apply(WizardMsg::AddAccount, &accounts());
        w.apply(WizardMsg::ChooseNetwork("signal"), &accounts());
        assert_eq!(w.add.stage, AddStage::Step(0));
        w.apply(WizardMsg::Back, &accounts());
        assert_eq!(w.add.stage, AddStage::Networks);
    }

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

    #[test]
    fn msgs_that_need_a_sheet_do_nothing_without_one() {
        let mut w = Wizard::new();
        assert!(w.add_step().is_none());
        assert_eq!(w.apply(WizardMsg::Submit, &accounts()), Effect::None);
        assert_eq!(w.apply(WizardMsg::Done, &accounts()), Effect::None);
        assert!(!w.any_layer());
    }
}
