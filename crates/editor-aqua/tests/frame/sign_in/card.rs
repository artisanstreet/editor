use aqua::UiApp;
use aqua_ui::element::Container;
use editor_aqua::frame::sign_in::card::{self, Props};
use editor_aqua::frame::sign_in::model::{Feedback, Page, View};
use editor_aqua::frame::sign_in::{Event, SignIn};
use editor_aqua::shell::host::ShellResources;
use editor_aqua::ui::form::Form;
use editor_aqua::ui::theme::ArtisanTheme;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn waiting(reduced: bool) -> (SignIn, Instant) {
    let start = Instant::now();
    let mut sign_in = SignIn::default();
    sign_in.set_reduced(reduced);
    sign_in.present(
        Page::Email,
        true,
        (&Feedback::None, &Feedback::None),
        None,
        start,
        reduced,
    );
    let settled = start + Duration::from_secs(5);
    sign_in.tick(settled);
    (sign_in, settled)
}

fn mounted(sign_in: &SignIn, now: Instant, view: &View, emit: Rc<dyn Fn(Event)>) -> UiApp {
    let mut app: UiApp = ShellResources::new(1.0).expect("sign-in resources").ui;
    let element = card::card(
        &ArtisanTheme::resolved(),
        Props {
            view,
            sign_in,
            email: Container::new().build(),
            code: Container::new().build(),
            busy: true,
            passkeys: false,
            width: 480.0,
            now,
            emit,
        },
    );
    app.mount(|_| element).expect("mount sign-in");
    app.set_viewport(800.0, 800.0, 1.0);
    app.build_frame().expect("lay out sign-in");
    app
}

fn spins(sign_in: &SignIn, now: Instant) -> bool {
    mounted(sign_in, now, &View::Sending, Rc::new(|_| {}))
        .tree_mut()
        .emit_scene()
        .iter()
        .any(|(_, item)| matches!(item, aqua_core::DisplayItem::PushSpin(_)))
}

#[test]
fn waiting_for_a_link_spins_without_rebuilding_the_card() {
    let (mut sign_in, settled) = waiting(false);
    assert!(!sign_in.animating());
    assert!(!sign_in.tick(settled + Duration::from_millis(400)));
    assert!(spins(&sign_in, settled));
}

#[test]
fn waiting_for_a_link_holds_still_under_reduced_motion() {
    let (sign_in, settled) = waiting(true);
    assert!(!sign_in.animating());
    assert!(!spins(&sign_in, settled));
}

#[test]
fn clicking_the_spinner_cancels_pending_sign_in_but_leaves_session_restore_alone() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
    use aqua_ui::{element::Key, tree::hash_key};
    use std::cell::RefCell;

    let (sign_in, now) = waiting(false);
    for (view, expected) in [
        (View::Waiting, vec![Event::Cancel]),
        (View::Restoring, vec![]),
    ] {
        let events = Rc::new(RefCell::new(Vec::new()));
        let received = Rc::clone(&events);
        let mut app = mounted(
            &sign_in,
            now,
            &view,
            Rc::new(move |event| {
                if !matches!(event, Event::Hover(..)) {
                    received.borrow_mut().push(event);
                }
            }),
        );
        let node = app
            .tree()
            .find_by_key(hash_key(Key::from("artisan-sign-in-continue")))
            .unwrap();
        let bounds = app.tree().rect(node).unwrap();
        let pointer = |buttons| PointerEvent {
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            contact: 0,
            kind: PointerKind::Mouse,
            position: Point::new(
                bounds.w.mul_add(0.5, bounds.x),
                bounds.h.mul_add(0.5, bounds.y),
            ),
            buttons,
        };
        app.handle_input(&InputEvent::PointerMove(pointer(0)));
        app.handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
        app.handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
        assert_eq!(*events.borrow(), expected);
    }
}

#[test]
fn turning_the_phone_keeps_the_email_field_focused() {
    let sign_in = SignIn::default();
    let now = Instant::now();
    let form = |form: Form| {
        card::card(
            &ArtisanTheme {
                form,
                ..ArtisanTheme::resolved()
            },
            Props {
                view: &View::Form {
                    problem: None,
                    ended: None,
                },
                sign_in: &sign_in,
                email: Container::new().build().with_key("email").focusable(true),
                code: Container::new().build(),
                busy: false,
                passkeys: true,
                width: 366.0,
                now,
                emit: Rc::new(|_| {}),
            },
        )
    };
    let mut app: UiApp = ShellResources::new(1.0).expect("sign-in resources").ui;
    app.mount(|_| form(Form::Narrow)).expect("mount sign-in");
    app.set_viewport(390.0, 844.0, 1.0);
    app.build_frame().expect("lay out upright");
    assert!(app.focus_key("email"), "the email field takes focus");
    let focused = app.tree().focused();
    app.refresh(vec![form(Form::Short)]).expect("turn sideways");
    app.set_viewport(844.0, 390.0, 1.0);
    app.build_frame().expect("lay out sideways");
    assert_eq!(app.tree().focused(), focused);
}

#[test]
fn the_step_that_is_not_shown_is_absent_from_the_accessibility_tree() {
    let (sign_in, now) = waiting(true);
    let field = |label: &'static str| {
        Container::new()
            .build()
            .role(aqua_core::Role::TextField)
            .aria_label(label)
            .focusable(true)
    };
    let element = card::card(
        &ArtisanTheme::resolved(),
        Props {
            view: &View::Form {
                problem: None,
                ended: None,
            },
            sign_in: &sign_in,
            email: field("Email"),
            code: field("Code"),
            busy: false,
            passkeys: false,
            width: 480.0,
            now,
            emit: Rc::new(|_| {}),
        },
    );
    let mut app: UiApp = ShellResources::new(1.0).expect("sign-in resources").ui;
    app.mount(|_| element).expect("mount sign-in");
    app.set_viewport(800.0, 800.0, 1.0);
    app.build_frame().expect("lay out sign-in");
    let fields: Vec<&str> = app
        .tree()
        .traverse()
        .into_iter()
        .filter(|node| !app.tree().is_access_hidden(*node))
        .filter_map(|node| app.tree().get(node))
        .filter(|record| record.semantics.role == aqua_core::Role::TextField)
        .map(|record| record.semantics.label.as_str())
        .collect();
    assert_eq!(fields, ["Email"]);
    let reachable = aqua_ui::events::focusable_nodes(app.tree());
    assert!(reachable.iter().all(|node| {
        app.tree()
            .get(*node)
            .is_some_and(|record| record.semantics.label != "Code")
    }));
}

#[test]
fn sign_in_wraps_a_long_hostname_and_keeps_it_intact_for_screen_readers() {
    let error = |host: &str| {
        let sign_in = SignIn::default();
        let view = View::Failed {
            message: host.into(),
        };
        let app = mounted(&sign_in, Instant::now(), &view, Rc::new(|_| {}));
        let feedback = app
            .find_debug_selector("artisan-sign-in-feedback-email")
            .unwrap();
        let tree = app.tree();
        let label = tree.traverse().into_iter().any(|node| {
            tree.get(node)
                .is_some_and(|record| record.semantics.label == host)
        });
        (tree.rect(feedback).unwrap().h, label)
    };
    let (short, _) = error("host.example");
    let (long, readable) = error(&format!("{}.example", "W".repeat(62)));
    assert!(long > short, "the long hostname stayed on one row");
    assert!(
        readable,
        "word wrapping changed the name presented to screen readers"
    );
}
