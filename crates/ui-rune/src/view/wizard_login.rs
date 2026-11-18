//! The sign-in screen: email, then the 6-digit code, or the recovery code.
//!
//! Split from `view::wizard` so each screen stays a readable unit. The code
//! field is masked and never echoed; the only text the screen shows about the
//! account is a masked address (`y•••@example.com`).
//!
//! The live build's sheet hands every step to the backend, so it says what it is
//! waiting for and hides the mock-only "use a recovery code" shortcut. A
//! recovery step that follows a successful sign-in can be skipped instead of
//! cancelled.

use rune::{El, TextStyle, Tx, col, el, row, text};

use crate::app::{AppMsg, AppState};
use crate::keys::{WizardCancelKey, WizardPrimaryKey};
use crate::theme::Skin;
use crate::view::accounts::quiet_button;
use crate::view::wizard::{FieldTarget, field_view, primary, steps_badge};
use crate::wizard::{SignInStage, WizardMsg};

pub(super) fn sign_in(s: &AppState, sk: &Skin, narrow: bool) -> El {
    let sign_in = &s.wizard.sign_in;
    let live = s.backend.is_live();
    let (badge, blurb) = match sign_in.stage {
        SignInStage::Email => (
            "STEP 1 OF 2",
            "Enter the email you use with Beeper. We send a 6-digit code — no password is kept here.",
        ),
        SignInStage::Code => (
            "STEP 2 OF 2",
            "Type the code from that email. It is masked on screen and is never copied or logged.",
        ),
        SignInStage::Recovery if live && sign_in.after_login => (
            "RECOVERY",
            if sign_in.recovery_enabled {
                "Signed in. Enter the recovery code to unlock encrypted messages — this can take a minute."
            } else {
                "Signed in. This account has no recovery code, so skip to finish."
            },
        ),
        SignInStage::Recovery if live => (
            "RECOVERY",
            "Unlocking encrypted messages. Use the recovery code you saved when you created the account.",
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
    if let Some(error) = &s.live_error {
        // The reason the sheet opened (a session that could not start, an
        // expired login). It is not attached to one field: it predates them.
        c = c.child(
            text(error.clone())
                .font(TextStyle::new(11.5, 500.0))
                .color(sk.danger)
                .wrap()
                .live_region(rune::LiveRegion::Polite),
        );
    }
    for (i, field) in sign_in.fields.iter().enumerate() {
        let issue = if sign_in.issue_field == Some(field.spec.id) {
            sign_in.issue.as_deref()
        } else {
            None
        };
        c = c.child(field_view(field, issue, sk, narrow, FieldTarget::SignIn(i)));
    }
    let label = if sign_in.busy {
        match sign_in.stage {
            SignInStage::Email => "Sending…",
            SignInStage::Code => "Signing in…",
            SignInStage::Recovery => "Unlocking… this can take a minute",
        }
    } else {
        match sign_in.stage {
            SignInStage::Email => "Send code",
            SignInStage::Code => "Sign in",
            SignInStage::Recovery => "Unlock",
        }
    };
    c.child(
        primary(label, sk)
            .key(WizardPrimaryKey::raw())
            .busy(sign_in.busy)
            .disabled(sign_in.busy)
            .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::SignInSubmit), tx)
            }),
    )
    .child(actions(sign_in, live, sk))
}

fn actions(sign_in: &crate::wizard_login::SignIn, live: bool, sk: &Skin) -> El {
    let mut line = row().w_full().gap(8.0).items_center();
    if sign_in.stage == SignInStage::Recovery {
        if sign_in.after_login {
            // The account is signed in: the only choice is unlock now or skip.
            line = line.child(quiet_button("Skip for now", sk).on_press_tx(
                |s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::SkipRecovery), tx)
                },
            ));
        } else {
            line = line.child(quiet_button("Use email instead", sk).on_press_tx(
                |s: &mut AppState, tx: &mut Tx| {
                    s.update(
                        AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: false }),
                        tx,
                    )
                },
            ));
        }
    } else if !live {
        line = line.child(quiet_button("Use a recovery code", sk).on_press_tx(
            |s: &mut AppState, tx: &mut Tx| {
                s.update(AppMsg::Wizard(WizardMsg::OpenSignIn { recovery: true }), tx)
            },
        ));
    }
    line = line.child(el().grow(1.0));
    if !(live && sign_in.after_login) {
        line = line.child(
            quiet_button("Cancel", sk)
                .key(WizardCancelKey::raw())
                .on_press_tx(|s: &mut AppState, tx: &mut Tx| {
                    s.update(AppMsg::Wizard(WizardMsg::CloseSheet), tx)
                }),
        );
    }
    line
}
