//! The add-account fields and mock script (booplet-8zm).
//!
//! One text field per step, its validation seam, and the scripted add-account
//! state machine the non-live build uses. The live build compiles the script
//! out and keeps only the sign-in sheet.

use super::*;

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

pub fn fields_for(specs: &'static [FieldSpec]) -> Vec<Field> {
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
pub(super) fn fields_for_cookies(specs: &'static [flows::CookieSpec]) -> Vec<Field> {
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
pub(super) struct Snapshot {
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
    pub(super) history: Vec<Snapshot>,
}

#[cfg(not(feature = "live"))]
impl Add {
    pub(super) fn new() -> Add {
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

    pub(super) fn snapshot(&self) -> Snapshot {
        Snapshot {
            network: self.network,
            flow: self.flow,
            stage: self.stage.clone(),
            fields: self.fields.clone(),
        }
    }

    pub(super) fn restore(&mut self, snap: Snapshot) -> bool {
        self.network = snap.network;
        self.flow = snap.flow;
        self.stage = snap.stage;
        self.fields = snap.fields;
        self.issue = None;
        self.issue_field = None;
        self.polls = 0;
        true
    }

    pub(super) fn clear_issue(&mut self) {
        self.issue = None;
        self.issue_field = None;
    }

    /// Enter step `i` of the current flow, mounting its fields.
    pub(super) fn goto_step(&mut self, i: usize) {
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

    pub(super) fn advance(&mut self) {
        let AddStage::Step(i) = self.stage else {
            return;
        };
        self.history.push(self.snapshot());
        self.goto_step(i + 1);
    }
}
