use super::keyed;
use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, Point, PointerButton, PointerDetail, PointerEvent,
    PointerKind,
};
use artisan_api::desktop::shared::{
    Access, At, Button, ButtonChange, Control, Cursor, Display, HostPlatform, Obstacle, Permission,
    Place, Scene, ShapeId, Stage, Upkeep,
};
use editor_aqua::{
    core::{EditorFiles, Screen, runtime::runtime},
    shell::{
        application::{NotificationStart, ShellApplication},
        root::RootViews,
    },
};
use forge_desktop::shared::Action;
use image::{Rgba, RgbaImage};
use test_support::{
    editor::{
        desktop::{RemoteComputer, display},
        forge::{StubForge, empty_state},
        shell::{Motion, ThreadShell, headless, window_id},
    },
    wait::{LIVENESS, wait_until},
};

struct Viewer {
    computer: RemoteComputer,
    aqua: aqua::Aqua,
    app: ShellApplication<RootViews>,
    _directory: tempfile::TempDir,
    _forge: StubForge,
}

fn screens() -> Vec<Display> {
    vec![
        display("Main", (0, 0), (400, 200), 100),
        display("Side", (400, 0), (200, 200), 100),
    ]
}

impl Viewer {
    fn open(upkeep: Upkeep) -> Self {
        let displays = screens();
        let runtime = runtime();
        let computer = {
            let _inside = runtime.enter();
            RemoteComputer::start(HostPlatform::Windows, Access::Unattended, displays.clone())
        };
        computer.change(|facts| facts.host.upkeep = upkeep);
        for screen in &displays {
            let shade = Rgba([90, 120, 160, 255]);
            computer.draw(
                screen.id,
                RgbaImage::from_pixel(screen.pixels.width, screen.pixels.height, shade),
            );
        }
        computer.point(
            7,
            RgbaImage::from_pixel(12, 18, Rgba([255, 255, 255, 255])),
            (0, 0),
            Cursor::Shown {
                at: At {
                    display: displays[0].id,
                    x: 100,
                    y: 50,
                },
                shape: ShapeId::new(7),
            },
        );
        let mut state = empty_state();
        state.desktop_place = Place::Here(computer.host());
        let forge = runtime.block_on(StubForge::serve(state, computer.router()));
        let mut opened = ThreadShell::open_stubbed(&forge, "studio", "thread", Motion::Reduced);
        opened.shell.core.navigate(Screen::RemoteDesktop {
            host: opened.host.id.clone(),
        });
        let mut window = opened.window("Desktop");
        window.inner_size.width = 1200.0;
        window.inner_size.height = 800.0;
        opened.resources.ui.set_viewport(1200.0, 800.0, 1.0);
        let mut aqua = headless(window);
        let mut app = ShellApplication::new(
            EditorFiles {
                dir: opened.directory.path().to_owned(),
            },
            opened.resources,
            RootViews::default(),
        );
        app.shell = opened.shell;
        app.initial = None;
        app.notifications_start = NotificationStart::Disabled;
        aqua.dispatch_start(&mut app, window_id());
        let mut viewer = Self {
            computer,
            aqua,
            app,
            _directory: opened.directory,
            _forge: forge,
        };
        viewer.click("desktop-connect");
        viewer.wait("the remote screen", |viewer| {
            viewer.shows("desktop-disconnect")
        });
        viewer
    }

    fn shows(&mut self, key: &str) -> bool {
        self.app.ui.ui_mut().layout().expect("lay out the viewer");
        keyed(self.app.ui.ui(), key).is_some()
    }

    fn wait(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        wait_until(what, LIVENESS, || {
            self.aqua.pump_inbox(&mut self.app);
            ready(self)
        });
    }

    fn labelled(&mut self, wanted: &str) -> Option<aqua_core::Rect> {
        self.app.ui.ui_mut().layout().expect("lay out the viewer");
        let tree = self.app.ui.ui().tree();
        tree.traverse()
            .into_iter()
            .find(|node| {
                tree.get(*node)
                    .is_some_and(|record| record.semantics.label == wanted)
            })
            .and_then(|node| tree.visual_rect(node))
    }

    fn pick(&mut self, menu: &str, label: &str) {
        self.click(menu);
        let bounds = self
            .labelled(label)
            .unwrap_or_else(|| panic!("{menu} has no {label}"));
        self.press(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0);
    }

    fn click(&mut self, key: &str) {
        assert!(self.shows(key), "cannot reach {key}");
        let bounds = keyed(self.app.ui.ui(), key).expect("the control was just found");
        self.press(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0);
    }

    fn press(&mut self, x: f32, y: f32) {
        let down = PointerEvent {
            contact: 1,
            kind: PointerKind::Mouse,
            position: Point::new(x, y),
            buttons: 1,
            detail: PointerDetail::NOT_REPORTED,
        };
        for event in [
            InputEvent::PointerDown(down, PointerButton::Primary),
            InputEvent::PointerUp(PointerEvent { buttons: 0, ..down }, PointerButton::Primary),
        ] {
            self.aqua.dispatch_input(&mut self.app, window_id(), &event);
        }
    }

