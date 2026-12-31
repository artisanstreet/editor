use editor_aqua::frame::account::Identity;

#[test]
fn username_replaces_email_without_replacing_the_display_name() {
    assert_eq!(
        Identity::of(" Sander ", "sander@example.com", Some(" ss ")),
        Identity::Named {
            name: "Sander".into(),
            detail: "@ss".into()
        }
    );
    assert_eq!(
        Identity::of("", "sander@example.com", Some("@ss")),
        Identity::Unnamed {
            detail: "@ss".into()
        }
    );
    for username in [None, Some(""), Some("  ")] {
        assert_eq!(
            Identity::of("Sander", "sander@example.com", username),
            Identity::Named {
                name: "Sander".into(),
                detail: "sander@example.com".into()
            }
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one menu hover scenario walked frame by frame"
)]
fn hovering_a_usage_row_in_the_open_menu_shows_its_hover_card() {
    use aqua::UiApp;
    use aqua_core::{InputEvent, Point, PointerEvent, PointerKind};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::{element::Container, popup::PopupFocus, style::Style, tree::NodeKind};
    use artisan_api::{EngineId, UsageCadence};
    use editor_aqua::frame::account::{Account, Sheet, menu};
    use editor_aqua::frame::limits::{Accounts, EngineLimits, Gauge, Limit};
    use editor_aqua::ui::{
        popover::{AnimatedPickerHost, PickerEntrance},
        theme::ArtisanTheme,
    };
    use std::{rc::Rc, time::Duration};

    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(560.0)
            .height(280.0)
            .child(
                Container::new()
                    .width(80.0)
                    .height(30.0)
                    .style(Style::new().absolute_at(Some(0.0), Some(228.0), None, None))
                    .build()
                    .with_key("owner"),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(560.0, 280.0, 1.0);
    app.build_frame().unwrap();
    let owner = test_support::editor::ui::node_with_key(&app, "owner");
    let account = Account {
        identity: Identity::of("Sander", "sander@example.com", None),
        avatar: None,
        limits: [EngineId::Claude, EngineId::Codex]
            .into_iter()
            .map(|engine| EngineLimits {
                engine,
                gauge: Gauge::Meters(vec![Limit {
                    label: "Weekly".into(),
                    cadence: UsageCadence::Week,
                    scope: None,
                    used_percent: 40.0,
                    resets_at: None,
                    accounts: Accounts::One,
                }]),
            })
            .collect(),
    };
    let content = || {
        menu(
            &ArtisanTheme::resolved(),
            &Sheet {
                account: &account,
                width: 300.0,
                trigger_top: 228.0,
                emit: Rc::new(|_| {}),
            },
        )
    };
    let mut host = AnimatedPickerHost::open_content(
        &mut app,
        owner,
        content(),
        8.0,
        PopupFocus::Root,
        PickerEntrance::Scale {
            origin: Point::new(0.0, 1.0),
        },
        Duration::from_millis(100),
        Duration::from_millis(100),
        0.0,
        |_| {},
    )
    .unwrap();
    let mut frame = 0_u32;
    let mut run_until = |app: &mut UiApp, host: &mut AnimatedPickerHost, end_ms: u32| {
        while frame * 16 < end_ms {
            frame += 1;
            let now = f64::from(frame) * 0.016;
            host.refresh_content(app, content()).unwrap();
            host.advance(app, now).unwrap();
            app.advance_clock(now);
            app.build_frame().unwrap();
        }
    };
    let shows = |app: &UiApp, wanted: &str| {
        app.tree().traverse().into_iter().any(|node| {
            matches!(&app.tree().get(node).unwrap().kind, NodeKind::Text(text) if text.text() == wanted)
        })
    };
    run_until(&mut app, &mut host, 300);
    let frame = |id| app.tree().visual_rect(id).unwrap();
    let clip = frame(test_support::editor::ui::scroll_node(&app));
    for key in [
        "artisan-account-identity",
        "artisan-account-limits",
        "artisan-account-SignOut",
    ] {
        let entry = frame(test_support::editor::ui::node_with_key(&app, key));
        assert!(
            entry.y >= clip.y && entry.bottom() <= clip.bottom(),
            "{key} {entry:?} in {clip:?}"
        );
    }
    let row = app
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            app.tree().get(*node).is_some_and(|record| {
                record.semantics.label.contains("Claude Code")
                    && record.semantics.label.contains("Weekly limit")
            })
        })
        .unwrap();
    let rect = app.tree().rect(row).unwrap();
    app.handle_input(&InputEvent::PointerMove(PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(rect.w.mul_add(0.5, rect.x), rect.h.mul_add(0.5, rect.y)),
        buttons: 0,
    }));
    run_until(&mut app, &mut host, 1000);
    assert!(shows(&app, "Weekly usage for Claude Code"));
    assert!(shows(
        &app,
        "You have used 40% of your weekly usage for Claude Code."
    ));
}

