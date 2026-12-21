use editor_aqua::core::account::{
    AccountPhase, Approval, Challenge, Factor, PhoneWait, SecondFactor, SessionEnd,
};
use editor_aqua::frame::sign_in::model::{
    EmailProblem, Feedback, Page, Provider, Step, View, checked_email, feedback_of, instruction_of,
    locked, page_of, view_of,
};

fn approval(challenge: Challenge) -> Approval {
    Approval {
        request_id: "request".into(),
        request_secret: "secret".into(),
        email: "you@artisan.email".into(),
        challenge,
    }
}

#[test]
fn emails_are_trimmed_and_checked_for_shape() {
    assert_eq!(
        checked_email("  you@artisan.email "),
        Ok("you@artisan.email")
    );
    assert_eq!(checked_email("   "), Err(EmailProblem::Missing));
    for malformed in [
        "you",
        "you@",
        "@artisan.email",
        "you@artisan",
        "you@artisan.",
        "a@b@c.d",
        "y ou@artisan.email",
    ] {
        assert_eq!(
            checked_email(malformed),
            Err(EmailProblem::Malformed),
            "{malformed}"
        );
    }
}

#[test]
fn second_factor_codes_split_into_authenticator_and_recovery() {
    assert_eq!(
        SecondFactor::parse(" 123456 "),
        Some(SecondFactor::Authenticator("123456".into()))
    );
    assert_eq!(
        SecondFactor::parse("12345"),
        Some(SecondFactor::Recovery("12345".into()))
    );
    assert_eq!(
        SecondFactor::parse("abcd-efgh"),
        Some(SecondFactor::Recovery("abcd-efgh".into()))
    );
    assert_eq!(SecondFactor::parse("  "), None);
}

#[test]
fn approval_without_two_step_finishes_on_the_email_page() {
    let view = view_of(
        &AccountPhase::EmailApproved {
            approval: approval(Challenge::None),
            rejected: None,
        },
        None,
    );
    assert_eq!(view, View::Approved);
    assert_eq!(page_of(&view), Page::Email);
    assert!(locked(&view));
}

#[test]
fn a_rejected_code_returns_to_the_code_page_with_a_factor_specific_error() {
    let view = view_of(
        &AccountPhase::EmailApproved {
            approval: approval(Challenge::Authenticator),
            rejected: Some(Factor::Recovery),
        },
        None,
    );
    assert_eq!(
        view,
        View::SecondFactor {
            step: Step::Rejected(Factor::Recovery),
            challenge: Challenge::Authenticator,
        }
    );
    assert_eq!(page_of(&view), Page::Code);
    assert!(!locked(&view));
    assert!(
        matches!(feedback_of(&view), Feedback::Error(message) if message.contains("recovery code"))
    );
}

#[test]
fn verifying_a_code_locks_the_code_page() {
    let view = view_of(
        &AccountPhase::Finalizing {
            approval: approval(Challenge::Authenticator),
            factor: SecondFactor::parse("123456"),
        },
        None,
    );
    assert_eq!(
        view,
        View::SecondFactor {
            step: Step::Verifying,
            challenge: Challenge::Authenticator,
        }
    );
    assert!(locked(&view));
    assert_eq!(feedback_of(&view), Feedback::None);
}

#[test]
fn the_signed_out_form_reports_the_email_problem() {
    let signed_out = AccountPhase::SignedOut { ended: None };
    let view = view_of(&signed_out, Some(EmailProblem::Missing));
    assert!(!locked(&view));
    assert!(matches!(feedback_of(&view), Feedback::Error(_)));
    assert_eq!(feedback_of(&view_of(&signed_out, None)), Feedback::None);
}

#[test]
fn the_form_says_why_the_session_ended_until_the_email_needs_fixing() {
    for ended in [SessionEnd::Expired, SessionEnd::AccountGone] {
        let phase = AccountPhase::SignedOut { ended: Some(ended) };
        assert_eq!(
            feedback_of(&view_of(&phase, None)),
            Feedback::Error(ended.message().to_owned())
        );
        assert_eq!(
            feedback_of(&view_of(&phase, Some(EmailProblem::Malformed))),
            feedback_of(&view_of(
                &AccountPhase::SignedOut { ended: None },
                Some(EmailProblem::Malformed)
            )),
            "an email problem replaces the reason"
        );
    }
}

#[test]
fn waiting_on_the_browser_keeps_the_form_open_and_says_where_to_continue() {
    let view = view_of(
        &AccountPhase::Browser {
            provider: Provider::GitHub,
        },
        None,
    );
    assert_eq!(
        view,
        View::Browser {
            provider: Provider::GitHub
        }
    );
    assert_eq!(page_of(&view), Page::Email);
    assert!(!locked(&view));
    assert!(matches!(feedback_of(&view), Feedback::Success(message) if message.contains("GitHub")));
}

#[test]
fn locked_sign_in_attempts_keep_cancellation_available() {
    use editor_aqua::frame::sign_in::model::cancellable;
    for view in [
        View::Sending,
        View::Waiting,
        View::Approved,
        View::Finishing,
        View::SecondFactor {
            step: Step::Verifying,
            challenge: Challenge::Authenticator,
        },
    ] {
        assert!(locked(&view));
        assert!(cancellable(&view), "{view:?}");
    }
    assert!(cancellable(&View::Browser {
        provider: Provider::Google
    }));
    assert!(!cancellable(&View::Form {
        problem: None,
        ended: None
    }));
    assert!(!cancellable(&View::Restoring));
}

#[test]
fn a_phone_approval_opens_the_code_page_with_its_own_instruction() {
    let waiting = Challenge::Phone(PhoneWait::Showing {
        label: "Pixel".into(),
        code: "abcdef123456".into(),
        authenticator: false,
    });
    let view = view_of(
        &AccountPhase::EmailApproved {
            approval: approval(waiting),
            rejected: None,
        },
        None,
    );
    assert_eq!(page_of(&view), Page::Code);
    assert!(
        !locked(&view),
        "a recovery code can be entered while waiting"
    );
    let instruction = instruction_of(&view).expect("the code page has an instruction");
    assert!(instruction.contains("Pixel"), "{instruction}");
    assert!(instruction.contains("abcdef123456"), "{instruction}");
    assert!(instruction.contains("recovery code"), "{instruction}");
    assert!(!instruction.contains("authenticator"), "{instruction}");
    assert_ne!(
        Some(instruction),
        instruction_of(&view_of(
            &AccountPhase::EmailApproved {
                approval: approval(Challenge::Phone(PhoneWait::Declined)),
                rejected: None,
            },
            None,
        ))
    );
}
