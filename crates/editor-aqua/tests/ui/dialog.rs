use std::{cell::Cell, rc::Rc};

use aqua::UiApp;
use aqua_core::InputEvent;
use aqua_text::{FontFamily, SharedFonts, SharedRuns};
use aqua_ui::element::{Container, Key, Text};
use aqua_ui::tree::{NodeKind, hash_key};
use editor_aqua::ui::{
    dialog::{Dialog, DialogHost},
    theme::{ArtisanTheme, FontSet, TypographyTokens},
};

fn content() -> aqua_ui::element::Element {
    Text::new("stream")
        .editable(true)
        .width(200.0)
        .height(30.0)
        .build()
        .with_key("terminal-content")
}

#[test]
fn refresh_preserves_focus_and_selection_then_disposes_before_owner() {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(600.0)
            .height(400.0)
            .build()
            .focusable(true)
    })
    .unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    assert!(app.tree_mut().set_focused(Some(owner)));
    let dismissed = Rc::new(Cell::new(0));
    let callback = Rc::clone(&dismissed);
    let dialog = Dialog::new(
        "terminal-dialog",
        ArtisanTheme::resolved(),
        "Terminal output",
        content(),
    )
    .bare()
    .max_width(504.0)
    .on_dismiss(move |_| callback.set(callback.get() + 1));
    let host = DialogHost::open(&mut app, owner, dialog).unwrap();
    let node = test_support::editor::ui::node_with_key(&app, "terminal-content");
    assert!(app.tree_mut().set_focused(Some(node)));
    app.handle_input(&InputEvent::TextInput { text: "!".into() });
    let before = app.tree().editor_snapshot(node).unwrap();
    host.refresh_content(&mut app, content()).unwrap();
    assert!(host.is_open(&app));
    assert_eq!(app.tree().focused(), Some(node));
    let after = app.tree().editor_snapshot(node).unwrap();
    assert_eq!(before.text, after.text);
    assert_eq!(before.selection, after.selection);
    host.dispose(&mut app);
    assert!(app.host().service().is_empty());
    assert_eq!(app.tree().focused(), Some(owner));
    assert_eq!(dismissed.get(), 0);
    assert!(app.tree_mut().remove(owner));
}

#[test]
fn the_dialog_heading_and_close_button_stay_visible_while_reading_to_the_end() {
    use test_support::editor::ui::node_with_key;

    for stacked in [false, true] {
        let fonts = SharedFonts::new();
        editor_aqua::ui::fonts::register_bundled_fonts(&fonts);
        let mut app = UiApp::new(fonts, SharedRuns::new());
        app.mount(|_| Container::new().width(320.0).height(480.0).build())
            .unwrap();
        app.set_viewport(320.0, 480.0, 1.0);
        app.build_frame().unwrap();
        let owner = app.tree().root().unwrap();
        let body = Container::column()
            .child(Container::new().height(850.0).build())
            .child(content())
            .build();
        let dialog = Dialog::new(
            "terminal-dialog",
            ArtisanTheme::resolved(),
            "Select a terminal to view the full command output",
            body,
        );
        let dialog = if stacked { dialog.stacked() } else { dialog };
        let host = DialogHost::open(&mut app, owner, dialog).unwrap();
        app.build_frame().unwrap();
        let close = node_with_key(&app, "dialog-close");
        let initial = app.tree().visual_rect(close).unwrap();
        let end = node_with_key(&app, "terminal-content");
        assert!(app.tree().visual_rect(end).unwrap().bottom() > 480.0);
        app.tree_mut().scroll_into_view(end);
        app.build_frame().unwrap();
        let last = app.tree().visual_rect(end).unwrap();
        let after = app.tree().visual_rect(close).unwrap();
        assert_eq!(initial, after, "stacked={stacked}, last={last:?}");
        assert!(
            last.bottom() <= 480.0 && last.y > after.bottom(),
            "stacked={stacked} {last:?}"
        );
        let heading = app
            .tree()
            .emit_semantics()
            .into_iter()
            .find(|node| node.role == aqua_core::Role::Heading(1))
            .and_then(|node| node.bounds)
            .expect("dialog heading");
        assert!(
            heading.h > after.h && heading.right() <= after.x,
            "{heading:?}, close={after:?}"
        );
        host.dispose(&mut app);
    }
}

