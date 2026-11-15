//! The sign-in screen: email, then the 6-digit code, or the recovery code.
//!
//! Split from `view::wizard` so each screen stays a readable unit. The code
//! field is masked and never echoed; the only text the screen shows about the
//! account is a masked address (`y•••@example.com`).

use rune::{El, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{WizardCancelKey, WizardPrimaryKey};
use crate::theme::Skin;
use crate::view::accounts::quiet_button;
use crate::view::wizard::{FieldTarget, field_view, primary, steps_badge};
use crate::wizard::{SignInStage, WizardMsg};

pub(super) fn sign_in(s: &AppState, sk: &Skin, narrow: bool) -> El {
    let sign_in = &s.wizard.sign_in;
    let (badge, blurb) = match sign_in.stage {
        SignInStage::Email => (
            "STEP 1 OF 2",
            "Enter the email you use with Beeper. We send a 6-digit code — no password is kept here.",
        ),
        SignInStage::Code => (
            "STEP 2 OF 2",
            "Type the code from that email. It is masked on screen and is never copied or logged.",
        ),
        SignInStage::Recovery => (
            "RECOVERY",
            "Use the recovery code you saved when you created the account.",
        ),
    };
    let mut c = col()
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .child(steps_badge(badge, sk))
        .child(
            text(blurb)
                .font(TextStyle::new(12.0, 400.0))
                .color(sk.dim)
                .wrap(),
        );
    for (i, field) in sign_in.fields.iter().enumerate() {
        let issue = if sign_in.issue_field == Some(field.spec.id) {
            sign_in.issue.as_deref()
        } else {
            None
        };
        c = c.child(field_view(field, issue, sk, narrow, FieldTarget::SignIn(i)));
    }
    let label = match sign_in.stage {
        SignInStage::Email => "Send code",
        SignInStage::Code => "Sign in",
        SignInStage::Recovery => "Unlock",
    };
    c.child(primary(label, sk).key(WizardPrimaryKey::raw()).on_press_tx(
        |s: &mut AppState, tx: &mut Tx| s.update(AppMsg::Wizard(WizardMsg::SignInSubmit), tx),
    ))
    .child(
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(
                quiet_button(
                    if sign_in.stage == SignInStage::Recovery {
                        "Use email instead"
                    } else {
                        "Use a recovery code"
                    },
                    sk,
                )
                .on_press_tx(move |s: &mut AppState, tx: &mut Tx| {
                    let recovery = s.wizard.sign_in.stage != SignInStage::Recovery;
                    s.update(AppMsg::Wizard(WizardMsg::OpenSignIn { recovery }), tx)
                }),
            )
            .child(el().grow(1.0))
            .child(
                quiet_button("Cancel", sk)
                    .key(WizardCancelKey::raw())
                    .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                        s.update(AppMsg::Wizard(WizardMsg::CloseSheet), tx)
                    }),
            ),
    )
}
