use super::*;

#[test]
fn a_fresh_windows_with_wsl_needs_both_rules() {
    assert_eq!(
        missing_rules("False True False\r\n"),
        Some(vec![Rule::Host, Rule::Wsl])
    );
}

#[test]
fn windows_without_hyper_v_needs_only_the_host_rule() {
    assert_eq!(missing_rules("False False False"), Some(vec![Rule::Host]));
    assert_eq!(missing_rules("True False False"), Some(vec![]));
}

#[test]
fn an_open_firewall_needs_nothing() {
    assert_eq!(missing_rules("True True True\n"), Some(vec![]));
}

#[test]
fn an_answer_that_is_not_three_flags_is_unreadable() {
    assert_eq!(missing_rules(""), None);
    assert_eq!(missing_rules("True True"), None);
    assert_eq!(missing_rules("True Maybe True"), None);
}
