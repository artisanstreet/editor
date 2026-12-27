use aqua::Aqua;
use aqua::prelude::{AquaWindowId, ObservedWindowState, WindowEvent, WindowOptions};
use aqua_protocol::{DialogOutcome, RequestId};
use editor_aqua::core::EditorFiles;
use editor_aqua::shell::{application::ShellApplication, root::RootViews};
use std::{cell::RefCell, rc::Rc};

pub(super) fn started() -> (
    Aqua,
    ShellApplication<RootViews>,
    AquaWindowId,
    tempfile::TempDir,
) {
    let directory = tempfile::tempdir().unwrap();
    let mut app =
        test_support::editor::shell::signed_in_app(directory.path(), RootViews::default());
    let id = AquaWindowId::new(1).unwrap();
    let mut size = WindowOptions::default().inner_size;
    size.width = 800.0;
    size.height = 600.0;
    let mut aqua =
        test_support::editor::shell::headless(ObservedWindowState::new(id, "test".into(), size));
    aqua.dispatch_start(&mut app, id);
    (aqua, app, id, directory)
}

#[test]
fn a_window_button_flush_to_the_corner_keeps_the_outline_within_its_hit_target() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Size};
    use aqua_ui::{JustifyContent, element::Container, style::Style};
    use editor_aqua::shell::host::ShellResources;
    use editor_aqua::ui::kit::{Caption, CaptionButton};
    use editor_aqua::ui::theme::ArtisanTheme;
    use test_support::editor::shell::{crop, render_frame};
    use test_support::editor::ui::node_with_key;

    let size = Size::new(126.0, 64.0);
    let runtime = Aqua::new(aqua::AquaConfig {
        headless: true,
        ..aqua::AquaConfig::default()
    })
    .unwrap();
    let mut app = ShellResources::for_runtime(&runtime, 1.0).unwrap().ui;
    app.set_viewport(size.w, size.h, 1.0);
    let button = CaptionButton::new("close", ArtisanTheme::resolved(), Caption::Close, "Close")
        .on_activate(|_| {})
        .build();
    let row = Container::row()
        .width(size.w)
        .height(42.0)
        .style(Style::new().justify(JustifyContent::END))
        .child(button)
        .build();
    app.mount(|_| {
        Container::column()
            .width(size.w)
            .height(size.h)
            .child(row)
            .build()
    })
    .unwrap();
    app.build_frame().unwrap();
    let close = node_with_key(&app, "close");
    let rect = app.tree().visual_rect(close).unwrap();
    let idle = render_frame(&runtime, &app, size);
    let tab = KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(tab));
    app.handle_input(&InputEvent::KeyUp(tab));
    app.advance_clock(0.2);
    app.build_frame().unwrap();
    assert_eq!(app.tree().focused(), Some(close));
    let focused = render_frame(&runtime, &app, size);
    let inside = crop(&focused, rect);
    let changed = idle
        .pixels()
        .zip(focused.pixels())
        .filter(|(a, b)| a != b)
        .count();
    let on_button = crop(&idle, rect)
        .pixels()
        .zip(inside.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert!(on_button > 0, "Tab shows an outline on Close");
    assert_eq!(
        on_button, changed,
        "the focus outline extends into the neighbouring controls"
    );
}

fn recorder() -> (
    Rc<RefCell<Vec<DialogOutcome>>>,
    impl FnOnce(DialogOutcome) + 'static,
) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    (seen, move |outcome| sink.borrow_mut().push(outcome))
}

#[test]
fn a_dialog_outcome_reaches_its_route_once() {
    let (mut aqua, mut app, id, _directory) = started();
    let (seen, route) = recorder();
    app.shell.dialogs.route(RequestId(41), route);
    aqua.dispatch_dialog(&mut app, id, RequestId(41), DialogOutcome::Dismissed);
    aqua.dispatch_dialog(&mut app, id, RequestId(41), DialogOutcome::Dismissed);
    assert_eq!(*seen.borrow(), vec![DialogOutcome::Dismissed]);
}

