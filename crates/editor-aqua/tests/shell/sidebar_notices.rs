use super::{Action, Request, SidebarNotices, UNDO};
use crate::composer::draft_pictures::DraftPictures;
use crate::composer::draft_session::DraftHome;
use crate::composer::persistence::DraftSessions;
use crate::composer::shelf::{DraftId, DraftKeeper};
use crate::core::{ConnectionStatus, Core, HostId, Problem};
use crate::frame::notice_stack::{height, place};
use crate::ui::theme::ArtisanTheme;
use test_support::editor::core::{connect, remote_host, test_core};

fn unreachable_host(core: &mut Core) -> HostId {
    let config = remote_host("studio");
    connect(core, &config);
    core.host_mut(&config.id).unwrap().status = offline();
    config.id
}

fn offline() -> ConnectionStatus {
    ConnectionStatus::Offline {
        attempt: 1,
        reason: Problem::new("Lost the connection to Forge."),
        fault: Some(crate::core::client::ForgeFault::Unreachable),
    }
}

fn shows_offline(notices: &SidebarNotices, core: &Core) -> bool {
    let directory = tempfile::tempdir().unwrap();
    let sessions = DraftSessions::open(directory.path(), DraftKeeper::ThisComputer);
    let pictures = DraftPictures::new(&sessions);
    notices
        .view(
            &ArtisanTheme::resolved(),
            core,
            &[],
            &pictures,
            core.clock().now(),
        )
        .offline
        .is_some()
}

#[test]
fn a_dismissed_computer_is_mentioned_again_the_next_time_it_goes_away() {
    let directory = tempfile::tempdir().unwrap();
    let mut core = test_core(directory.path());
    let host = unreachable_host(&mut core);
    let mut notices = SidebarNotices::default();
    assert!(shows_offline(&notices, &core));

    notices
        .actions
        .borrow_mut()
        .push(Action::Dismiss(host.clone()));
    notices.dispatch(&core, true);
    assert!(!shows_offline(&notices, &core));

    core.host_mut(&host).unwrap().status = ConnectionStatus::Live;
    notices.dispatch(&core, true);
    core.host_mut(&host).unwrap().status = offline();
    assert!(shows_offline(&notices, &core));
}

fn draft(directory: &std::path::Path, core: &Core, host: &HostId) -> DraftId {
    let mut sessions = DraftSessions::open(directory, DraftKeeper::ThisComputer);
    sessions
        .lease(DraftHome::NewThread, core.host(host).unwrap())
        .id()
        .clone()
}

#[test]
fn a_discarded_draft_is_only_removed_once_undo_has_run_out() {
    let directory = tempfile::tempdir().unwrap();
    let clock = test_support::clock::ManualClock::starting_at(1);
    let mut core =
        test_support::editor::core::test_core_with_clock(directory.path(), clock.clock());
    let host = unreachable_host(&mut core);
    let (undone, removed) = (
        draft(directory.path(), &core, &host),
        draft(directory.path(), &core, &host),
    );
    let mut notices = SidebarNotices::default();
    notices.actions.borrow_mut().extend([
        Action::Discard(undone.clone()),
        Action::Discard(removed.clone()),
    ]);
    assert!(notices.dispatch(&core, true).requests.is_empty());
    notices.actions.borrow_mut().push(Action::Undo(undone));
    notices.dispatch(&core, true);
    clock.advance(UNDO);
    assert_eq!(
        notices.dispatch(&core, true).requests,
        [Request::Discard(removed)]
    );
}

#[test]
fn a_folded_stack_stays_one_card_tall_plus_its_peeking_edges_however_many_it_holds() {
    let folded = |count| height(count, 32.0, 0.0);
    assert!(folded(1) < folded(2) && folded(2) < folded(3));
    assert!((folded(3) - folded(40)).abs() < f32::EPSILON);
    assert!(height(40, 32.0, 1.0) >= 40.0 * 32.0);
    assert!(place(7, 32.0, 0.0).opacity.abs() < f32::EPSILON);
    assert!((place(7, 32.0, 1.0).opacity - 1.0).abs() < f32::EPSILON);
}
