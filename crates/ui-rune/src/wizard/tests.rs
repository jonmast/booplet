//! The wizard's unit tests (booplet-8zm).

use super::*;

mod wizard_tests {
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
