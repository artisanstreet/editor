use super::keyed;
use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, Point, PointerButton, PointerDetail, PointerEvent,
    PointerKind,
};
use artisan_api::desktop::shared::{
    Access, At, Button, ButtonChange, Control, Cursor, Display, HostPlatform, Obstacle, Pen,
    Permission, Place, Scene, ShapeId, Stage, Upkeep,
};
use editor_aqua::{
    core::{Screen, runtime::runtime},
    shell::{application::ShellApplication, root::RootViews},
};
use forge_desktop::shared::Action;
use image::{Rgba, RgbaImage};
use test_support::{
    editor::{
        desktop::{RemoteComputer, display},
        forge::{StubForge, empty_state},
        shell::{Motion, ThreadShell, window_id},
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
        Self::at_size(upkeep, 1200.0, 800.0)
    }

    fn at_size(upkeep: Upkeep, width: f32, height: f32) -> Self {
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
        window.inner_size.width = f64::from(width);
        window.inner_size.height = f64::from(height);
        opened.resources.ui.set_viewport(width, height, 1.0);
        let (aqua, app, directory) = super::computers::start_at(opened, window);
        let mut viewer = Self {
            computer,
            aqua,
            app,
            _directory: directory,
            _forge: forge,
        };
        super::computers::click(&mut viewer.aqua, &mut viewer.app, "desktop-connect");
        viewer.wait("the remote screen", |viewer| {
            viewer.shows("desktop-disconnect")
        });
        viewer
    }

    fn await_picture(&mut self) {
        self.wait("the picture", |viewer| {
            viewer.press(600.0, 400.0);
            viewer.pressed(1)
        });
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
        super::computers::click(&mut self.aqua, &mut self.app, menu);
        let bounds = self
            .labelled(label)
            .unwrap_or_else(|| panic!("{menu} has no {label}"));
        super::computers::press(&mut self.aqua, &mut self.app, bounds.center());
    }

    fn press(&mut self, x: f32, y: f32) {
        super::computers::press(&mut self.aqua, &mut self.app, Point::new(x, y));
    }

    fn check_zoomed_click(&mut self, column: u32) {
        self.press(900.0, 400.0);
        self.wait("the click on the enlarged picture", |viewer| {
            viewer.computer.actions().iter().any(
                |action| matches!(action, Action::Button { at, .. } if at.x.abs_diff(column) <= 1),
            )
        });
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
fn a_narrow_viewer_keeps_disconnect_clear_of_the_window_buttons() {
    let mut viewer = Viewer::at_size(Upkeep::Current, 320.0, 550.0);
    let disconnect = keyed(viewer.app.ui.ui(), "desktop-disconnect").unwrap();
    if let Some(minimize) = viewer.labelled("Minimize window") {
        assert!(
            disconnect.x + disconnect.w <= minimize.x,
            "{disconnect:?} over {minimize:?}"
        );
    }
    super::computers::click(&mut viewer.aqua, &mut viewer.app, "desktop-disconnect");
    assert!(!viewer.shows("desktop-disconnect"));
}

#[test]
fn clicks_and_typing_reach_the_computer_and_the_menu_does_not() {
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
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
    viewer.await_picture();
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
    viewer.await_picture();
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
    viewer.check_zoomed_click(306);
}

#[test]
fn small_trackpad_steps_accumulate_to_a_full_pinch() {
    use aqua_core::{Gesture, Phase};
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
    for step in 0_u16..=101 {
        let (phase, ratio) = match step {
            0 => (Phase::Began, 1.0),
            101 => (Phase::Ended, 1.0),
            _ => (Phase::Changed, f32::from(100 + step) / f32::from(99 + step)),
        };
        viewer.aqua.dispatch_input(
            &mut viewer.app,
            window_id(),
            &InputEvent::Gesture {
                at: Point::new(600.0, 400.0),
                phase,
                gesture: Gesture::Magnify { ratio },
            },
        );
    }
    viewer.check_zoomed_click(250);
}

#[test]
fn a_two_finger_pinch_includes_movement_before_it_was_recognized() {
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
    let fingers = |span| [(1, 600.0 - span), (2, 600.0 + span)];
    for spread in 50_u8..=101 {
        for (contact, x) in fingers(f32::from(spread.min(100))) {
            let finger = PointerEvent {
                contact,
                kind: PointerKind::Touch,
                position: Point::new(x, 400.0),
                buttons: 1,
                detail: PointerDetail::NOT_REPORTED,
            };
            let event = match spread {
                50 => InputEvent::PointerDown(finger, PointerButton::Primary),
                101 => InputEvent::PointerUp(
                    PointerEvent {
                        buttons: 0,
                        ..finger
                    },
                    PointerButton::Primary,
                ),
                _ => InputEvent::PointerMove(finger),
            };
            viewer
                .aqua
                .dispatch_input(&mut viewer.app, window_id(), &event);
        }
    }
    viewer.check_zoomed_click(250);
}

fn tip() -> PointerEvent {
    PointerEvent {
        contact: 19,
        kind: PointerKind::Pen,
        position: Point::new(600.0, 400.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    }
}

fn send_pen(
    viewer: &mut Viewer,
    events: impl IntoIterator<Item = InputEvent>,
) -> Vec<(artisan_api::desktop::shared::Phase, Pen)> {
    for event in events.into_iter().chain([InputEvent::TextInput {
        text: "done".into(),
    }]) {
        viewer
            .aqua
            .dispatch_input(&mut viewer.app, window_id(), &event);
    }
    viewer.wait("the keystrokes following pen input", |viewer| {
        viewer
            .computer
            .actions()
            .iter()
            .any(|action| matches!(action, Action::Text(typed) if typed.as_str()=="done"))
    });
    viewer
        .computer
        .actions()
        .into_iter()
        .filter_map(|action| {
            if let Action::Pen { phase, pen, .. } = action {
                Some((phase, pen))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn pen_strokes_end_over_the_toolbar_and_when_the_platform_cancels_contact() {
    use artisan_api::desktop::shared::Phase;
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
    let toolbar = keyed(viewer.app.ui.ui(), "desktop-menu-keys")
        .unwrap()
        .center();
    let pen = tip();
    let outside = PointerEvent {
        position: toolbar,
        buttons: 0,
        ..pen
    };
    let phases = send_pen(
        &mut viewer,
        [
            InputEvent::PointerDown(pen, PointerButton::Primary),
            InputEvent::PointerCancel { contact: 24 },
            InputEvent::PointerUp(outside, PointerButton::Primary),
            InputEvent::PointerDown(pen, PointerButton::Primary),
            InputEvent::PointerCancel {
                contact: pen.contact,
            },
            InputEvent::PointerUp(PointerEvent { buttons: 0, ..pen }, PointerButton::Primary),
        ],
    )
    .into_iter()
    .map(|(phase, _)| phase)
    .collect::<Vec<_>>();
    assert_eq!(phases, [Phase::Down, Phase::Up, Phase::Down, Phase::Cancel]);
}

#[test]
fn an_eraser_with_the_barrel_button_held_does_not_draw_or_lift_with_the_button() {
    use artisan_api::desktop::shared::Phase;
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
    let pen = |buttons| PointerEvent { buttons, ..tip() };
    let eraser = PointerButton::Extra(5);
    let events = send_pen(
        &mut viewer,
        [
            InputEvent::PointerDown(pen(2), PointerButton::Secondary),
            InputEvent::PointerDown(pen(34), eraser),
            InputEvent::PointerUp(pen(32), PointerButton::Secondary),
            InputEvent::PointerMove(PointerEvent {
                position: Point::new(620.0, 400.0),
                ..pen(32)
            }),
            InputEvent::PointerUp(pen(0), eraser),
        ],
    );
    let [(Phase::Down, start), middle @ .., (Phase::Up, end)] = events.as_slice() else {
        panic!("unexpected eraser events {events:?}")
    };
    assert!(start.eraser && start.barrel && end.eraser && !end.barrel);
    assert!(
        !middle.is_empty()
            && middle
                .iter()
                .all(|(phase, pen)| *phase == Phase::Move && pen.eraser && !pen.barrel)
    );
}

#[test]
fn pressing_the_margin_below_the_picture_does_not_draw_at_the_edge() {
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
    let margin = PointerEvent {
        position: Point::new(600.0, 790.0),
        ..tip()
    };
    let gestures = send_pen(
        &mut viewer,
        [
            InputEvent::PointerDown(margin, PointerButton::Primary),
            InputEvent::PointerUp(
                PointerEvent {
                    buttons: 0,
                    ..margin
                },
                PointerButton::Primary,
            ),
        ],
    );
    assert!(gestures.is_empty(), "{gestures:?}");
}

#[test]
fn a_finger_the_system_takes_away_is_lifted_on_the_computer() {
    use artisan_api::desktop::shared::Phase;
    let mut viewer = Viewer::open(Upkeep::Current);
    viewer.await_picture();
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