    fn pressed(&self, wanted: u8) -> bool {
        self.computer.actions().iter().any(|action| {
            matches!(
                action,
                Action::Button {
                    button: Button::Left,
                    change: ButtonChange::Down { clicks },
                    ..
                } if clicks.get() == wanted
            )
        })
    }
}

#[test]
fn clicks_and_typing_reach_the_computer_and_the_menu_does_not() {
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.wait("the picture", |viewer| {
        viewer.press(600.0, 400.0);
        viewer.pressed(1)
    });
    for event in [
        InputEvent::KeyDown(KeyEvent {
            key: Key::Char('å'),
            modifiers: Modifiers::NONE,
            repeat: false,
        }),
        InputEvent::TextInput { text: "å".into() },
    ] {
        viewer
            .aqua
            .dispatch_input(&mut viewer.app, window_id(), &event);
    }
    viewer.wait("the typed letter", |viewer| {
        viewer
            .computer
            .actions()
            .iter()
            .any(|action| matches!(action, Action::Text(typed) if typed.as_str() == "å"))
    });
    viewer.pick("desktop-menu-keys", "Ctrl + Alt + Del");
    viewer.wait("the secure attention request", |viewer| {
        viewer.computer.secure_attentions() == 1
    });
}

#[test]
fn choosing_another_display_and_losing_it_falls_back_to_the_main_one() {
    let mut viewer = Viewer::open(Upkeep::Current);
    let [main, side] = screens().try_into().expect("two displays");
    viewer.pick("desktop-menu-displays", "Side");
    let watching = |viewer: &Viewer, id| {
        viewer.computer.watched().last().is_some_and(|watch| {
            matches!(
                watch,
                artisan_api::desktop::shared::Watch::Display { display, .. } if *display == id
            )
        })
    };
    viewer.wait("the second display", |viewer| watching(viewer, side.id));
    viewer.computer.change(|facts| {
        facts.displays = Some(
            artisan_api::desktop::shared::Displays::new(main.id, vec![main.clone()])
                .expect("one display is a valid arrangement"),
        );
    });
    viewer.wait("the main display again", |viewer| watching(viewer, main.id));
    viewer.wait("the display button to go away", |viewer| {
        !viewer.shows("desktop-menu-displays")
    });
}

#[test]
fn a_screen_that_cannot_be_controlled_keeps_input_here_and_says_why() {
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.computer.change(|facts| {
        facts.stage = Stage::Showing {
            scene: Scene::Desktop,
            control: Control::Blocked(Obstacle::Permission(Permission::InputControl)),
        };
    });
    viewer.wait("the explanation", |viewer| viewer.shows("desktop-banner"));
    viewer.press(600.0, 400.0);
    viewer.wait("the control button to say so", |viewer| {
        viewer.labelled("View only").is_some()
    });
    assert!(!viewer.pressed(1));
}

#[test]
fn an_older_service_still_connects_and_mentions_the_update_quietly() {
    let mut viewer = Viewer::open(Upkeep::UpdateLater);
    assert!(!viewer.shows("desktop-problem"));
    assert!(!viewer.shows("desktop-banner"));
    viewer.wait("the picture", |viewer| {
        viewer.press(600.0, 400.0);
        viewer.pressed(1)
    });
}

#[test]
fn the_pointer_of_the_computer_is_drawn_from_the_start() {
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.wait("the remote pointer", |viewer| {
        viewer.shows("desktop-pointer")
    });
}

#[test]
fn a_trackpad_pinch_zooms_by_its_factor_and_follows_the_hand() {
    use aqua_core::{Gesture, Phase};
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.wait("the picture", |viewer| {
        viewer.press(600.0, 400.0);
        viewer.pressed(1)
    });
    for (x, phase, ratio) in [
        (600.0, Phase::Began, 1.25),
        (500.0, Phase::Changed, 1.0),
        (500.0, Phase::Ended, 1.0),
    ] {
        viewer.aqua.dispatch_input(
            &mut viewer.app,
            window_id(),
            &InputEvent::Gesture {
                at: Point::new(x, 400.0),
                phase,
                gesture: Gesture::Magnify { ratio },
            },
        );
    }
    viewer.press(900.0, 400.0);
    viewer.wait("the click on the enlarged picture", |viewer| {
        viewer
            .computer
            .actions()
            .iter()
            .any(|action| matches!(action, Action::Button { at, .. } if at.x.abs_diff(306) <= 1))
    });
}

#[test]
fn a_finger_the_system_takes_away_is_lifted_on_the_computer() {
    use artisan_api::desktop::shared::Phase;
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.wait("the picture", |viewer| {
        viewer.press(600.0, 400.0);
        viewer.pressed(1)
    });
    let finger = PointerEvent {
        contact: 7,
        kind: PointerKind::Touch,
        position: Point::new(600.0, 400.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    };
    for event in [
        InputEvent::PointerDown(finger, PointerButton::Primary),
        InputEvent::PointerCancel { contact: 7 },
    ] {
        viewer
            .aqua
            .dispatch_input(&mut viewer.app, window_id(), &event);
    }
    viewer.wait("the finger to be lifted", |viewer| {
        viewer.computer.actions().iter().any(|action| {
            matches!(
                action,
                Action::Touch {
                    phase: Phase::Cancel,
                    ..
                }
            )
        })
    });
}
