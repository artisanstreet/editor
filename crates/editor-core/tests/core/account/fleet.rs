use artisan_account::network::fleet::Preferences;
use axum::http::StatusCode;
use editor_core::{Clock, Core};
use test_support::editor::{account, core::StubbedHost, forge::empty_state};
use test_support::wait::{LIVENESS, wait_until};

fn shared_account() -> (StubbedHost, String) {
    let mut stub =
        StubbedHost::start_on_this_computer(empty_state(), axum::Router::new(), Clock::system());
    let account_id = stub
        .core
        .account()
        .profile()
        .expect("the component-test Core is signed in")
        .account_id
        .clone();
    let mut setup = Preferences::default();
    setup.complete_setup();
    stub.core.account_mut().publish_fleet(setup, true);
    publish(&mut stub.core, "finish the first setup");
    (stub, account_id)
}

fn publish(core: &mut Core, what: &str) {
    wait_until(what, LIVENESS, || {
        core.drain();
        !core.account().publishing_fleet()
    });
}

fn writes_carrying(account_id: &str, key: &str) -> usize {
    account::fleet_writes(account_id)
        .iter()
        .filter(|keys| keys.iter().any(|sent| sent == key))
        .count()
}

#[test]
fn a_setting_core_refuses_stays_on_this_computer_while_later_settings_still_sync() {
    let (mut stub, account_id) = shared_account();
    let core = &mut stub.core;
    account::refuse_fleet_key(&account_id, "cache_warnings");
    account::fail_fleet_writes(&account_id, StatusCode::SERVICE_UNAVAILABLE, 1);
    core.set_setting("cache_warnings", false.into())
        .expect("turn cache warnings off");
    core.set_setting("share_crashes", false.into())
        .expect("stop sharing crashes");
    publish(core, "sync the setting Core accepts");
    let fleet = core.account().fleet().expect("Core answered");
    assert!(fleet.preferences.matches("share_crashes", &false.into()));
    assert!(!fleet.preferences.matches("cache_warnings", &false.into()));
    assert_eq!(core.settings().get("cache_warnings"), Some(&false.into()));
    assert!(
        account::fleet_writes(&account_id)
            .iter()
            .any(|keys| keys.len() == 2),
        "the refused setting was merged with a later change before Core refused it"
    );
    let attempts = writes_carrying(&account_id, "cache_warnings");

    core.set_setting("high_contrast", true.into())
        .expect("raise the contrast");
    publish(core, "sync a later setting");
    let fleet = core.account().fleet().expect("Core answered");
    assert!(fleet.preferences.matches("high_contrast", &true.into()));
    assert_eq!(writes_carrying(&account_id, "cache_warnings"), attempts);
    assert_eq!(core.settings().get("cache_warnings"), Some(&false.into()));

    core.set_setting("cache_warnings", true.into())
        .expect("turn cache warnings back on");
    publish(core, "offer the changed setting to Core again");
    assert_eq!(writes_carrying(&account_id, "cache_warnings"), attempts + 1);
}

#[test]
fn a_setting_core_could_not_take_for_a_moment_reaches_it_on_a_later_try() {
    let (mut stub, account_id) = shared_account();
    let core = &mut stub.core;
    account::fail_fleet_writes(&account_id, StatusCode::SERVICE_UNAVAILABLE, 1);
    let before = account::fleet_writes(&account_id).len();
    core.set_setting("share_crashes", false.into())
        .expect("stop sharing crashes");
    publish(core, "retry after Core recovers");
    let fleet = core.account().fleet().expect("Core answered");
    assert!(fleet.preferences.matches("share_crashes", &false.into()));
    assert_eq!(account::fleet_writes(&account_id).len(), before + 2);
}

#[test]
fn a_device_setting_neither_leaves_this_device_nor_arrives_from_another() {
    let (mut stub, account_id) = shared_account();
    let core = &mut stub.core;
    let before = account::fleet_writes(&account_id).len();
    core.set_setting("notifications", false.into())
        .expect("turn notifications off");
    assert!(!core.account().publishing_fleet());
    assert_eq!(account::fleet_writes(&account_id).len(), before);
    core.set_setting("high_contrast", true.into())
        .expect("raise the contrast");
    publish(core, "sync the setting the account shares");
    assert_eq!(writes_carrying(&account_id, "notifications"), 0);
    assert_eq!(core.settings().get("notifications"), Some(&false.into()));
}