#[test]
fn every_entry_in_the_account_menu_leads_somewhere() {
    use aqua_core::Role;
    use editor_aqua::frame::account::{Account, Sheet, menu};
    use editor_aqua::frame::menu::{Effect, Event, Menu, Spot};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::{cell::RefCell, rc::Rc};
    use test_support::editor::ui::{click, mounted};

    let account = Account {
        identity: Identity::of("Sander", "sander@example.com", None),
        avatar: None,
        limits: Vec::new(),
    };
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&events);
    let mut app = mounted(
        400.0,
        600.0,
        menu(
            &ArtisanTheme::resolved(),
            &Sheet {
                account: &account,
                width: 300.0,
                trigger_top: 550.0,
                emit: Rc::new(move |event| sink.borrow_mut().push(event)),
            },
        ),
    );
    let entries = app
        .tree()
        .traverse()
        .into_iter()
        .filter_map(|node| {
            let record = app.tree().get(node)?;
            (record.semantics.role == Role::MenuItem).then(|| record.semantics.label.clone())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        entries,
        ["Sander", "Command palette", "Theme", "Settings", "Sign out"]
    );
    for (key, effect) in [
        ("artisan-account-identity", Effect::OpenAccount),
        ("artisan-account-Commands", Effect::OpenPalette),
        ("artisan-account-Theme", Effect::FlipTheme),
        ("artisan-account-Settings", Effect::OpenSettings),
        ("artisan-account-SignOut", Effect::SignOut),
    ] {
        events.borrow_mut().clear();
        click(&mut app, key);
        let mut menu = Menu::default();
        menu.apply(Event::Pick(Spot::Trigger));
        let picked = events
            .borrow()
            .iter()
            .filter_map(|event| menu.apply(*event))
            .collect::<Vec<_>>();
        assert_eq!(picked, [effect], "clicking {key}");
    }
}

