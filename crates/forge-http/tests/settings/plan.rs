use super::{Base, Change, Step, plan};

const OLD: Base<'_> = Base::Applied {
    revision: 3,
    fingerprint: "old",
};

#[test]
fn an_edit_survives_a_removal_elsewhere_and_a_removal_yields_to_a_newer_edit() {
    let removed = Some(Change::Removed { revision: 5 });
    let edited = Some(Change::Set {
        revision: 5,
        fingerprint: "theirs",
    });
    assert_eq!(plan(OLD, removed, Some("mine")), Step::Push { previous: 5 });
    assert_eq!(
        plan(OLD, removed, Some("old")),
        Step::Delete { revision: 5 }
    );
    assert_eq!(plan(OLD, edited, None), Step::Apply { revision: 5 });
    assert_eq!(plan(OLD, edited, Some("mine")), Step::Push { previous: 5 });
}

#[test]
fn a_joining_computer_takes_the_accounts_value_and_shares_what_the_account_lacks() {
    let theirs = Some(Change::Set {
        revision: 5,
        fingerprint: "theirs",
    });
    assert_eq!(
        plan(Base::Unknown, theirs, Some("mine")),
        Step::Apply { revision: 5 }
    );
    assert_eq!(
        plan(Base::Unknown, None, Some("mine")),
        Step::Push { previous: 0 }
    );
}

#[test]
fn a_setting_added_back_after_its_removal_replaces_the_removal() {
    let base = Base::Removed { revision: 4 };
    assert_eq!(plan(base, None, None), Step::Keep);
    assert_eq!(plan(base, None, Some("new")), Step::Push { previous: 4 });
}
