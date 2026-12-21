use std::{cell::RefCell, rc::Rc};

use aqua::UiApp;
use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_aqua::ui::{
    color_copy_menu::{ColorCopyEffect, ColorCopyMenuHost},
    rich::actions::{CopyEntry, ShowCopyMenu},
    theme::ArtisanTheme,
};

fn key(key: NamedKey) -> InputEvent {
    InputEvent::KeyDown(KeyEvent {
        key: Key::Named(key),
        modifiers: Modifiers::NONE,
        repeat: false,
    })
}

fn focused_owner() -> (UiApp, aqua_core::NodeId) {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(400.0)
            .height(300.0)
            .child(
                Container::new()
                    .width(80.0)
                    .height(30.0)
                    .build()
                    .with_key("owner")
                    .focusable(true),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(400.0, 300.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.focus_key("owner"));
    let owner = app.tree().focused().unwrap();
    (app, owner)
}

#[test]
fn navigation_copies_the_selected_original_payload_and_dismisses() {
    let (mut app, owner) = focused_owner();
    let effects = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&effects);
    let menu = ShowCopyMenu {
        position: Point::new(30.0, 30.0),
        entries: vec![
            CopyEntry::primary("Copy Value", "#ff0000"),
            CopyEntry::alternative("RGB", "rgb(255, 0, 0)"),
        ],
    };
    let mut host = ColorCopyMenuHost::open(
        &mut app,
        owner,
        menu,
        None,
        ArtisanTheme::resolved(),
        true,
        0.0,
        move |effect| capture.borrow_mut().push(effect),
    )
    .unwrap()
    .unwrap();
    app.build_frame().unwrap();
    assert!(
        host.handle_input(&mut app, &key(NamedKey::Down), 1.0)
            .unwrap()
    );
    assert!(
        host.handle_input(&mut app, &key(NamedKey::Down), 1.0)
            .unwrap()
    );
    host.handle_input(&mut app, &key(NamedKey::Enter), 1.1)
        .unwrap();
    assert!(!host.is_open(&app));
    assert_eq!(app.tree().focused(), Some(owner));
    let effects = effects.borrow();
    assert!(effects.contains(&ColorCopyEffect::Clipboard("rgb(255, 0, 0)".to_owned())));
    assert_eq!(
        effects
            .iter()
            .filter(|effect| **effect == ColorCopyEffect::Dismissed)
            .count(),
        1
    );
}

#[test]
fn disposal_during_entrance_releases_motion_and_restores_focus() {
    let (mut app, owner) = focused_owner();
    let effects = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&effects);
    let menu = ShowCopyMenu {
        position: Point::new(30.0, 30.0),
        entries: vec![CopyEntry::primary("Copy Value", "red")],
    };
    let host = ColorCopyMenuHost::open(
        &mut app,
        owner,
        menu,
        None,
        ArtisanTheme::resolved(),
        false,
        0.0,
        move |effect| capture.borrow_mut().push(effect),
    )
    .unwrap()
    .unwrap();
    assert!(host.is_open(&app));
    host.dispose(&mut app);
    assert!(app.host().motion().is_empty());
    assert_eq!(app.tree().focused(), Some(owner));
    assert_eq!(
        effects
            .borrow()
            .iter()
            .filter(|effect| **effect == ColorCopyEffect::Dismissed)
            .count(),
        1
    );
}

fn open_menu(
    app: &mut UiApp,
    owner: aqua_core::NodeId,
    entries: Vec<CopyEntry>,
) -> (ColorCopyMenuHost, Rc<RefCell<Vec<ColorCopyEffect>>>) {
    let effects = Rc::new(RefCell::new(Vec::new()));
    let capture = Rc::clone(&effects);
    let host = ColorCopyMenuHost::open(
        app,
        owner,
        ShowCopyMenu {
            position: Point::new(30.0, 30.0),
            entries,
        },
        None,
        ArtisanTheme::resolved(),
        true,
        0.0,
        move |effect| capture.borrow_mut().push(effect),
    )
    .unwrap()
    .unwrap();
    app.build_frame().unwrap();
    (host, effects)
}

fn mouse(at: Point, buttons: u8) -> aqua_core::PointerEvent {
    aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position: at,
        buttons,
    }
}