#[test]
fn account_trigger_exposes_expanded_state_and_opens_with_keyboard() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use editor_aqua::frame::account::{Account, TRIGGER, Trigger, trigger};
    use editor_aqua::frame::menu::{Event, Menu, Spot};
    use editor_aqua::ui::theme::ArtisanTheme;
    use std::{cell::RefCell, rc::Rc};
    use test_support::editor::ui::mounted;

    let account = Account {
        identity: Identity::of("Sander", "sander@example.com", None),
        avatar: None,
        limits: Vec::new(),
    };
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&events);
    let mut app = mounted(
        400.0,
        200.0,
        trigger(
            &ArtisanTheme::resolved(),
            &Trigger {
                account: &account,
                menu: &Menu::Closed,
                emit: Rc::new(move |event| sink.borrow_mut().push(event)),
            },
        ),
    );
    let node = app.find_debug_selector(TRIGGER).unwrap();
    assert_eq!(app.tree().interaction_semantics(node).expanded, Some(false));
    assert!(app.tree_mut().set_focused(Some(node)));

    for key in [
        Key::Named(NamedKey::Enter),
        Key::Char(' '),
        Key::Named(NamedKey::Down),
        Key::Named(NamedKey::Up),
    ] {
        events.borrow_mut().clear();
        assert!(app.handle_input(&InputEvent::KeyDown(KeyEvent {
            key,
            modifiers: Modifiers::NONE,
            repeat: false,
        })));
        assert_eq!(
            *events.borrow(),
            vec![Event::Pick(Spot::Trigger)],
            "key {key:?} should open the account menu"
        );
    }

    let open_app = mounted(
        400.0,
        200.0,
        trigger(
            &ArtisanTheme::resolved(),
            &Trigger {
                account: &account,
                menu: &Menu::Open,
                emit: Rc::new(|_| {}),
            },
        ),
    );
    let open_node = open_app.find_debug_selector(TRIGGER).unwrap();
    assert_eq!(
        open_app.tree().interaction_semantics(open_node).expanded,
        Some(true)
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end keyboard focus, navigation, activation, and restoration flow for account menu"
)]
fn account_menu_focus_entry_navigation_activation_and_restoration() {
    use aqua::UiApp;
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::{element::Container, popup::PopupFocus, style::Style};
    use editor_aqua::frame::account::{Account, Sheet, menu};
    use editor_aqua::frame::menu::{Event, Spot};
    use editor_aqua::shell::menu_keys;
    use editor_aqua::ui::{
        picker_motion::DROPDOWN_CLOSE,
        popover::{AnimatedPickerHost, PickerEntrance},
        theme::ArtisanTheme,
    };
    use std::{cell::RefCell, rc::Rc, time::Duration};

    let key_down = |key: Key| {
        InputEvent::KeyDown(KeyEvent {
            key,
            modifiers: Modifiers::NONE,
            repeat: false,
        })
    };

    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(800.0)
            .height(220.0)
            .child(
                Container::new()
                    .width(80.0)
                    .height(30.0)
                    .style(Style::new().absolute_at(Some(0.0), Some(168.0), None, None))
                    .build()
                    .with_key("owner")
                    .focusable(true),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(800.0, 220.0, 1.0);
    app.build_frame().unwrap();
    test_support::editor::ui::click(&mut app, "owner");
    assert!(app.focus_key("owner"));
    let owner = app.tree().focused().unwrap();

    let account = Account {
        identity: Identity::of("Sander", "sander@example.com", None),
        avatar: None,
        limits: Vec::new(),
    };
    let events = Rc::new(RefCell::new(Vec::new()));
    let content = || {
        let sink = Rc::clone(&events);
        menu(
            &ArtisanTheme::resolved(),
            &Sheet {
                account: &account,
                width: 300.0,
                trigger_top: 168.0,
                emit: Rc::new(move |event| sink.borrow_mut().push(event)),
            },
        )
    };
    let open_menu = |app: &mut UiApp| {
        AnimatedPickerHost::open_content(
            app,
            owner,
            content(),
            8.0,
            PopupFocus::Root,
            PickerEntrance::Scale {
                origin: Point::new(0.0, 1.0),
            },
            Duration::from_millis(100),
            DROPDOWN_CLOSE,
            0.0,
            |_| {},
        )
        .unwrap()
    };

    let focused_label = |app: &UiApp| {
        app.tree()
            .focused()
            .and_then(|node| app.tree().get(node))
            .map(|record| record.semantics.label.clone())
    };

    let mut host = open_menu(&mut app);
    assert_eq!(app.tree().focused(), host.root(&app));
    app.build_frame().unwrap();
    host.advance(&mut app, 0.12).unwrap();
    app.build_frame().unwrap();
    let bounds = |app: &UiApp, node| app.tree().visual_rect(node).unwrap();
    let panel = bounds(
        &app,
        test_support::editor::ui::node_with_key(&app, "artisan-account-menu"),
    );
    assert!(
        panel.y >= 0.0 && panel.bottom() <= bounds(&app, owner).y,
        "{panel:?}"
    );

    let last = test_support::editor::ui::node_with_key(&app, "artisan-account-SignOut");
    let unfocused = bounds(&app, last);
    for (key, label) in [
        (NamedKey::Down, "Sander"),
        (NamedKey::Down, "Command palette"),
        (NamedKey::Down, "Theme"),
        (NamedKey::End, "Sign out"),
        (NamedKey::Down, "Sander"),
        (NamedKey::Up, "Sign out"),
        (NamedKey::Home, "Sander"),
    ] {
        assert!(
            menu_keys::cycle(&mut app, &key_down(Key::Named(key))),
            "cycle using {key:?}"
        );
        assert_eq!(focused_label(&app).as_deref(), Some(label));
        app.build_frame().unwrap();
        host.refresh_content(&mut app, content()).unwrap();
        app.build_frame().unwrap();
        let focused = app.tree().focused().unwrap();
        assert!(
            app.tree().is_focus_visible(focused),
            "no keyboard focus on {label}"
        );
        let item = bounds(&app, focused);
        let visible = bounds(&app, test_support::editor::ui::scroll_node(&app));
        assert!(
            (bounds(&app, last).h - unfocused.h).abs() < 0.01,
            "{label} changed the size of Sign out"
        );
        assert!(
            item.y >= visible.y && item.bottom() <= visible.bottom(),
            "{label} {item:?} in {visible:?}"
        );
    }

    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Enter))));
    assert_eq!(*events.borrow(), vec![Event::Pick(Spot::Identity)]);

    events.borrow_mut().clear();
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Enter))));
    assert_eq!(*events.borrow(), vec![Event::Pick(Spot::Commands)]);
    events.borrow_mut().clear();
    assert_eq!(focused_label(&app).as_deref(), Some("Command palette"));
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Theme"));
    assert!(app.handle_input(&key_down(Key::Char(' '))));
    assert_eq!(*events.borrow(), vec![Event::Pick(Spot::Theme)]);

    events.borrow_mut().clear();
    assert!(app.handle_input(&key_down(Key::Named(NamedKey::Tab))));
    assert_eq!(*events.borrow(), vec![Event::Dismissed]);
    host.begin_close(&mut app, 0.2).unwrap();
    host.advance(&mut app, 0.2 + DROPDOWN_CLOSE.as_secs_f64() + 0.01)
        .unwrap();
    assert!(!host.is_open(&app));
    assert_eq!(app.tree().focused(), Some(owner));

    let mut host = open_menu(&mut app);
    host.advance(&mut app, 0.2).unwrap();
    assert!(menu_keys::cycle(
        &mut app,
        &key_down(Key::Named(NamedKey::Down))
    ));
    assert_eq!(focused_label(&app).as_deref(), Some("Sander"));
    assert!(
        host.request_dismissal(&mut app, &key_down(Key::Named(NamedKey::Escape)), 0.3)
            .unwrap()
    );
    host.advance(&mut app, 0.3 + DROPDOWN_CLOSE.as_secs_f64() + 0.01)
        .unwrap();
    assert!(!host.is_open(&app));
    assert_eq!(app.tree().focused(), Some(owner));
}
