use editor_aqua::shell::menu_keys::{Direction, next_index};

#[test]
fn forward_wraps_from_the_last_item_to_the_first() {
    assert_eq!(next_index(Some(2), 3, Direction::Forward), Some(0));
    assert_eq!(next_index(Some(0), 3, Direction::Forward), Some(1));
}

#[test]
fn backward_wraps_from_the_first_item_to_the_last() {
    assert_eq!(next_index(Some(0), 3, Direction::Backward), Some(2));
    assert_eq!(next_index(Some(2), 3, Direction::Backward), Some(1));
}

#[test]
fn focus_outside_the_items_enters_at_the_matching_end() {
    assert_eq!(next_index(None, 4, Direction::Forward), Some(0));
    assert_eq!(next_index(None, 4, Direction::Backward), Some(3));
}

#[test]
fn an_empty_menu_has_nowhere_to_go() {
    assert_eq!(next_index(None, 0, Direction::Forward), None);
    assert_eq!(next_index(Some(0), 0, Direction::Backward), None);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end keyboard focus, navigation, activation, and restoration flow for ActionMenu"
)]
fn action_menu_focus_entry_navigation_activation_and_restoration() {
    use aqua::UiApp;
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::{element::Container, popup::PopupFocus};
    use editor_aqua::shell::menu_keys;
    use editor_aqua::ui::{
        carved::{
            glyph::Icon,
            menu::{ActionMenu, Entry, MenuItem},
        },
        picker_motion::DROPDOWN_CLOSE,
        popover::AnimatedPickerHost,
        theme::ArtisanTheme,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    let key_down = |key: Key| {
        InputEvent::KeyDown(KeyEvent {
            key,
            modifiers: Modifiers::NONE,
            repeat: false,
        })
    };

    let opened = Rc::new(Cell::new(0usize));
    let opened_on_arrow = Rc::clone(&opened);
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        let on_arrow = Rc::clone(&opened_on_arrow);
        Container::new()
            .width(600.0)
            .height(500.0)
            .child(menu_keys::trigger(
                Container::new()
                    .width(40.0)
                    .height(32.0)
                    .build()
                    .with_key("gear-trigger")
                    .focusable(true),
                false,
                move || on_arrow.set(on_arrow.get() + 1),
            ))
            .build()
    })
    .unwrap();
    app.set_viewport(600.0, 500.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.focus_key("gear-trigger"));
    let owner = app.tree().focused().unwrap();
    assert_eq!(
        app.tree().interaction_semantics(owner).expanded,
        Some(false)
    );
    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Down))));
    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Up))));
    assert_eq!(opened.get(), 2);

    let picked = Rc::new(RefCell::new(Vec::new()));
    let closed = Rc::new(Cell::new(0usize));
    let open_action_menu =
        |app: &mut UiApp, picked: &Rc<RefCell<Vec<&'static str>>>, closed: &Rc<Cell<usize>>| {
            let pick_sink = Rc::clone(picked);
            let close_sink = Rc::clone(closed);
            let (element, options) = ActionMenu::new(
                ArtisanTheme::resolved(),
                vec![
                    Entry::Item(MenuItem::new("open", "Open computer", Icon::Laptop)),
                    Entry::Separator,
                    Entry::Item(MenuItem::new("edit", "Edit server", Icon::Pencil)),
                    Entry::Item(MenuItem::new("delete", "Delete computer", Icon::Trash).danger()),
                ],
                move |value| pick_sink.borrow_mut().push(value),
                move || close_sink.set(close_sink.get() + 1),
            )
            .into_parts();
            assert_eq!(options.focus, PopupFocus::Root);
            AnimatedPickerHost::open_options(app, owner, element, options, 0.0).unwrap()
        };

    let focused_label = |app: &UiApp| {
        app.tree()
            .focused()
            .and_then(|node| app.tree().get(node))
            .map(|record| record.semantics.label.clone())
    };

    let mut host = open_action_menu(&mut app, &picked, &closed);
    assert_eq!(app.tree().focused(), host.root(&app));

    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Open computer"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Edit server"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Delete computer"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Open computer"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Up))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Delete computer"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Home))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Open computer"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::End))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Delete computer"));

    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Enter))));
    assert_eq!(*picked.borrow(), vec!["delete"]);
    assert_eq!(closed.get(), 1);

    picked.borrow_mut().clear();
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Home))
    ));
    assert!(app.handle_input(&key_down(Key::Char(' '))));
    assert_eq!(*picked.borrow(), vec!["open"]);
    assert_eq!(closed.get(), 2);

    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Tab))));
    assert_eq!(closed.get(), 3);
    host.begin_close(&mut app, 0.2).unwrap();
    host.advance(&mut app, 0.2 + DROPDOWN_CLOSE.as_secs_f64() + 0.01)
        .unwrap();
    assert!(!host.is_open(&app));
    assert_eq!(app.tree().focused(), Some(owner));

    let mut host = open_action_menu(&mut app, &picked, &closed);
    host.advance(&mut app, 0.2).unwrap();
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Open computer"));
    assert!(
        host.request_dismissal(&mut app, &key_down(Key::Named(NamedKey::Escape)), 0.3)
            .unwrap()
    );
    host.advance(&mut app, 0.3 + DROPDOWN_CLOSE.as_secs_f64() + 0.01)
        .unwrap();
    assert!(!host.is_open(&app));
    assert_eq!(app.tree().focused(), Some(owner));
}

#[test]
fn closing_action_menu_skips_destroyed_trigger() {
    use aqua::UiApp;
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Container;
    use editor_aqua::shell::menu_keys;
    use editor_aqua::ui::{
        carved::{
            glyph::Icon,
            menu::{ActionMenu, Entry, MenuItem},
        },
        popover::AnimatedPickerHost,
        theme::ArtisanTheme,
    };

    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(400.0)
            .height(300.0)
            .child(
                Container::new()
                    .width(40.0)
                    .height(32.0)
                    .build()
                    .with_key("gear-trigger")
                    .focusable(true),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(400.0, 300.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.focus_key("gear-trigger"));
    let owner = app.tree().focused().unwrap();

    let (element, options) = ActionMenu::new(
        ArtisanTheme::resolved(),
        vec![Entry::Item(MenuItem::new(
            "delete",
            "Delete computer",
            Icon::Trash,
        ))],
        |_| {},
        || {},
    )
    .into_parts();
    let host = AnimatedPickerHost::open_options(&mut app, owner, element, options, 0.0).unwrap();
    assert!(menu_keys::cycle(
        &mut app,
        &InputEvent::KeyDown(KeyEvent {
            key: Key::Named(NamedKey::Down),
            modifiers: Modifiers::NONE,
            repeat: false,
        })
    ));
    assert!(app.tree_mut().remove(owner));
    host.dispose(&mut app);
    assert_ne!(app.tree().focused(), Some(owner));
    assert!(
        app.tree()
            .focused()
            .is_none_or(|node| app.tree().get(node).is_some())
    );
}
