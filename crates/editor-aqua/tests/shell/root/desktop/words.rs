use super::{holding, notice, stage};
use artisan_api::{
    ThreadId,
    desktop::shared::{
        Control, Holder, InputFailure, Notice, Obstacle, Participant, ParticipantId, Permission,
        Role, Roster, Scene, Stage,
    },
};

fn roster(holder: Holder) -> Roster {
    Roster {
        you: ParticipantId::new(1),
        participants: vec![
            Participant {
                id: ParticipantId::new(1),
                name: "Laptop".into(),
                role: Role::Person,
            },
            Participant {
                id: ParticipantId::new(2),
                name: "Tidy photos".into(),
                role: Role::Agent {
                    thread: ThreadId::from("thread"),
                },
            },
        ],
        holder,
        asking: Vec::new(),
    }
}

const OPEN: Stage = Stage::Showing {
    scene: Scene::Desktop,
    control: Control::Possible,
};

#[test]
fn an_agent_in_control_is_named_as_an_agent() {
    let agent = roster(Holder::Participant(ParticipantId::new(2)));
    assert_eq!(holding(&agent, OPEN), "Tidy photos (agent) has control");
    assert_eq!(
        notice(Notice::Input(InputFailure::NotHolding), &agent),
        "Tidy photos is controlling this computer."
    );
}

#[test]
fn a_screen_that_can_only_be_seen_says_so_and_why() {
    let blocked = Stage::Showing {
        scene: Scene::Locked,
        control: Control::Blocked(Obstacle::Permission(Permission::InputControl)),
    };
    let message = stage(blocked).expect("a blocked screen is explained");
    assert_eq!(
        message.title,
        "The lock screen can be seen but not controlled"
    );
    assert!(
        message
            .detail
            .is_some_and(|detail| detail.contains("Accessibility"))
    );
    assert_eq!(holding(&roster(Holder::Nobody), blocked), "View only");
}
