use super::*;
use artisan_api::desktop::shared::{Display, DisplayId, Extent, Position, Rotation, Scale};
use desktop_service::ipc::Account;
use objc2_core_foundation::CGRect;

const ALLOWED: Grants = Grants {
    screen_recording: Grant::Given,
    control: Grant::Given,
};

fn screen(asleep: bool) -> Screen {
    Screen {
        number: 1,
        bounds: CGRect::ZERO,
        asleep,
        primary: true,
        display: Display {
            id: DisplayId::stable("one"),
            name: "One".to_owned(),
            position: Position { x: 0, y: 0 },
            pixels: Extent {
                width: 1,
                height: 1,
            },
            scale: Scale::try_from(100).unwrap(),
            rotation: Rotation::Upright,
        },
    }
}

fn active() -> SessionScene {
    SessionScene::Active {
        account: Account::new("501"),
    }
}

#[test]
fn ignored_input_at_the_login_window_is_reported_as_view_only() {
    let now = Circumstances {
        session: &SessionScene::SignIn,
        prompt: None,
        grants: ALLOWED,
        screens: &[screen(false)],
        input_ignored: false,
    };
    assert_eq!(
        stage(now),
        Stage::Showing {
            scene: Scene::SignIn,
            control: Control::Possible
        }
    );
    assert_eq!(
        stage(Circumstances {
            input_ignored: true,
            ..now
        }),
        Stage::Showing {
            scene: Scene::SignIn,
            control: Control::Blocked(Obstacle::SystemForbids)
        }
    );
}

#[test]
fn an_administrator_prompt_keeps_agents_out_and_people_in() {
    let shown = stage(Circumstances {
        session: &active(),
        prompt: prompt_of("SecurityAgent"),
        grants: ALLOWED,
        screens: &[screen(false)],
        input_ignored: false,
    });
    assert!(shown.controllable(), "a person can answer the prompt");
    assert!(!shown.open_to_agents(), "an agent cannot answer the prompt");
}

#[test]
fn a_missing_grant_names_the_permission_to_give() {
    let without = |screen_recording, control| {
        stage(Circumstances {
            session: &active(),
            prompt: None,
            grants: Grants {
                screen_recording,
                control,
            },
            screens: &[screen(false)],
            input_ignored: false,
        })
    };
    assert_eq!(
        without(Grant::Missing, Grant::Missing),
        Stage::Hidden {
            scene: Scene::Desktop,
            obstacle: Obstacle::Permission(Permission::ScreenRecording)
        }
    );
    assert_eq!(
        without(Grant::Given, Grant::Missing),
        Stage::Showing {
            scene: Scene::Desktop,
            control: Control::Blocked(Obstacle::Permission(Permission::InputControl))
        }
    );
}

#[test]
fn sleeping_and_missing_displays_are_told_apart() {
    let with = |screens: &[Screen]| {
        stage(Circumstances {
            session: &active(),
            prompt: None,
            grants: ALLOWED,
            screens,
            input_ignored: false,
        })
    };
    assert_eq!(with(&[]), Stage::NoDisplay);
    assert_eq!(
        with(&[screen(true)]),
        Stage::Hidden {
            scene: Scene::Desktop,
            obstacle: Obstacle::DisplayAsleep
        }
    );
}
