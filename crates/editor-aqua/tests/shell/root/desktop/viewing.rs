use super::{Convention, Viewing};
use artisan_api::desktop::{
    Preferences,
    shared::{
        Control, Cursor, Holder, Obstacle, ParticipantId, Permission, Prompt, Roster, Scene, Stage,
    },
};
use editor_core::desktop::{Link, Status};

fn viewing(scene: Scene, control: Control) -> Viewing {
    let status = Status {
        stage: Stage::Showing { scene, control },
        roster: Roster {
            you: ParticipantId::new(1),
            participants: Vec::new(),
            holder: Holder::Nobody,
            asking: Vec::new(),
        },
        cursor: Cursor::Hidden,
        displays: None,
    };
    Viewing::new(
        Link::Legacy,
        status,
        &Preferences::default(),
        Convention::Other,
        10.0,
    )
}

#[test]
fn a_special_screen_that_can_be_controlled_is_announced_and_then_uncovered() {
    let mut viewing = viewing(Scene::Protected(Prompt::Administrator), Control::Possible);
    let words = viewing.note.as_ref().map(|note| note.words.as_str());
    assert_eq!(words, Some("The system is asking for approval."));
    assert!(!viewing.expire(12.0));
    assert!(viewing.expire(20.0));
    assert!(viewing.note.is_none());
}

#[test]
fn an_open_desktop_and_a_lasting_explanation_are_not_announced() {
    let blocked = Control::Blocked(Obstacle::Permission(Permission::InputControl));
    assert!(viewing(Scene::Desktop, Control::Possible).note.is_none());
    assert!(viewing(Scene::Locked, blocked).note.is_none());
}
