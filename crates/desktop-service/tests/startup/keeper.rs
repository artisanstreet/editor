use super::{
    Forge, ParseForgeError,
    keeper::{Keeper, Owner, Process, RESTART_DELAY, Step},
};
use std::time::Duration;

struct Computer {
    keeper: Keeper,
    now: Duration,
}

impl Computer {
    const fn started() -> Self {
        Self {
            keeper: Keeper::Fresh,
            now: Duration::ZERO,
        }
    }

    fn sees(&mut self, owner: Owner, process: Process) -> Step {
        let (keeper, step) = self.keeper.next(self.now, owner, process);
        self.keeper = keeper;
        step
    }

    fn before_sign_in(&mut self) {
        assert_eq!(self.sees(Owner::SignedOut, Process::Absent), Step::Start);
        assert_eq!(self.sees(Owner::SignedOut, Process::Starting), Step::Wait);
        assert_eq!(self.sees(Owner::SignedOut, Process::Running(7)), Step::Wait);
    }
}

#[test]
fn forge_runs_before_sign_in_and_then_moves_to_the_owners_session() {
    let mut computer = Computer::started();
    computer.before_sign_in();
    assert_eq!(
        computer.sees(Owner::SignedIn, Process::Running(7)),
        Step::Stop(7)
    );
    assert_eq!(computer.sees(Owner::SignedIn, Process::Absent), Step::Wait);
    assert_eq!(
        computer.sees(Owner::SignedIn, Process::Running(8)),
        Step::Wait
    );
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Crashed),
        Step::Start
    );
}

#[test]
fn a_forge_that_was_still_starting_at_sign_in_also_moves() {
    let mut computer = Computer::started();
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Absent),
        Step::Start
    );
    assert_eq!(
        computer.sees(Owner::SignedIn, Process::Starting),
        Step::Wait
    );
    assert_eq!(
        computer.sees(Owner::SignedIn, Process::Running(7)),
        Step::Stop(7)
    );
}

#[test]
fn an_update_before_sign_in_moves_the_replacement() {
    let mut computer = Computer::started();
    computer.before_sign_in();
    assert_eq!(computer.sees(Owner::SignedOut, Process::Absent), Step::Wait);
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Running(9)),
        Step::Wait
    );
    assert_eq!(
        computer.sees(Owner::SignedIn, Process::Running(9)),
        Step::Stop(9)
    );
}

#[test]
fn a_forge_stopped_on_purpose_stays_stopped_until_the_owner_leaves_again() {
    let mut computer = Computer::started();
    computer.before_sign_in();
    assert_eq!(computer.sees(Owner::SignedOut, Process::Absent), Step::Wait);
    computer.now += RESTART_DELAY * 2;
    assert_eq!(computer.sees(Owner::SignedOut, Process::Absent), Step::Wait);
    assert_eq!(computer.sees(Owner::SignedIn, Process::Absent), Step::Wait);
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Absent),
        Step::Start
    );
}

#[test]
fn a_crashed_or_failing_forge_starts_again_after_a_pause() {
    let mut computer = Computer::started();
    computer.before_sign_in();
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Crashed),
        Step::Wait
    );
    computer.now += RESTART_DELAY / 2;
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Crashed),
        Step::Wait
    );
    computer.now += RESTART_DELAY;
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Crashed),
        Step::Start
    );
    assert_eq!(computer.sees(Owner::SignedOut, Process::Absent), Step::Wait);
    computer.now += RESTART_DELAY;
    assert_eq!(
        computer.sees(Owner::SignedOut, Process::Absent),
        Step::Start
    );
}

#[test]
fn the_startup_command_keeps_every_path_and_refuses_anything_else() {
    let forge = Forge {
        program: "/Users/a b/forge".into(),
        data: "/Users/a b/data".into(),
        log: "/Users/a b/forge.log".into(),
        process_record: "/Users/a b/data/forge.pid".into(),
    };
    let [_, paths @ ..] = forge.arguments();
    assert_eq!(Forge::parse(paths.clone()), Ok(forge));
    assert_eq!(
        Forge::parse(paths.iter().take(3).cloned()),
        Err(ParseForgeError)
    );
    assert_eq!(
        Forge::parse(paths.into_iter().chain(["more".into()])),
        Err(ParseForgeError)
    );
}
