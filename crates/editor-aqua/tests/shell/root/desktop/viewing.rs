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

#[test]
fn only_a_pointer_drawn_locally_can_ignore_the_remote_motion_echo() {
    use super::Local;
    use artisan_api::desktop::shared::{At, DisplayId, ShapeId};

    let mut viewer = viewing(Scene::Desktop, Control::Possible);
    viewer.status.roster.holder = Holder::Participant(viewer.status.roster.you);
    let mut status = viewer.status.clone();
    let at = |x| Cursor::Shown {
        at: At {
            display: DisplayId::stable("Main"),
            x,
            y: 5,
        },
        shape: ShapeId::new(7),
    };
    status.cursor = at(10);
    assert!(viewer.update_status(status.clone(), 11.0));
    status.cursor = at(20);
    assert!(viewer.update_status(status.clone(), 12.0));
    viewer.local = Local::Trackpad { x: 30.0, y: 5.0 };
    status.cursor = at(30);
    assert!(!viewer.update_status(status.clone(), 13.0));
    status.stage = Stage::Showing {
        scene: Scene::Desktop,
        control: Control::Blocked(Obstacle::Permission(Permission::InputControl)),
    };
    assert!(viewer.update_status(status.clone(), 14.0));
    status.cursor = at(40);
    assert!(viewer.update_status(status, 15.0));
}

#[test]
fn repeated_display_reports_keep_the_selected_screen_until_it_disappears() {
    use artisan_api::desktop::shared::Displays;
    use test_support::editor::desktop::display;

    let mut viewer = viewing(Scene::Desktop, Control::Possible);
    let main = display("Main", (0, 0), (400, 200), 100);
    let side = display("Side", (400, 0), (200, 200), 100);
    let partial = viewer.status.clone();
    let mut both = partial.clone();
    both.displays = Some(Displays::new(main.id, vec![main.clone(), side.clone()]).unwrap());
    assert!(viewer.update_status(both.clone(), 11.0));
    viewer.chosen = Some(side.id);
    assert!(!viewer.update_status(both.clone(), 12.0));
    assert!(!viewer.update_status(partial, 13.0));
    assert_eq!(viewer.display().unwrap().id, side.id);
    assert!(!viewer.update_status(both.clone(), 14.0));
    viewer.line = super::Line::Interrupted;
    assert!(viewer.update_status(both.clone(), 15.0));
    both.displays = Some(Displays::new(main.id, vec![main.clone()]).unwrap());
    assert!(viewer.update_status(both, 16.0));
    assert_eq!(viewer.display().unwrap().id, main.id);
    assert!(viewer.chosen.is_none());
}
