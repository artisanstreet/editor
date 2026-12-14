use super::RootViews;
use aqua_ui::element::Container;

#[test]
fn preview_fades_to_both_endpoints_without_a_present_callback_between_steps() {
    use crate::shell::application::{NotificationStart, SectionViews, ShellApplication};
    use crate::ui::media::preview::{Action, Preview};
    use std::time::Duration;
    use test_support::clock::ManualClock;
    use test_support::editor::core::StubbedHost;
    use test_support::editor::shell::{headless, window_id};

    let clock = ManualClock::starting_at(1_700_000_000_000);
    let stub = StubbedHost::start_with_clock(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
        clock.clock(),
    );
    let resources = crate::shell::host::ShellResources::new(1.0).unwrap();
    let image = resources
        .images
        .insert(aqua_media::decode::DecodedImage::from_rgba(2, 1, vec![255; 8]).unwrap())
        .unwrap();
    let mut app = ShellApplication::new(
        crate::core::EditorFiles {
            dir: stub.directory.path().to_owned(),
        },
        resources,
        RootViews::default(),
    );
    app.notifications_start = NotificationStart::Disabled;
    let instance = stub.host().instance();
    app.shell.core = stub.core;
    app.shell.core.set_image_assets(app.shell.images().clone());
    let thread = artisan_api::ThreadId::from("preview");
    app.shell.core.navigate(crate::core::Screen::Thread {
        host: stub.host.clone(),
        thread: thread.clone(),
    });
    app.shell.entry.sync(&app.shell.core);
    let workspace = app.shell.entry.workspace_mut().unwrap();
    workspace
        .conversation
        .open_thread(&mut app.shell.core, stub.host.clone(), thread);
    workspace.sync_composer(&app.shell.core, app.ui.ui_mut());
    let now = app.shell.core.clock().now();
    app.views.media_views.image_preview = Some(super::ImagePreview {
        origin: super::PreviewOrigin::Composer,
        owner: None,
        view: Preview::from_ready(1, stub.host, instance, image, "opener".into(), now),
        sampled_at: now,
        focus_pending: true,
    });
    let id = window_id();
    let size = aqua::prelude::WindowOptions::default().inner_size;
    let window = aqua::prelude::ObservedWindowState::new(id, "preview".into(), size);
    let mut runtime = headless(window.clone());
    let ui = app.ui.ui_mut();
    ui.set_viewport(800.0, 600.0, 1.0);
    let element = app.views.build(&mut app.shell, ui, &window).unwrap();
    ui.mount(|_| element).unwrap();
    ui.build_frame().unwrap();
    app.mounted = true;
    let opacity = |ui: &aqua::UiApp| {
        let root = RootViews::preview_root(ui).unwrap();
        ui.tree().get(root).unwrap().paint().opacity.unwrap_or(1.0)
    };
    test_support::assert_near!(opacity(app.ui.ui()), 0.0);
    runtime.dispatch_frame_completed(&mut app, id, 1);
    let start = runtime.clock();
    runtime.draw_ready(&mut app, start);
    let step = Duration::from_millis(100);
    clock.advance(step);
    runtime.draw_ready(&mut app, start + step);
    let middle = opacity(app.ui.ui());
    assert!(middle > 0.0 && middle < 1.0, "opening opacity: {middle}");
    runtime.dispatch_window_event(
        &mut app,
        id,
        &aqua::prelude::WindowEvent::Occluded(id, true),
    );
    clock.advance(step * 2);
    runtime.draw_ready(&mut app, start + step * 3);
    test_support::assert_near!(opacity(app.ui.ui()), middle);
    runtime.dispatch_window_event(
        &mut app,
        id,
        &aqua::prelude::WindowEvent::Occluded(id, false),
    );
    runtime.draw_ready(&mut app, start + step * 3);
    test_support::assert_near!(opacity(app.ui.ui()), 1.0);
    app.views
        .media_views
        .preview_actions
        .borrow_mut()
        .push_back((1, Action::Close));
    runtime.dispatch_frame_completed(&mut app, id, 2);
    clock.advance(step);
    runtime.draw_ready(&mut app, start + step * 4);
    let middle = opacity(app.ui.ui());
    assert!(middle > 0.0 && middle < 1.0, "closing opacity: {middle}");
    clock.advance(step * 2);
    runtime.draw_ready(&mut app, start + step * 6);
    assert!(RootViews::preview_root(app.ui.ui()).is_none());
}

#[test]
fn preview_focus_wraps_within_the_overlay_and_recovers_from_outside_focus() {
    let mut resources = crate::shell::host::ShellResources::new(1.0).unwrap();
    let ui = &mut resources.ui;
    ui.set_viewport(600.0, 400.0, 1.0);
    ui.mount(|_| {
        Container::new()
            .child(Container::new().build().with_key("outside").focusable(true))
            .child(
                Container::new()
                    .child(
                        Container::new()
                            .build()
                            .with_key("previous")
                            .focusable(true),
                    )
                    .child(Container::new().build().with_key("next").focusable(true))
                    .build()
                    .with_key("image-preview")
                    .focusable(true),
            )
            .build()
    })
    .unwrap();
    ui.build_frame().unwrap();
    assert!(ui.focus_key("image-preview"));
    let root = ui.tree().focused().unwrap();
    assert!(RootViews::cycle_preview_focus(ui, false));
    let previous = ui.tree().focused().unwrap();
    assert!(ui.focus_key("previous"));
    assert_eq!(ui.tree().focused(), Some(previous));
    assert!(RootViews::cycle_preview_focus(ui, false));
    let next = ui.tree().focused().unwrap();
    assert!(ui.focus_key("next"));
    assert_eq!(ui.tree().focused(), Some(next));
    assert!(RootViews::cycle_preview_focus(ui, false));
    assert_eq!(ui.tree().focused(), Some(root));
    assert!(RootViews::cycle_preview_focus(ui, true));
    assert_eq!(ui.tree().focused(), Some(next));
    assert!(ui.focus_key("outside"));
    assert!(RootViews::cycle_preview_focus(ui, false));
    assert_eq!(ui.tree().focused(), Some(root));
    assert!(ui.focus_key("outside"));
    assert!(RootViews::cycle_preview_focus(ui, true));
    assert_eq!(ui.tree().focused(), Some(next));
}

#[test]
fn preview_root_is_found_while_mounted_and_gone_once_a_rebuild_drops_it() {
    let mut resources = crate::shell::host::ShellResources::new(1.0).unwrap();
    let ui = &mut resources.ui;
    ui.set_viewport(600.0, 400.0, 1.0);
    let with_preview = || {
        Container::new()
            .child(Container::new().build().with_key("content"))
            .child(Container::new().build().with_key("image-preview"))
            .build()
    };
    ui.mount(|_| with_preview()).unwrap();
    ui.build_frame().unwrap();
    assert!(RootViews::preview_root(ui).is_some());
    ui.refresh(vec![
        Container::new()
            .child(Container::new().build().with_key("content"))
            .build(),
    ])
    .unwrap();
    ui.build_frame().unwrap();
    assert!(RootViews::preview_root(ui).is_none());
}