#[test]
fn a_selection_stays_selected_while_its_menu_is_open() {
    use aqua_core::PointerButton;
    use aqua_text::document::{SelectionSource, SelectionSourceId, SourceSlice};
    use aqua_ui::element::Text;

    let fonts = SharedFonts::new();
    editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, SharedRuns::new());
    app.register_selection_source(SelectionSource {
        id: SelectionSourceId(1),
        order: vec![0],
        text: std::sync::Arc::from("hello world"),
        separator: std::sync::Arc::from(""),
        copies: Vec::new(),
    })
    .unwrap();
    app.mount(|_| {
        Container::new()
            .width(400.0)
            .height(300.0)
            .child(
                Text::builder()
                    .arg("hello world")
                    .selection_source(SourceSlice {
                        source: SelectionSourceId(1),
                        range: 0..11,
                    })
                    .build(),
            )
            .build()
            .with_key("owner")
    })
    .unwrap();
    app.set_viewport(400.0, 300.0, 1.0);
    app.build_frame().unwrap();
    let text = app
        .tree()
        .traverse()
        .into_iter()
        .find(|node| app.text_position_rect(*node, 0).is_some())
        .unwrap();
    let start = app.text_position_rect(text, 0).unwrap();
    let end = app.text_position_rect(text, 11).unwrap();
    let from = Point::new(start.x + 0.5, start.y + start.h / 2.0);
    let to = Point::new(end.x + 0.5, end.y + end.h / 2.0);
    app.handle_input(&InputEvent::PointerDown(
        mouse(from, 1),
        PointerButton::Primary,
    ));
    app.handle_input(&InputEvent::PointerMove(mouse(to, 1)));
    app.handle_input(&InputEvent::PointerUp(mouse(to, 0), PointerButton::Primary));
    app.build_frame().unwrap();
    assert_eq!(app.selected_text().as_deref(), Some("hello world"));
    let owner = app.tree().root().unwrap();
    let (host, _) = open_menu(
        &mut app,
        owner,
        vec![CopyEntry::primary("Copy", "hello world")],
    );
    assert!(host.is_open(&app));
    assert_eq!(app.selected_text().as_deref(), Some("hello world"));
    assert!(!app.selection_rects().is_empty());
}

#[test]
fn presses_scrolls_and_blur_outside_the_menu_close_it() {
    use aqua_core::{PointerButton, ScrollDelta};

    let outside = Point::new(380.0, 280.0);
    let cases = [
        (
            InputEvent::PointerDown(mouse(outside, 2), PointerButton::Secondary),
            true,
        ),
        (
            InputEvent::PointerDown(mouse(outside, 4), PointerButton::Middle),
            true,
        ),
        (
            InputEvent::Scroll {
                source: aqua_core::ScrollSource::Wheel,
                phase: aqua_core::ScrollPhase::NotReported,
                at: outside,
                delta: ScrollDelta::Pixels { x: 0.0, y: -40.0 },
            },
            false,
        ),
        (InputEvent::Focused(false), false),
    ];
    for (event, consumed) in cases {
        let (mut app, owner) = focused_owner();
        let (mut host, effects) =
            open_menu(&mut app, owner, vec![CopyEntry::primary("Copy", "value")]);
        assert_eq!(
            host.intercept(&mut app, &event, 1.0).unwrap(),
            consumed,
            "{event:?}"
        );
        host.advance(&mut app, 2.0).unwrap();
        assert!(!host.is_open(&app), "{event:?} left the menu open");
        assert_eq!(
            effects
                .borrow()
                .iter()
                .filter(|effect| **effect == ColorCopyEffect::Dismissed)
                .count(),
            1,
            "{event:?}"
        );
    }
}

#[test]
fn citing_hands_the_selection_to_the_composer() {
    let (mut app, owner) = focused_owner();
    let (mut host, effects) = open_menu(
        &mut app,
        owner,
        vec![
            CopyEntry::primary("Copy", "the ramp"),
            CopyEntry::quote("Citate", "the ramp"),
            CopyEntry::search("Search with Helium", "the ramp"),
        ],
    );
    for event in [key(NamedKey::Down), key(NamedKey::Down)] {
        assert!(host.handle_input(&mut app, &event, 1.0).unwrap());
    }
    host.handle_input(&mut app, &key(NamedKey::Enter), 1.1)
        .unwrap();
    let effects = effects.borrow();
    assert!(effects.contains(&ColorCopyEffect::Quote("the ramp".to_owned())));
    assert!(!effects.iter().any(|effect| matches!(
        effect,
        ColorCopyEffect::Clipboard(_) | ColorCopyEffect::Search(_)
    )));
}
