use super::*;

#[test]
fn claude_max_takes_its_weight_from_the_rate_limit_tier() {
    assert_eq!(
        claude("max", Some("default_claude_max_20x")),
        known(Plan::ClaudeUltra)
    );
    assert_eq!(
        claude("max", Some("default_claude_max_5x")),
        known(Plan::ClaudeMax)
    );
    assert_eq!(claude("pro", None), known(Plan::ClaudePro));
}

#[test]
fn claude_max_without_a_tier_is_never_guessed() {
    assert_eq!(claude("max", None), unrecognised("max/no tier"));
    assert_eq!(
        claude("max", Some("default_claude_max_50x")),
        unrecognised("max/default_claude_max_50x")
    );
    assert_eq!(claude("mystery", None), unrecognised("mystery/no tier"));
}

#[test]
fn chatgpt_plan_types_keep_the_raw_value_when_unknown() {
    assert_eq!(chatgpt("prolite"), known(Plan::ChatgptPro100));
    assert_eq!(chatgpt("pro"), known(Plan::ChatgptPro200));
    assert_eq!(chatgpt("ultra_max"), unrecognised("ultra_max"));
}