#[test]
fn a_dialog_blurs_the_window_around_the_controls() {
    use aqua_core::{DisplayItem, Rect};
    use aqua_ui::style::Style;
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(600.0)
            .height(400.0)
            .child(
                Container::new()
                    .width(138.0)
                    .height(40.0)
                    .style(Style::new().absolute_at(None, Some(0.0), Some(0.0), None))
                    .build()
                    .debug_selector(editor_aqua::ui::backdrop::WINDOW_CONTROLS),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let dialog = Dialog::new("blur", ArtisanTheme::resolved(), "Rename", content());
    let host = DialogHost::open(&mut app, owner, dialog).unwrap();
    app.build_frame().unwrap();
    let blurred: Vec<Rect> = app
        .tree_mut()
        .emit_scene()
        .into_iter()
        .filter_map(|(_, item)| {
            if let DisplayItem::BackdropBlur { bounds, .. } = item {
                Some(bounds)
            } else {
                None
            }
        })
        .collect();
    assert!(
        blurred.iter().all(|rect| {
            rect.x + rect.w <= 462.0 || rect.x >= 600.0 || rect.y + rect.h <= 0.0 || rect.y >= 40.0
        }),
        "{blurred:?}"
    );
    for (x, y) in [(531.0, 41.0), (1.0, 1.0)] {
        assert!(
            blurred.iter().any(|rect| {
                (rect.x..rect.x + rect.w).contains(&x) && (rect.y..rect.y + rect.h).contains(&y)
            }),
            "({x}, {y}) stays sharp: {blurred:?}"
        );
    }
    host.dispose(&mut app);
}

fn family_of(app: &UiApp, key: &str) -> Vec<FontFamily> {
    let key = hash_key(Key::from(key));
    app.tree()
        .traverse()
        .into_iter()
        .find_map(|node| {
            let record = app.tree().get(node)?;
            match &record.kind {
                NodeKind::Text(text) if record.key == Some(key) => {
                    Some(text.effective_text_style().families)
                }
                NodeKind::Box(_)
                | NodeKind::Text(_)
                | NodeKind::Media(_)
                | NodeKind::Scroll(_)
                | NodeKind::Canvas(_)
                | NodeKind::Viewport3D(_) => None,
            }
        })
        .unwrap()
}

#[test]
fn unstyled_content_follows_the_font_set_across_a_runtime_switch() {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| Container::new().width(600.0).height(400.0).build())
        .unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let label = || Text::new("label").build().with_key("unstyled-label");
    let themed = |fonts| {
        let mut theme = ArtisanTheme::resolved();
        theme.typography = TypographyTokens::new(fonts);
        theme
    };
    let spline = themed(FontSet::Spline);
    let system = themed(FontSet::System);
    let dialog = Dialog::new("font-dialog", spline, "Fonts", label()).bare();
    let host = DialogHost::open(&mut app, owner, dialog).unwrap();
    assert_eq!(
        family_of(&app, "unstyled-label"),
        vec![FontFamily::Named(spline.typography.sans.family.to_owned())]
    );
    host.set_theme(system);
    host.refresh_content(&mut app, label()).unwrap();
    assert_eq!(
        family_of(&app, "unstyled-label"),
        vec![FontFamily::Named(system.typography.sans.family.to_owned())]
    );
    host.dispose(&mut app);
}

