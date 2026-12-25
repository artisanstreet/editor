use aqua::prelude::{AquaWindowId, InputEvent, ObservedWindowState, WindowEvent, WindowOptions};
use aqua::{AppCtx, Application, Aqua, AquaConfig, UiApp};
use aqua_ui::element::{Container, Element, Text};
use editor_aqua::core::EditorFiles;
use editor_aqua::shell::{
    application::{SectionViews, ShellApplication},
    host::{Shell, ShellResources},
    refresh::Invalidation,
};
use std::{cell::RefCell, rc::Rc};

struct Probe {
    scale_was_already_applied: Rc<RefCell<Vec<(f64, bool)>>>,
    runtime: Vec<(f32, aqua_core::Size)>,
}

impl SectionViews for Probe {
    fn build(
        &mut self,
        _: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Result<Element, editor_aqua::shell::application::BuildError> {
        self.runtime.push((ui.scale(), ui.viewport()));
        let changed = ui
            .tree_mut()
            .set_layout_pixel_scale(Some(test_support::float::narrow(window.scale_factor)));
        self.scale_was_already_applied
            .borrow_mut()
            .push((window.scale_factor, !changed));
        Ok(Container::new()
            .child(Text::new("scale").width(80.0).height(40.0).build())
            .build())
    }

    fn input(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
        _: &InputEvent,
        _: bool,
    ) -> Invalidation {
        Invalidation::default()
    }

    fn wake(
        &mut self,
        _: &mut Shell,
        _: &mut UiApp,
        _: &mut AppCtx<'_>,
        _: AquaWindowId,
    ) -> Invalidation {
        Invalidation::default()
    }
}

#[cfg(target_os = "macos")]
#[test]
fn dragging_below_the_traffic_lights_stops_at_the_titlebar_edge_at_every_zoom() {
    use aqua_protocol::chrome::{ClientChromeHit, client_chrome_hit};
    use editor_aqua::shell::layout::TITLEBAR_HEIGHT;

    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let views = Probe {
        scale_was_already_applied: Rc::default(),
        runtime: Vec::new(),
    };
    let app = ShellApplication::new(files, ShellResources::new(1.0).unwrap(), views);
    let mut window = ObservedWindowState::new(
        AquaWindowId::new(3).unwrap(),
        "drag".into(),
        WindowOptions::default().inner_size,
    );
    for zoom in [0.67, 1.0, 1.5, 2.0] {
        window.zoom = zoom;
        let regions = app.chrome_regions(&window).unwrap();
        let hit = |y| client_chrome_hit(&regions, window.inner_size.width / 2.0, y / zoom);
        let edge = f64::from(TITLEBAR_HEIGHT);
        assert_eq!(hit(edge - 1.0), ClientChromeHit::Drag);
        assert_eq!(hit(edge + 1.0), ClientChromeHit::Client);
    }
}

#[test]
fn scale_change_reaches_layout_before_the_rebuild() {
    let directory = tempfile::tempdir().unwrap();
    let files = EditorFiles {
        dir: directory.path().to_owned(),
    };
    let seen = Rc::new(RefCell::new(Vec::new()));
    let views = Probe {
        scale_was_already_applied: Rc::clone(&seen),
        runtime: Vec::new(),
    };
    let mut app = ShellApplication::new(files.clone(), ShellResources::new(1.0).unwrap(), views);
    let mut core = test_support::editor::core::test_core(&files.dir);
    core.set_image_assets(app.shell.images().clone());
    app.shell.core = core;
    app.shell.entry.sync(&app.shell.core);
    let mut aqua = Aqua::new(AquaConfig {
        headless: true,
        ..AquaConfig::default()
    })
    .unwrap();
    let id = AquaWindowId::new(3).unwrap();
    let size = WindowOptions::default().inner_size;
    aqua.add_headless_window(ObservedWindowState::new(id, "test".into(), size));
    aqua.dispatch_start(&mut app, id);
    seen.borrow_mut().clear();
    aqua.dispatch_window_event(&mut app, id, &WindowEvent::ScaleChanged(id, 1.75));
    let seen = seen.borrow();
    assert!(!seen.is_empty(), "scale change did not rebuild");
    assert_eq!(seen.last(), Some(&(1.75, true)));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one DPI scenario walked through resize and scale change"
)]
fn startup_scale_drives_physical_accessibility_bounds_through_resize_and_dpi_change() {
    for initial_scale in [1.25_f64, 2.0] {
        let directory = tempfile::tempdir().unwrap();
        let files = EditorFiles {
            dir: directory.path().to_owned(),
        };
        let views = Probe {
            scale_was_already_applied: Rc::default(),
            runtime: Vec::new(),
        };
        let mut app =
            ShellApplication::new(files.clone(), ShellResources::new(1.0).unwrap(), views);
        let mut core = test_support::editor::core::test_core(&files.dir);
        core.set_image_assets(app.shell.images().clone());
        app.shell.core = core;
        app.shell.entry.sync(&app.shell.core);
        let mut aqua = Aqua::new(AquaConfig {
            headless: true,
            ..AquaConfig::default()
        })
        .unwrap();
        let id = AquaWindowId::new(4).unwrap();
        let mut size = WindowOptions::default().inner_size;
        size.width = 800.0;
        size.height = 600.0;
        let mut observed = ObservedWindowState::new(id, "scaled".into(), size);
        observed.scale_factor = initial_scale;
        aqua.add_headless_window(observed.clone());
        aqua.dispatch_start(&mut app, id);
        assert!(
            !app.views.runtime.is_empty(),
            "startup must build the probe view"
        );
        assert!(
            app.views.runtime.iter().all(|(scale, viewport)| {
                (f64::from(*scale) - initial_scale).abs() <= test_support::float::TOLERANCE
                    && *viewport == aqua_core::Size::new(800.0, 600.0)
            }),
            "the observed viewport and scale must be installed before the first build"
        );
        let bounds =
            |app: &mut ShellApplication<Probe>, aqua: &Aqua, observed: &ObservedWindowState| {
                app.build_scene(observed, aqua.clock());
                app.a11y_nodes_for(id)
                    .unwrap()
                    .2
                    .into_iter()
                    .find(|node| node.semantic.label == "scale")
                    .expect("the probe text must expose accessibility bounds")
                    .bounds
                    .unwrap()
            };
        let initial = bounds(&mut app, &aqua, &observed);
        assert_eq!(
            (initial.w, initial.h),
            (
                80.0 * test_support::float::narrow(initial_scale),
                40.0 * test_support::float::narrow(initial_scale)
            ),
            "initial accessibility bounds must use physical pixels"
        );

        size.width = 960.0;
        size.height = 720.0;
        observed.inner_size = size;
        aqua.dispatch_window_event(&mut app, id, &WindowEvent::Resized(id, size));
        let resized = bounds(&mut app, &aqua, &observed);
        assert_eq!(
            (resized.w, resized.h),
            (initial.w, initial.h),
            "ordinary resize must preserve the startup DPI scale"
        );
        assert_eq!(
            app.views.runtime.last(),
            Some(&(
                test_support::float::narrow(initial_scale),
                aqua_core::Size::new(960.0, 720.0)
            )),
            "ordinary resize must update the logical viewport while retaining scale"
        );

        observed.scale_factor = if (initial_scale - 1.25).abs() <= test_support::float::TOLERANCE {
            2.0
        } else {
            1.25
        };
        aqua.dispatch_window_event(
            &mut app,
            id,
            &WindowEvent::ScaleChanged(id, observed.scale_factor),
        );
        let changed = bounds(&mut app, &aqua, &observed);
        assert_eq!(
            (changed.w, changed.h),
            (
                80.0 * test_support::float::narrow(observed.scale_factor),
                40.0 * test_support::float::narrow(observed.scale_factor)
            ),
            "a DPI transition must update physical accessibility bounds"
        );
        assert_eq!(
            app.views.runtime.last(),
            Some(&(
                test_support::float::narrow(observed.scale_factor),
                aqua_core::Size::new(960.0, 720.0)
            )),
            "a DPI transition must preserve the logical viewport"
        );
    }
}
