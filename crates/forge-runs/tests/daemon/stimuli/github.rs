use super::{Pull, collect};
use artisan_api::daemon::board::Trigger;

#[test]
fn verifies_the_head_and_groups_current_failures_separately_from_review_requests() {
    let prs:Vec<Pull>=serde_json::from_str(r#"[{"number":4,"headRefOid":"current","url":"https://github.com/org/project/pull/4",
        "statusCheckRollup":[{"name":"Mac","conclusion":"FAILURE"},{"context":"Windows","state":"SUCCESS"},{"name":"Tests","conclusion":"TIMED_OUT"}],
        "reviewDecision":"CHANGES_REQUESTED","reviews":[{"id":"review-3","state":"CHANGES_REQUESTED"}]}]"#).unwrap();
    assert!(collect(&prs, "older", true, true).is_empty());
    assert!(collect(&prs, "current", false, false).is_empty());
    let checks = collect(&prs, "current", true, false);
    assert!(
        matches!(&checks[..],[Trigger::Check{name,..}] if name.contains("Mac") && name.contains("Tests") && !name.contains("Windows"))
    );
    let reviews = collect(&prs, "current", false, true);
    assert!(matches!(&reviews[..],[Trigger::Review{review,..}] if review=="review-3"));
}
