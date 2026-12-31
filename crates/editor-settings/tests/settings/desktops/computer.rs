use super::{Standing, Step, summary};
use artisan_api::desktop::computer::{Allowed, Report, State};

fn offer(state: State, allowed: Allowed, needs_update: bool, can_install: bool) -> Option<Step> {
    let report = Report {
        state,
        version: Some("0.0.7".to_owned()),
        forge_version: Some("0.0.7".to_owned()),
        needs_update,
        can_install,
        access: None,
        starts_before_sign_in: None,
        allowed,
    };
    summary(&Standing::Known(report)).1.map(|offer| offer.step)
}

#[test]
fn the_page_offers_the_one_step_that_makes_this_computer_reachable() {
    for (state, allowed, outdated, installable, expected) in [
        (
            State::NotInstalled,
            Allowed::Fully,
            false,
            true,
            Some(Step::SetUp),
        ),
        (State::NotInstalled, Allowed::Fully, false, false, None),
        (State::OnWindows, Allowed::Fully, false, false, None),
        (
            State::Stopped,
            Allowed::Fully,
            false,
            true,
            Some(Step::SetUp),
        ),
        (
            State::Running,
            Allowed::NotToShow,
            true,
            true,
            Some(Step::SetUp),
        ),
        (
            State::Running,
            Allowed::NotToShow,
            false,
            true,
            Some(Step::AskForPermissions),
        ),
        (
            State::Running,
            Allowed::OnlyToShow,
            false,
            true,
            Some(Step::AskForPermissions),
        ),
        (State::Running, Allowed::Fully, false, true, None),
    ] {
        assert_eq!(
            offer(state, allowed, outdated, installable),
            expected,
            "{state:?} {allowed:?} {outdated} {installable}"
        );
    }
}
