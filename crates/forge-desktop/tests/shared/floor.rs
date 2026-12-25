use super::{Entrant, Floor};
use crate::shared::Action;
use artisan_api::{
    ThreadId,
    desktop::shared::{
        Control, ControlCommand, ControlFailure, Display, DisplayId, Displays, Event, Extent,
        Holder, InputFailure, KeyChange, Modifiers, Obstacle, ParticipantId, PhysicalKey, Position,
        Prompt, Rotation, Scale, Scene, Stage,
    },
};
use std::time::Duration;
use tokio::time::{Instant, advance};

const DESKTOP: Stage = Stage::Showing {
    scene: Scene::Desktop,
    control: Control::Possible,
};

fn displays() -> Displays {
    let id = DisplayId::stable("one");
    Displays::new(
        id,
        vec![Display {
            id,
            name: "One".to_owned(),
            position: Position { x: 0, y: 0 },
            pixels: Extent {
                width: 100,
                height: 80,
            },
            scale: Scale::try_from(100).expect("a valid scale"),
            rotation: Rotation::Upright,
        }],
    )
    .expect("one display")
}

fn floor() -> (Floor, ParticipantId, ParticipantId) {
    let mut floor = Floor::default();
    floor.show(DESKTOP);
    let person = floor.join(Entrant::Person {
        name: "Laptop".to_owned(),
    });
    let agent = floor.join(Entrant::Agent {
        name: "Agent".to_owned(),
        thread: ThreadId::new(),
    });
    (floor, person, agent)
}

fn hold_a() -> Vec<Event> {
    vec![Event::Key {
        key: PhysicalKey::try_from(4).expect("the A key"),
        change: KeyChange::Down,
        modifiers: Modifiers::NONE,
    }]
}

fn releases_a(actions: &[Action]) -> bool {
    actions.iter().any(
        |action| matches!(action, Action::Key { key, change: KeyChange::Up } if key.usage() == 4),
    )
}

#[tokio::test(start_paused = true)]
async fn a_person_who_starts_typing_takes_over_and_the_agents_keys_are_let_go() {
    let (mut floor, person, agent) = floor();
    let now = Instant::now();
    floor
        .control(agent, ControlCommand::Request, now)
        .expect("nobody is in control");
    floor
        .input(agent, hold_a(), &displays(), now)
        .expect("the agent is in control");
    floor
        .input(person, vec![Event::ReleaseAll], &displays(), now)
        .expect("a viewer losing focus can always let go");
    assert_eq!(floor.roster(person, now).holder, Holder::Participant(agent));
    let outcome = floor
        .input(person, hold_a(), &displays(), now)
        .expect("people take over from agents");
    assert!(releases_a(&outcome.actions));
    assert_eq!(
        floor.roster(person, now).holder,
        Holder::Participant(person)
    );
    assert_eq!(
        floor.input(agent, hold_a(), &displays(), now).err(),
        Some(InputFailure::NotHolding)
    );
    assert_eq!(
        floor.control(agent, ControlCommand::Take, now),
        Err(ControlFailure::AgentCannotTake)
    );
    advance(Duration::from_secs(6)).await;
    floor.settle(Instant::now());
    assert_eq!(
        floor.roster(person, Instant::now()).holder,
        Holder::Participant(person),
        "a person holding a key down keeps control"
    );
    floor.let_go(person);
    floor.settle(Instant::now());
    assert_eq!(
        floor.roster(person, Instant::now()).holder,
        Holder::Participant(agent),
        "the waiting agent continues once the person is idle"
    );
}

#[tokio::test(start_paused = true)]
async fn someone_moving_the_real_mouse_stops_an_agent_until_they_are_idle() {
    let (mut floor, person, agent) = floor();
    let now = Instant::now();
    floor
        .control(agent, ControlCommand::Request, now)
        .expect("nobody is in control");
    floor
        .input(agent, hold_a(), &displays(), now)
        .expect("the agent is in control");
    assert!(releases_a(&floor.touch(now)));
    assert_eq!(
        floor.roster(person, now).holder,
        Holder::SomeoneAtTheComputer
    );
    advance(Duration::from_secs(4)).await;
    floor.settle(Instant::now());
    assert_eq!(
        floor
            .input(agent, hold_a(), &displays(), Instant::now())
            .err(),
        Some(InputFailure::NotHolding)
    );
    advance(Duration::from_secs(2)).await;
    floor.settle(Instant::now());
    floor
        .input(agent, hold_a(), &displays(), Instant::now())
        .expect("the agent continues");
}

#[tokio::test(start_paused = true)]
async fn agents_lose_the_lock_screen_and_administrator_prompts_but_people_keep_them() {
    let (mut floor, person, agent) = floor();
    let now = Instant::now();
    floor
        .control(agent, ControlCommand::Request, now)
        .expect("nobody is in control");
    floor
        .input(agent, hold_a(), &displays(), now)
        .expect("the agent is in control");
    for scene in [
        Scene::Protected(Prompt::Administrator),
        Scene::Locked,
        Scene::SignIn,
    ] {
        floor.show(Stage::Showing {
            scene,
            control: Control::Possible,
        });
        floor
            .input(agent, hold_a(), &displays(), now)
            .expect_err("agents only use an unlocked desktop");
        assert_eq!(
            floor.control(agent, ControlCommand::Request, now),
            Err(ControlFailure::PeopleOnly)
        );
        floor
            .input(person, hold_a(), &displays(), now)
            .expect("people keep control");
        assert_eq!(
            floor.control(person, ControlCommand::Give { to: agent }, now),
            Err(ControlFailure::PeopleOnly)
        );
    }
    floor.show(Stage::Showing {
        scene: Scene::SignIn,
        control: Control::Blocked(Obstacle::SystemForbids),
    });
    assert_eq!(
        floor.input(person, hold_a(), &displays(), now).err(),
        Some(InputFailure::Blocked(Obstacle::SystemForbids))
    );
}

#[tokio::test(start_paused = true)]
async fn two_people_hand_control_over_and_a_leaving_viewer_lets_go() {
    let (mut floor, first, _) = floor();
    let second = floor.join(Entrant::Person {
        name: "Phone".to_owned(),
    });
    let now = Instant::now();
    floor
        .input(first, hold_a(), &displays(), now)
        .expect("nobody is in control");
    assert_eq!(
        floor.input(second, hold_a(), &displays(), now).err(),
        Some(InputFailure::NotHolding)
    );
    floor
        .control(second, ControlCommand::Request, now)
        .expect("people can ask");
    assert_eq!(floor.roster(first, now).asking, [second]);
    let released = floor
        .control(first, ControlCommand::Give { to: second }, now)
        .expect("the holder can give control");
    assert!(releases_a(&released));
    assert!(floor.roster(first, now).asking.is_empty());
    let released = floor
        .control(first, ControlCommand::Take, now)
        .expect("people can take control back");
    assert!(released.is_empty());
    floor
        .input(first, hold_a(), &displays(), now)
        .expect("the first viewer is in control");
    assert!(releases_a(&floor.leave(first)));
    assert_eq!(floor.roster(second, now).holder, Holder::Nobody);
}
