use super::{Policy, is_downgrade, rerouted};
use artisan_api::NoticeKind;

#[test]
fn codex_and_claude_flags_carry_a_readable_reason() {
    let flagged = |from: &str, to: &str, reason: Option<&str>| NoticeKind::Reroute {
        model: to.to_owned(),
        from: Some(from.to_owned()),
        reason: reason.map(str::to_owned),
    };
    assert_eq!(
        rerouted("gpt-6.2", "gpt-5.6", "highRiskCyberActivity", None),
        (
            flagged("gpt-6.2", "gpt-5.6", Some("high risk cyber activity")),
            "Stopped before gpt-5.6 could answer instead of gpt-6.2.".to_owned()
        )
    );
    assert_eq!(
        rerouted(
            "claude-opus-5-5",
            "claude-fable-5-2",
            "cryptanalysis",
            Some(" Flagged by a classifier. ")
        ),
        (
            flagged("claude-opus-5-5", "claude-fable-5-2", Some("cryptanalysis")),
            "claude-fable-5-2 answered instead of claude-opus-5-5. Flagged by a classifier."
                .to_owned()
        )
    );
    assert_eq!(rerouted("m", "m", " ", None).0, flagged("m", "m", None));
}

#[test]
fn only_a_model_that_keeps_up_is_not_a_downgrade() {
    for (from, to) in [
        ("claude-opus-5-5", "claude-opus-5"),
        ("claude-opus-5-5", "claude-opus-4-8"),
        ("claude-opus-5-5[1m]", "claude-sonnet-5-5"),
        ("claude-fable-5-2", "claude-opus-5-5"),
        ("claude-haiku-5-5", "claude-opus-4-8"),
        ("gpt-6.2", "gpt-5.6"),
        ("gpt-6.2", "gpt-6.2-mini"),
        ("gpt-6.2", "something-else"),
    ] {
        assert!(is_downgrade(from, to), "{from} to {to}");
    }
    for (from, to) in [
        ("claude-opus-5-5", "claude-fable-5-2"),
        ("claude-opus-5-5", "claude-opus-5-5-20260901"),
        ("claude-opus-4-8", "claude-opus-5"),
        ("gpt-5.6", "gpt-6.2"),
    ] {
        assert!(!is_downgrade(from, to), "{from} to {to}");
    }
}

#[test]
fn a_refusal_preserves_the_explanation_without_guessing_a_policy() {
    assert_eq!(
        Policy::Other.refusal(Some(" ")),
        "The model’s safeguards flagged this request."
    );
    assert_eq!(
        Policy::Cyber.refusal(Some("  Blocked by policy  ")),
        "The model’s safeguards flagged this request because it could help someone carry out a cyberattack.\n\nBlocked by policy"
    );
}
