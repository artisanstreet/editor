use super::{declined, rerouted};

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
fn a_refusal_names_the_engine_and_keeps_its_reason() {
    assert_eq!(declined("Codex", Some(" ")), "Codex declined this request.");
    assert_eq!(
        declined("Claude", Some("Cyber safeguards flagged this message.")),
        "Claude declined this request. Cyber safeguards flagged this message."
    );
}
