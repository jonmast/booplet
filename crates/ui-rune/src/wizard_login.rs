//! The Beeper sign-in sheet's state: email, the 6-digit code, recovery unlock.
//!
//! Split out from the add-account wizard because it is a different credential:
//! this signs *this client* in to Beeper, while [`crate::wizard`] links a chat
//! network. The sign-in is real when the backend is live (`Wizard::live`);
//! network linking stays mock-only.
//!
//! The code field is a secure `TextEdit`: Rune masks it, refuses copy, redacts
//! its `Debug`, and zeroes the buffer. Nothing here formats a code into a log,
//! a toast or a title — the only place a code appears is the shielded field.

use crate::wizard::{Field, fields_for};
use crate::wizard_fields::{FieldKind, FieldSpec};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SignInStage {
    /// Email address; Continue asks Beeper to send the 6-digit code.
    Email,
    /// The 6-digit code that arrives by email.
    Code,
    /// Recovery code instead of the email flow.
    Recovery,
}

impl SignInStage {
    pub fn title(self) -> &'static str {
        match self {
            SignInStage::Email => "Sign in to Beeper",
            SignInStage::Code => "Enter the code",
            SignInStage::Recovery => "Use a recovery code",
        }
    }
}

const EMAIL_FIELD: FieldSpec = FieldSpec {
    id: "email",
    label: "Email",
    placeholder: "you@example.com",
    kind: FieldKind::Email,
    hint: "",
};

const CODE_FIELD: FieldSpec = FieldSpec {
    id: "code",
    label: "6-digit code",
    placeholder: "6 digits",
    kind: FieldKind::Code,
    hint: "Check the email Beeper just sent.",
};

const RECOVERY_FIELD: FieldSpec = FieldSpec {
    id: "recovery",
    label: "Recovery code",
    placeholder: "Your recovery code",
    kind: FieldKind::Password,
    hint: "The long code from when you created the account.",
};

pub struct SignIn {
    pub stage: SignInStage,
    pub email: String,
    pub fields: Vec<Field>,
    pub issue: Option<String>,
    pub issue_field: Option<&'static str>,
    /// A live sign-in step is in flight: the sheet ignores another submit and
    /// the primary button says what it is waiting for.
    pub busy: bool,
    /// This recovery step follows a successful sign-in. Closing the sheet (or
    /// Escape) then means "skip the recovery code", not "cancel".
    pub after_login: bool,
    /// Beeper reports whether the account has a recovery code set up. When it
    /// does not, the sheet says that skipping is the only way through.
    pub recovery_enabled: bool,
}

impl SignIn {
    pub(crate) fn new(recovery: bool) -> SignIn {
        let stage = if recovery {
            SignInStage::Recovery
        } else {
            SignInStage::Email
        };
        SignIn {
            stage,
            email: String::new(),
            fields: fields_for(match stage {
                SignInStage::Email => &[EMAIL_FIELD],
                SignInStage::Code => &[CODE_FIELD],
                SignInStage::Recovery => &[RECOVERY_FIELD],
            }),
            issue: None,
            issue_field: None,
            busy: false,
            after_login: false,
            recovery_enabled: true,
        }
    }

    pub(crate) fn set_stage(&mut self, stage: SignInStage) {
        self.stage = stage;
        self.fields = fields_for(match stage {
            SignInStage::Email => &[EMAIL_FIELD],
            SignInStage::Code => &[CODE_FIELD],
            SignInStage::Recovery => &[RECOVERY_FIELD],
        });
        self.issue = None;
        self.issue_field = None;
    }
}
