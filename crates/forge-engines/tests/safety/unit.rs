use super::{Policy, rerouted};

#[test]
fn codex_and_claude_reroutes_read_the_same() {
    assert_eq!(
        rerouted("gpt-6.2", "highRiskCyberActivity", None),
        "gpt-6.2 handed this turn off (high risk cyber activity)."
    );
    assert_eq!(
        rerouted(
            "claude-opus-5-5",
            "cyber",
            Some("Cyber safeguards flagged this message.")
        ),
        "claude-opus-5-5 handed this turn off (cyber). Cyber safeguards flagged this message."
    );
    assert_eq!(rerouted("m", "", None), "m handed this turn off.");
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
