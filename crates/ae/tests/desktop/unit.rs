use super::{AccessArg, DesktopChoice, Next, Person, Presence, State, lines, next, report};
use desktop_service::platform::ServiceStatus;

fn running(version: &str) -> ServiceStatus {
    ServiceStatus::Running {
        version: version.to_owned(),
    }
}

#[test]
fn installing_asks_a_person_once_and_never_surprises_a_script() {
    for (choice, presence, outdated, person, expected) in [
        (None, Presence::Absent, false, Person::Asked, Next::Ask),
        (None, Presence::Absent, false, Person::Absent, Next::Leave),
        (None, Presence::Ours, true, Person::Absent, Next::SetUp),
        (None, Presence::Ours, false, Person::Asked, Next::Leave),
        (
            None,
            Presence::AnotherInstallation,
            true,
            Person::Asked,
            Next::Leave,
        ),
        (
            Some(DesktopChoice::Setup),
            Presence::Absent,
            false,
            Person::Absent,
            Next::SetUp,
        ),
        (
            Some(DesktopChoice::Skip),
            Presence::Ours,
            true,
            Person::Asked,
            Next::Leave,
        ),
    ] {
        assert_eq!(
            next(choice, presence, outdated, person),
            expected,
            "{choice:?} {presence:?} {outdated} {person:?}"
        );
    }
}

#[test]
fn a_service_from_another_release_asks_to_be_updated() {
    let old = report(
        running("0.0.5"),
        Some("0.0.6".into()),
        true,
        Some(AccessArg::Ask),
        Some(true),
    );
    assert!(old.needs_update);
    assert!(
        lines(&old)
            .iter()
            .any(|line| line.contains("ae desktop update"))
    );
    let same = report(running("0.0.6"), Some("0.0.6".into()), true, None, None);
    assert!(!same.needs_update);
}

#[test]
fn a_removed_service_shows_no_leftover_access() {
    let gone = report(
        ServiceStatus::Missing,
        Some("0.0.5".into()),
        true,
        Some(AccessArg::Unattended),
        Some(false),
    );
    assert_eq!(gone.state, State::NotInstalled);
    assert_eq!(gone.access, None);
    assert!(gone.can_install);
}
