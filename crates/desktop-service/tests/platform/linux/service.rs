use super::settled;
use crate::{
    broker::Settings,
    ipc::{Access, Account},
};

#[test]
fn an_update_keeps_access_and_a_new_owner_starts_by_asking() {
    let kept = Settings {
        owner: Account::new("1000"),
        access: Access::Unattended,
    };
    assert_eq!(settled(Some(kept.clone()), &Account::new("1000")), kept);
    let changed = settled(Some(kept), &Account::new("1001"));
    assert_eq!(changed.owner, Account::new("1001"));
    assert_eq!(changed.access, Access::AskSomeone);
    assert_eq!(
        settled(None, &Account::new("1001")).access,
        Access::AskSomeone
    );
}