#[test]
fn routes_are_distinguished_by_request() {
    let (mut aqua, mut app, id, _directory) = started();
    let (first, first_route) = recorder();
    let (second, second_route) = recorder();
    app.shell.dialogs.route(RequestId(1), first_route);
    app.shell.dialogs.route(RequestId(2), second_route);
    aqua.dispatch_dialog(
        &mut app,
        id,
        RequestId(2),
        DialogOutcome::Failed("no".into()),
    );
    assert!(first.borrow().is_empty());
    assert_eq!(*second.borrow(), vec![DialogOutcome::Failed("no".into())]);
    assert!(
        app.shell
            .dialogs
            .complete(RequestId(1), DialogOutcome::Dismissed)
    );
    assert_eq!(first.borrow().len(), 1);
}

#[test]
fn destroying_the_window_drops_pending_routes() {
    let (mut aqua, mut app, id, _directory) = started();
    let (seen, route) = recorder();
    app.shell.dialogs.route(RequestId(7), route);
    aqua.dispatch_window_event(&mut app, id, &WindowEvent::Destroyed(id));
    assert!(
        !app.shell
            .dialogs
            .complete(RequestId(7), DialogOutcome::Dismissed)
    );
    assert!(seen.borrow().is_empty());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn viewer_close_leaves_the_native_window_controls_available() {
    use aqua::Application;
    use aqua_core::{InputEvent, PointerButton, PointerEvent, PointerKind};
    use aqua_protocol::chrome::{ClientChromeHit, client_chrome_hit};
    use editor_aqua::shell::application::SectionViews;
    use editor_aqua::ui::{
        media::preview::{Action, Preview},
        theme::ArtisanTheme,
    };
    use test_support::editor::shell::{Motion, ThreadShell};
    let mut opened = ThreadShell::open("preview", "close", Motion::Reduced);
    let window = opened.window("preview");
    let image = opened
        .resources
        .images
        .insert(aqua_media::decode::DecodedImage::from_rgba(2, 1, vec![255; 8]).unwrap())
        .unwrap();
    let now = opened.shell.core.clock().now();
    let preview = Preview::from_ready(
        1,
        opened.host.id.clone(),
        opened.shell.core.host(&opened.host.id).unwrap().instance(),
        image,
        "image".into(),
        now,
    );
    let mut app = ShellApplication::new(
        EditorFiles {
            dir: opened.directory.path().to_owned(),
        },
        opened.resources,
        RootViews::default(),
    );
    app.shell = opened.shell;
    let closed = Rc::new(std::cell::Cell::new(false));
    let sink = Rc::clone(&closed);
    let theme = ArtisanTheme::resolved();
    let overlay = editor_aqua::shell::titlebar::below_workspace_bar(&theme, &window, |size| {
        preview.view(
            &theme,
            size,
            now,
            true,
            Rc::new(move |_, action| sink.set(matches!(action, Action::Close))),
        )
    });
    let body = app
        .views
        .build(&mut app.shell, app.ui.ui_mut(), &window)
        .unwrap();
    app.ui
        .ui_mut()
        .mount(|_| {
            aqua_ui::element::Container::new()
                .width(1000.0)
                .height(700.0)
                .child(body)
                .child(overlay)
                .build()
        })
        .unwrap();
    app.ui.ui_mut().build_frame().unwrap();
    let tree = app.ui.ui().tree();
    let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from("image-preview-close"));
    let rect = tree
        .visual_rect(tree.sole_node_with_key(key).unwrap())
        .unwrap();
    let position = aqua_core::Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let regions = app.chrome_regions(&window).unwrap();
    assert_eq!(
        client_chrome_hit(&regions, f64::from(position.x), f64::from(position.y)),
        ClientChromeHit::Client
    );
    for control in [
        aqua::prelude::CaptionControl::Minimize,
        aqua::prelude::CaptionControl::Maximize,
        aqua::prelude::CaptionControl::Close,
    ] {
        let (_, top, _, height) = regions
            .caption_controls
            .iter()
            .find(|region| region.control == control)
            .unwrap()
            .bounds;
        assert!(top + height <= f64::from(rect.y));
    }
    let pointer = |buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position,
        buttons,
    };
    app.ui
        .ui_mut()
        .handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
    app.ui
        .ui_mut()
        .handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
    assert!(closed.get());
}
