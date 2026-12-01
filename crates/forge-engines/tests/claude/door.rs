use super::door::{Awaiting, Door, Ending, Session};

const IDLE: Session = Session {
    in_turn: false,
    background: false,
    awaiting: Awaiting::Nothing,
};
const BACKGROUND: Session = Session {
    background: true,
    ..IDLE
};
const IN_TURN: Session = Session {
    in_turn: true,
    ..IDLE
};
const STEERING: Session = Session {
    awaiting: Awaiting::Steer,
    ..IDLE
};
const TITLING: Session = Session {
    awaiting: Awaiting::Title,
    ..IDLE
};

#[test]
fn a_plain_reply_closes_input_at_once() {
    assert_eq!(
        Door::Open.after_frame(IN_TURN),
        Door::Open,
        "input stays open while the turn runs"
    );
    assert_eq!(
        Door::Open.after_result(IDLE, Ending::Replied),
        Door::Closed,
        "nothing is on its way after the reply"
    );
    assert!(
        !Door::Closed.after_frame(BACKGROUND).takes_input(),
        "closed input never reopens"
    );
}

#[test]
fn a_reply_with_background_work_ends_the_turn_and_parks_the_session() {
    let parked = Door::Open.after_result(BACKGROUND, Ending::Replied);
    assert_eq!(
        parked,
        Door::Parked,
        "a monitor, shell or agent outlives the reply, so the session parks instead of holding the run"
    );
    assert!(
        !parked.takes_input(),
        "a parked session takes its next message in the run that adopts it"
    );
    assert_eq!(
        parked.after_frame(IN_TURN),
        Door::Parked,
        "parking is final for this run"
    );
}

#[test]
fn a_steer_already_written_is_answered_before_the_session_parks() {
    let held = Door::Open.after_result(
        Session {
            background: true,
            awaiting: Awaiting::Steer,
            ..IDLE
        },
        Ending::Replied,
    );
    assert_eq!(
        held,
        Door::HeldForReply,
        "the steer's turn belongs to this run"
    );
    assert_eq!(
        held.after_frame(Session {
            in_turn: true,
            background: true,
            ..IDLE
        }),
        Door::Open,
        "the steer started its turn"
    );
    assert_eq!(
        held.after_frame(BACKGROUND),
        Door::Parked,
        "a steer that started no turn leaves the jobs to the parked session"
    );
}

#[test]
fn a_reply_waits_for_a_steer_or_title_already_on_its_way() {
    let held = Door::Open.after_result(STEERING, Ending::Replied);
    assert_eq!(held, Door::HeldForReply, "the steer was already written");
    assert_eq!(
        held.after_frame(STEERING),
        Door::HeldForReply,
        "still unanswered"
    );
    assert_eq!(
        held.after_frame(IN_TURN),
        Door::Open,
        "the steer started a turn"
    );
    assert_eq!(
        Door::Open.after_result(TITLING, Ending::Replied),
        Door::HeldForReply,
        "the title answer is waited for"
    );
    assert_eq!(
        held.after_frame(IDLE),
        Door::Closed,
        "a title answer starts no turn, so nothing else would close input"
    );
}

#[test]
fn a_pending_title_does_not_hold_a_run_whose_jobs_outlive_it() {
    assert_eq!(
        Door::Open.after_result(
            Session {
                background: true,
                awaiting: Awaiting::Title,
                ..IDLE
            },
            Ending::Replied
        ),
        Door::Parked,
        "the title answer reaches the parked session"
    );
}

#[test]
fn a_cancelled_turn_closes_input_whatever_is_running() {
    assert_eq!(
        Door::HeldForReply.after_result(
            Session {
                background: true,
                awaiting: Awaiting::Steer,
                ..IDLE
            },
            Ending::Cancelled
        ),
        Door::Closed,
        "the interrupt's result ends the session"
    );
}