#[test]
fn an_open_dialog_hides_the_background_from_assistive_tech_and_keeps_tab_inside() {
    use aqua_core::{Key as Pressed, KeyEvent, Modifiers, NamedKey, Role};
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(600.0)
            .height(400.0)
            .child(
                Container::new()
                    .width(80.0)
                    .height(30.0)
                    .build()
                    .focusable(true)
                    .with_key("background")
                    .role(Role::Button)
                    .aria_label("Background"),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let background = app
        .tree()
        .sole_node_with_key(hash_key(Key::from("background")))
        .unwrap();
    assert!(app.tree_mut().set_focused(Some(background)));
    let inside = Container::new()
        .width(80.0)
        .height(30.0)
        .build()
        .focusable(true)
        .with_key("inside")
        .role(Role::Button)
        .aria_label("Inside");
    let host = DialogHost::open(
        &mut app,
        owner,
        Dialog::new("modal", ArtisanTheme::resolved(), "Confirm", inside),
    )
    .unwrap();
    app.build_frame().unwrap();
    let labels: Vec<String> = app
        .tree()
        .emit_semantics()
        .into_iter()
        .map(|node| node.label)
        .collect();
    assert!(labels.iter().any(|label| label == "Inside"), "{labels:?}");
    assert!(
        !labels.iter().any(|label| label == "Background"),
        "{labels:?}"
    );
    let tab = KeyEvent {
        key: Pressed::Named(NamedKey::Tab),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    for _ in 0..4 {
        app.handle_input(&InputEvent::KeyDown(tab));
        app.handle_input(&InputEvent::KeyUp(tab));
        assert_ne!(app.tree().focused(), Some(background));
    }
    host.dispose(&mut app);
}

#[test]
fn an_open_dialog_reads_as_one_dialog_named_by_its_title() {
    use aqua_core::Role;
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| Container::new().width(600.0).height(400.0).build())
        .unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let host = DialogHost::open(
        &mut app,
        owner,
        Dialog::new("modal", ArtisanTheme::resolved(), "Settings", content()),
    )
    .unwrap();
    app.build_frame().unwrap();
    let dialogs: Vec<String> = app
        .tree()
        .emit_semantics()
        .into_iter()
        .filter(|node| node.role == Role::Dialog)
        .map(|node| node.label)
        .collect();
    assert_eq!(dialogs, vec!["Settings".to_owned()]);
    host.dispose(&mut app);
}

#[test]
fn a_short_window_can_scroll_to_the_last_item_in_a_stacked_dialog() {
    use aqua_core::{Point, Size};
    use test_support::editor::ui::{mounted, node_with_key};

    let viewport = Size { w: 390.0, h: 360.0 };
    let results = Container::column()
        .children((0..12).map(|index| {
            Text::new(format!("Thread {index}"))
                .height(48.0)
                .build()
                .with_key(format!("result-{index}"))
        }))
        .build();
    let panel = Dialog::new("search", ArtisanTheme::resolved(), "Search", results)
        .stacked()
        .build_panel(viewport);
    let mut app = mounted(viewport.w, viewport.h, panel);
    let scroll = test_support::editor::ui::scroll_node(&app);
    let last = node_with_key(&app, "result-11");
    let bounds = app.tree().visual_rect(scroll).unwrap();
    assert!(app.tree().visual_rect(last).unwrap().y >= bounds.y + bounds.h);
    assert!(app.tree_mut().scroll_to(scroll, Point::new(0.0, f32::MAX)));
    app.build_frame().unwrap();
    let row = app.tree().visual_rect(last).unwrap();
    assert!(row.y >= bounds.y && row.y + row.h <= bounds.y + bounds.h);
}

#[test]
fn a_press_beside_a_dialog_closes_it_even_when_it_redraws_before_the_release() {
    use aqua_core::{Point, PointerButton, PointerDetail, PointerEvent, PointerKind};
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| Container::new().width(600.0).height(400.0).build())
        .unwrap();
    app.set_viewport(600.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let owner = app.tree().root().unwrap();
    let dismissed = Rc::new(Cell::new(false));
    let closing = Rc::clone(&dismissed);
    let host = DialogHost::open(
        &mut app,
        owner,
        Dialog::new("modal", ArtisanTheme::resolved(), "Settings", content())
            .max_width(300.0)
            .on_dismiss(move |_| closing.set(true)),
    )
    .unwrap();
    app.build_frame().unwrap();
    let held = PointerEvent {
        contact: 1,
        kind: PointerKind::Mouse,
        position: Point::new(5.0, 200.0),
        buttons: 1,
        detail: PointerDetail::NOT_REPORTED,
    };
    app.handle_input(&InputEvent::PointerDown(held, PointerButton::Primary));
    host.refresh_content(&mut app, content()).unwrap();
    app.build_frame().unwrap();
    app.handle_input(&InputEvent::PointerUp(
        PointerEvent { buttons: 0, ..held },
        PointerButton::Primary,
    ));
    assert!(dismissed.get());
    host.dispose(&mut app);
}
