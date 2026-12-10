use super::resident::{Heard, Stay, settled_statuses};
use crate::EngineEvent;
use artisan_api::Status;

const JOBS: Heard = Heard {
    turn_active: false,
    background: true,
};
const QUIET: Heard = Heard {
    turn_active: false,
    background: false,
};

#[test]
fn a_parked_session_wakes_once_claude_starts_a_turn_or_replies() {
    assert_eq!(
        Stay::Working.after(JOBS),
        Stay::Working,
        "jobs keep it parked"
    );
    assert_eq!(
        Stay::Working.after(QUIET),
        Stay::Settling,
        "the last job ending gives its report time to start a turn"
    );
    assert_eq!(
        Stay::Settling.after(JOBS),
        Stay::Working,
        "new work cancels the countdown"
    );
    assert_eq!(
        Stay::Settling.after(Heard {
            turn_active: true,
            ..QUIET
        }),
        Stay::Woken,
        "the report's turn needs a run"
    );
    assert_eq!(
        Stay::Working.after(Heard {
            turn_active: true,
            ..JOBS
        }),
        Stay::Woken,
        "a reply or turn while jobs remain still needs a run"
    );
    assert_eq!(
        Stay::Woken.after(QUIET),
        Stay::Woken,
        "a woken session waits for its run whatever happens next"
    );
}

#[test]
fn a_closing_session_reports_the_last_terminal_status_of_each_item() {
    let settled = settled_statuses([
        EngineEvent::Status {
            key: "bash1".to_owned(),
            status: Status::Running,
        },
        EngineEvent::Status {
            key: "agent1".to_owned(),
            status: Status::Done,
        },
        EngineEvent::Status {
            key: "bash1".to_owned(),
            status: Status::Failed,
        },
        EngineEvent::Status {
            key: "monitor".to_owned(),
            status: Status::Running,
        },
    ]);
    assert_eq!(
        settled,
        vec![
            ("bash1".to_owned(), Status::Failed),
            ("agent1".to_owned(), Status::Done),
        ],
        "only finished items are reported; Forge cancels the rest"
    );
}
