use super::*;
use editor_core::{ForgeClient, HostConfig, HostKind};

fn connected() -> (tempfile::TempDir, Core, HostConfig) {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut core = test_support::editor::core::test_core(directory.path());
    let config = HostConfig {
        id: HostId("preview".into()),
        name: "preview".into(),
        address: "127.0.0.1:1".into(),
        fingerprint: "0".repeat(64),
        kind: HostKind::Remote,
    };
    let client = ForgeClient::new(
        &config.address,
        &config.fingerprint,
        core.identity().expect("identity"),
    )
    .expect("client");
    test_support::editor::core::connect_client(&mut core, &config, client);
    (directory, core, config)
}

fn fixture() -> (
    tempfile::TempDir,
    Core,
    HostConfig,
    aqua::images::ImageAssets,
    Preview,
) {
    let (directory, core, config) = connected();
    let instance = core.host(&config.id).expect("host").instance();
    let assets = aqua::images::ImageAssets::default();
    let image = assets
        .insert(aqua_media::decode::DecodedImage::from_rgba(2, 1, vec![255; 8]).expect("image"))
        .expect("asset");
    let fetcher = MediaFetcher::new("preview", |_| {
        Box::pin(async {
            Err(crate::ui::media::source::MediaLoadError::Fetch(
                super::super::source::MediaFailure::Missing,
            ))
        })
    })
    .owned_by(&[42], 1);
    let sources = vec![
        "first.png".to_owned().into(),
        "second.png".to_owned().into(),
    ];
    let preview = Preview::new(
        7,
        config.id.clone(),
        instance,
        fetcher,
        Images::new(),
        sources,
        0,
        image,
        Instant::now(),
    )
    .expect("preview");
    (directory, core, config, assets, preview)
}

#[test]
fn navigation_and_swipes_obey_boundaries_and_dismissal_rules() {
    let (_directory, core, _config, _assets, mut preview) = fixture();
    let now = Instant::now();
    assert!(!preview.dispatch(6, Action::Navigate(true), &core, now, false));
    assert!(!preview.dispatch(7, Action::Navigate(false), &core, now, false));
    let viewport = Size {
        w: 1000.0,
        h: 800.0,
    };
    let point = |x: f32, y: f32| aqua_core::Point { x, y };
    let act = |preview: &mut Preview, action| preview.dispatch(7, action, &core, now, false);
    assert!(!act(
        &mut preview,
        Action::Press {
            at: point(100.0, 20.0),
            picture: true
        }
    ));
    assert!(act(
        &mut preview,
        Action::Drag {
            at: point(40.0, 22.0),
            viewport
        }
    ));
    assert!(act(
        &mut preview,
        Action::Release {
            at: point(40.0, 22.0)
        }
    ));
    assert_eq!(preview.gallery_index(), 1);
    assert!(!act(
        &mut preview,
        Action::Press {
            at: point(10.0, 10.0),
            picture: false
        }
    ));
    assert!(!act(
        &mut preview,
        Action::Release {
            at: point(60.0, 10.0)
        }
    ));
    assert!(preview.closing.is_none());
    assert!(!preview.dispatch(7, Action::Navigate(true), &core, now, false));
    assert!(preview.dispatch(7, Action::Close, &core, now, false));
    assert!(!preview.finished(now, false));
    assert!(preview.finished(now + Duration::from_millis(250), false));
}

#[test]
fn a_click_on_the_backdrop_closes_and_a_click_on_the_picture_does_not() {
    let (_directory, core, _config, _assets, mut preview) = fixture();
    let now = Instant::now();
    let point = |x: f32, y: f32| aqua_core::Point { x, y };
    for picture in [true, false] {
        assert!(!preview.dispatch(
            7,
            Action::Press {
                at: point(10.0, 10.0),
                picture
            },
            &core,
            now,
            false
        ));
        assert_eq!(
            preview.dispatch(
                7,
                Action::Release {
                    at: point(12.0, 11.0)
                },
                &core,
                now,
                false
            ),
            !picture
        );
        assert_eq!(preview.closing.is_some(), !picture);
    }
}

#[test]
fn the_wheel_zooms_about_the_cursor_and_drags_pan_only_where_the_picture_overflows() {
    let (_directory, core, _config, _assets, mut preview) = fixture();
    let now = Instant::now();
    let viewport = Size { w: 4.0, h: 4.0 };
    let point = |x: f32, y: f32| aqua_core::Point { x, y };
    let act = |preview: &mut Preview, action| preview.dispatch(7, action, &core, now, false);
    let wheel = |delta: f32| Action::Zoom {
        at: point(2.0, 2.0),
        factor: wheel_zoom(delta),
        viewport,
    };

    assert!(!act(&mut preview, wheel(16.0)));
    assert!(act(&mut preview, wheel(-16.0)));
    assert!((preview.zoom - 1.2).abs() < 1e-4);
    for _ in 0..40 {
        act(&mut preview, wheel(-16.0));
    }
    assert_eq!((preview.zoom).to_bits(), 8.0_f32.to_bits());
    assert_eq!(preview.pan, point(0.0, 0.0));

    act(
        &mut preview,
        Action::Press {
            at: point(2.0, 2.0),
            picture: true,
        },
    );
    assert!(act(
        &mut preview,
        Action::Drag {
            at: point(50.0, 50.0),
            viewport
        }
    ));
    assert_eq!(preview.pan, point(2.0, 0.0));
    assert!(!act(
        &mut preview,
        Action::Release {
            at: point(50.0, 50.0)
        }
    ));
    assert_eq!(preview.gallery_index(), 0);

    for _ in 0..40 {
        act(&mut preview, wheel(16.0));
    }
    assert_eq!((preview.zoom, preview.pan), (1.0, point(0.0, 0.0)));
}

#[test]
fn replacement_host_cannot_drive_a_preview_from_the_previous_instance() {
    let (_directory, mut core, config, _assets, mut preview) = fixture();
    let old = core.host(&config.id).unwrap().instance();
    core.remove_host(&config.id).unwrap();
    let client = ForgeClient::new(
        &config.address,
        &config.fingerprint,
        core.identity().unwrap(),
    )
    .unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    assert_ne!(core.host(&config.id).unwrap().instance(), old);
    assert!(!preview.is_live(&core));
    assert!(!preview.dispatch(7, Action::Navigate(true), &core, Instant::now(), false));
    assert!(!preview.refresh(&core));
    assert_eq!(preview.gallery_index(), 0);
}

#[test]
fn open_request_retains_the_opener_and_rejects_invalid_gallery_index() {
    let (_directory, core, config, _assets, preview) = fixture();
    let instance = core.host(&config.id).unwrap().instance();
    let Content::Gallery {
        fetcher, sources, ..
    } = &preview.content
    else {
        panic!("gallery")
    };
    let request = OpenPreview {
        fetcher: fetcher.clone(),
        subject: Subject::Gallery {
            sources: sources.clone(),
            index: 1,
            image: preview.picture.image().unwrap().clone(),
        },
        opener_key: "row-42-image-1".into(),
    };
    let opened = Preview::from_request(
        8,
        config.id.clone(),
        instance,
        Images::new(),
        request.clone(),
        Instant::now(),
    )
    .unwrap();
    assert_eq!(opened.opener_key(), Some("row-42-image-1"));
    assert_eq!(opened.gallery_index(), 1);
    let invalid = OpenPreview {
        subject: Subject::Gallery {
            sources: sources.clone(),
            index: 2,
            image: preview.picture.image().unwrap().clone(),
        },
        ..request
    };
    assert!(
        Preview::from_request(
            9,
            config.id,
            instance,
            Images::new(),
            invalid,
            Instant::now()
        )
        .is_none()
    );
}

#[test]
fn mounted_preview_emits_source_frame_with_supported_entrance_transform() {
    use aqua::{UiApp, prelude::DisplayItem};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Container;

    let (_directory, _core, _config, _assets, preview) = fixture();
    let when = preview.started + Duration::from_millis(125);
    let theme = ArtisanTheme::resolved();
    let viewport = Size { w: 800.0, h: 600.0 };
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        Container::new()
            .width(viewport.w)
            .height(viewport.h)
            .child(preview.view(&theme, viewport, when, false, Rc::new(|_, _| {})))
            .build()
    })
    .unwrap();
    app.set_viewport(viewport.w, viewport.h, 1.0);
    app.build_frame().unwrap();
    let scene = app.tree_mut().emit_scene();
    let transforms: Vec<_> = scene
        .iter()
        .filter_map(|(_, item)| match item {
            DisplayItem::PushTransform(transform) => Some(transform),
            DisplayItem::SrgbaRect { .. }
            | DisplayItem::Shader { .. }
            | DisplayItem::Shape { .. }
            | DisplayItem::PushQuadPulse(_)
            | DisplayItem::PopQuadPulse
            | DisplayItem::PushSpin(_)
            | DisplayItem::PopSpin
            | DisplayItem::SvgMask { .. }
            | DisplayItem::TransformedSvg { .. }
            | DisplayItem::HslaShadow { .. }
            | DisplayItem::VectorPath { .. }
            | DisplayItem::TriangleMesh { .. }
            | DisplayItem::HslaBorder { .. }
            | DisplayItem::BackgroundPaint { .. }
            | DisplayItem::Quad { .. }
            | DisplayItem::PushRoundedClip { .. }
            | DisplayItem::PushPathClip { .. }
            | DisplayItem::Shadow { .. }
            | DisplayItem::PushTextColorMap(_)
            | DisplayItem::PopTextColorMap
            | DisplayItem::PushHslTextColorMap(_)
            | DisplayItem::PushHslTextShimmer(_)
            | DisplayItem::PopHslTextColorMap
            | DisplayItem::PushHslTextColor(_)
            | DisplayItem::PopHslTextColor
            | DisplayItem::PushTextOpacity(_)
            | DisplayItem::PopTextOpacity
            | DisplayItem::PushHslaTextSelection(_)
            | DisplayItem::PopHslaTextSelection
            | DisplayItem::PushSourceHslTextColor(_)
            | DisplayItem::PopSourceHslTextColor
            | DisplayItem::PushContentBlur { .. }
            | DisplayItem::PopContentBlur
            | DisplayItem::PopTransform
            | DisplayItem::Image { .. }
            | DisplayItem::Vector { .. }
            | DisplayItem::Rect { .. }
            | DisplayItem::PushClip { .. }
            | DisplayItem::PushContentMask { .. }
            | DisplayItem::PopClip
            | DisplayItem::PushOpacity(_)
            | DisplayItem::PopOpacity
            | DisplayItem::BackdropBlurRounded { .. }
            | DisplayItem::BackdropBlurPath { .. }
            | DisplayItem::BackdropBlur { .. }
            | DisplayItem::Text { .. }
            | DisplayItem::External { .. } => None,
        })
        .collect();
    assert!(transforms.iter().any(|transform| transform.a > 0.96
        && transform.a < 1.0
        && transform.a.to_bits() == transform.d.to_bits()
        && transform.b.abs() < f32::EPSILON
        && transform.c.abs() < f32::EPSILON
        && transform.tx.is_finite()
        && transform.ty.is_finite()));
    assert_eq!(
        transforms.len(),
        scene
            .iter()
            .filter(|(_, item)| matches!(item, DisplayItem::PopTransform))
            .count()
    );
}

#[test]
fn ready_only_preview_retains_image_and_ignores_gallery_navigation() {
    let (_directory, core, config, assets, gallery) = fixture();
    let instance = core.host(&config.id).unwrap().instance();
    let image = gallery.picture.image().unwrap().clone();
    let weak = image.downgrade();
    let now = Instant::now();
    let mut preview =
        Preview::from_ready(11, config.id, instance, image, "attachment-1".into(), now);
    drop(gallery);
    assert!(weak.upgrade().is_some());
    assert_eq!(preview.opener_key(), Some("attachment-1"));
    assert!(!preview.dispatch(11, Action::Navigate(true), &core, now, false));
    assert!(!preview.dispatch(
        11,
        Action::Press {
            at: aqua_core::Point { x: 60.0, y: 2.0 },
            picture: true
        },
        &core,
        now,
        false
    ));
    assert!(!preview.refresh(&core));
    assert!(matches!(preview.content, Content::Local));
    assert!(preview.dispatch(11, Action::Close, &core, now, true));
    assert!(preview.finished(now, true));
    drop(preview);
    assert!(weak.upgrade().is_none());
    assert_eq!(assets.stats().images, 0);
}

#[test]
fn ready_only_preview_rejects_replaced_host_and_stale_actions() {
    let (_directory, mut core, config, _assets, gallery) = fixture();
    let instance = core.host(&config.id).unwrap().instance();
    let mut preview = Preview::from_ready(
        11,
        config.id.clone(),
        instance,
        gallery.picture.image().unwrap().clone(),
        "attachment-1".into(),
        Instant::now(),
    );
    assert!(!preview.dispatch(10, Action::Close, &core, Instant::now(), false));
    core.remove_host(&config.id).unwrap();
    let client = ForgeClient::new(
        &config.address,
        &config.fingerprint,
        core.identity().unwrap(),
    )
    .unwrap();
    test_support::editor::core::connect_client(&mut core, &config, client);
    assert!(!preview.is_live(&core));
    assert!(!preview.dispatch(11, Action::Close, &core, Instant::now(), false));
}

#[test]
fn a_failed_preview_names_the_cause_and_retries_the_fetch() {
    use aqua::UiApp;
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use std::cell::RefCell;

    let (_directory, core, _config, assets, mut preview) = fixture();
    let now = Instant::now();
    assert!(preview.dispatch(7, Action::Navigate(true), &core, now, true));
    let Content::Gallery { loader, .. } = &preview.content else {
        unreachable!("the fixture opens a gallery")
    };
    let loader = loader.clone();
    let deadline = Instant::now() + Duration::from_secs(5);
    while preview.picture.failure().is_none() {
        loader.drain(&assets);
        preview.refresh(&core);
        assert!(Instant::now() < deadline, "the missing file fails in time");
        std::thread::yield_now();
    }
    let texts = |preview: &Preview, actions: &Rc<RefCell<Vec<Action>>>| {
        let sink = Rc::clone(actions);
        let view = preview.view(
            &ArtisanTheme::resolved(),
            Size { w: 800.0, h: 600.0 },
            now,
            true,
            Rc::new(move |_, action| sink.borrow_mut().push(action)),
        );
        let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
        app.mount(|_| view).unwrap();
        app.set_viewport(800.0, 600.0, 1.0);
        app.build_frame().unwrap();
        let said: Vec<String> = app
            .tree()
            .traverse()
            .into_iter()
            .filter_map(|node| match &app.tree().get(node)?.kind {
                aqua_ui::tree::NodeKind::Text(text) => Some(text.text().to_owned()),
                aqua_ui::tree::NodeKind::Box(_)
                | aqua_ui::tree::NodeKind::Media(_)
                | aqua_ui::tree::NodeKind::Scroll(_)
                | aqua_ui::tree::NodeKind::Canvas(_)
                | aqua_ui::tree::NodeKind::Viewport3D(_) => None,
            })
            .collect();
        (app, said)
    };
    let actions = Rc::new(RefCell::new(Vec::new()));
    let (mut app, said) = texts(&preview, &actions);
    assert!(said.iter().any(|text| text == "File not found"));
    assert!(said.iter().any(|text| text == "Try again"));
    assert!(app.focus_key("image-preview-retry"));
    let enter = KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    assert_eq!(actions.borrow().as_slice(), &[Action::Retry]);
    assert!(preview.dispatch(7, Action::Retry, &core, now, true));
    let (_app, said) = texts(&preview, &actions);
    assert!(said.iter().any(|text| text == "Loading image…"));
}

#[test]
fn the_viewer_shows_the_inline_copy_then_swaps_in_the_original_it_alone_holds() {
    use crate::ui::media::source::MediaRequest;
    use std::sync::{Arc, Mutex};
    let (_directory, core, config) = connected();
    let instance = core.host(&config.id).expect("host").instance();
    let assets = aqua::images::ImageAssets::default();
    let requests = Arc::new(Mutex::new(Vec::<MediaRequest>::new()));
    let seen = Arc::clone(&requests);
    let fetcher = MediaFetcher::new("preview", move |request| {
        let bytes = match request.size {
            ImageSize::Original => preview_png(3),
            ImageSize::Fit(_) => preview_png(1),
        };
        seen.lock().expect("requests").push(request);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[42], 1);
    let loader = Images::new();
    let source: MediaSource = "shot.png".to_owned().into();
    let inline_size = ImageSize::Fit(artisan_api::Edge::fit(700));
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    let inline = test_support::wait::wait_for(
        "the inline copy to decode",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            match loader.request(
                &fetcher,
                &source,
                "image-0",
                inline_size,
                1,
                Arc::clone(&wake),
            ) {
                Some(Ok(image))
                    if matches!(image.status(), aqua::images::ImageStatus::Ready { .. }) =>
                {
                    Some(image)
                }
                Some(Err(error)) => panic!("the inline copy failed: {error:?}"),
                Some(Ok(_)) | None => None,
            }
        },
    );
    let mut preview = Preview::new(
        7,
        config.id,
        instance,
        fetcher,
        loader.clone(),
        vec![source],
        0,
        inline.clone(),
        Instant::now(),
    )
    .expect("preview");
    assert!(
        matches!(&preview.picture, Picture::Upgrading(shown) if shown.id() == inline.id()),
        "the viewer did not open on the inline copy"
    );
    let original = test_support::wait::wait_for(
        "the original to replace the inline copy",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            preview.refresh(&core);
            if let Picture::Settled(original) = &preview.picture {
                Some(original.clone())
            } else {
                None
            }
        },
    );
    assert!(matches!(
        original.status(),
        aqua::images::ImageStatus::Ready { width: 3, .. }
    ));
    assert!(
        requests
            .lock()
            .expect("requests")
            .iter()
            .map(|request| request.size)
            .eq([inline_size, ImageSize::Original])
    );
    let kept = original.downgrade();
    drop(original);
    drop(preview);
    assert!(
        kept.upgrade().is_none(),
        "the full-size image outlived the viewer"
    );
    assert!(matches!(
        inline.status(),
        aqua::images::ImageStatus::Ready { width: 1, .. }
    ));
}

fn preview_png(width: u32) -> std::sync::Arc<[u8]> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(width, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("the PNG encodes");
    bytes.into_inner().into()
}

fn shown_images(preview: &Preview, now: Instant) -> usize {
    let viewport = Size::new(800.0, 600.0);
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(|_| {
        preview.view(
            &ArtisanTheme::resolved(),
            viewport,
            now,
            true,
            Rc::new(|_, _| {}),
        )
    })
    .expect("mount the preview");
    app.set_viewport(viewport.w, viewport.h, 1.0);
    app.build_frame().expect("draw the preview");
    image_bounds(&mut app).len()
}

fn comparison_fixture() -> (tempfile::TempDir, Core, Preview, aqua::ImageAssets, Instant) {
    let (directory, core, config) = connected();
    let instance = core
        .host(&config.id)
        .expect("connected preview host")
        .instance();
    let model: Rc<ImageCompare> = Rc::new(
        serde_json::from_str(r#"{"before":{"src":"before.png"},"after":{"src":"after.png"}}"#)
            .expect("valid comparison model"),
    );
    let loader = Images::new();
    let assets = aqua::ImageAssets::default();
    let fetcher =
        MediaFetcher::new("preview", |_| Box::pin(async { Ok(preview_png(2)) })).owned_by(&[42], 1);
    let state =
        CompareState::new(&model, fetcher, loader.clone(), ImageSize::Original).expanded(&model);
    let now = Instant::now();
    let mut preview = Preview::opened(
        7,
        None,
        config.id,
        instance,
        Content::Local,
        Picture::Comparison(Box::new(FullComparison {
            model,
            state,
            invalidate: Rc::new(|| {}),
        })),
        now,
    );
    test_support::wait::wait_until(
        "both comparison images to load",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            preview.refresh(&core);
            shown_images(&preview, now) == 2
        },
    );
    (directory, core, preview, assets, now)
}

fn comparison_split(app: &aqua::UiApp) -> f64 {
    app.tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.role == aqua_core::Role::Slider)
        .expect("comparison slider")
        .numeric_range
        .expect("slider range")
        .value
        .round()
}

fn image_bounds(app: &mut aqua::UiApp) -> Vec<aqua_core::Rect> {
    app.tree_mut()
        .emit_scene()
        .iter()
        .filter_map(|(_, item)| {
            if let aqua_core::DisplayItem::Image { bounds, .. } = item {
                Some(*bounds)
            } else {
                None
            }
        })
        .collect()
}

fn pointer(x: f32, buttons: u8) -> aqua_core::PointerEvent {
    aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position: aqua_core::Point::new(x, 300.0),
        buttons,
    }
}

#[test]
fn zoomed_comparison_pans_both_images_while_the_divider_stays_draggable() {
    use aqua_core::{Point, ScrollDelta};
    use std::cell::RefCell;
    let (_directory, core, mut preview, _assets, now) = comparison_fixture();
    let viewport = Size::new(800.0, 600.0);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let render = |preview: &Preview| {
        let sink = Rc::clone(&actions);
        preview.view(
            &ArtisanTheme::resolved(),
            viewport,
            now,
            true,
            Rc::new(move |generation, action| {
                sink.borrow_mut().push((generation, action));
            }),
        )
    };
    let mut app = aqua::UiApp::new(aqua_text::SharedFonts::new(), aqua_text::SharedRuns::new());
    app.mount(|_| render(&preview)).unwrap();
    app.set_viewport(viewport.w, viewport.h, 1.0);
    app.build_frame().unwrap();
    let gestures = RefCell::new(Vec::new());
    let input = |app: &mut aqua::UiApp, preview: &mut Preview, event| {
        app.handle_input(&event);
        for (generation, action) in actions.take() {
            gestures.borrow_mut().push(action);
            preview.dispatch(generation, action, &core, now, true);
        }
        app.refresh(vec![render(preview)]).unwrap();
        app.build_frame().unwrap();
    };
    let wheel = |y| InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(300.0, 300.0),
        delta: ScrollDelta::Pixels { x: 0.0, y },
    };
    let drag = |app: &mut aqua::UiApp, preview: &mut Preview, from: f32, to: f32| {
        input(
            app,
            preview,
            InputEvent::PointerDown(pointer(from, 1), PointerButton::Primary),
        );
        for fraction in [0.25, 0.5, 1.0] {
            let x = (to - from).mul_add(fraction, from);
            input(app, preview, InputEvent::PointerMove(pointer(x, 1)));
        }
        input(
            app,
            preview,
            InputEvent::PointerUp(pointer(to, 0), PointerButton::Primary),
        );
    };
    input(&mut app, &mut preview, wheel(-64.0));
    let enlarged = image_bounds(&mut app);
    assert_eq!(enlarged.len(), 2);
    assert_eq!(enlarged[0], enlarged[1]);
    assert!(enlarged[0].w > viewport.w && preview.pan.x > 0.0);
    drag(&mut app, &mut preview, 600.0, 500.0);
    let shifted = image_bounds(&mut app);
    assert_eq!(shifted[0], shifted[1]);
    assert!(
        (shifted[0].x - enlarged[0].x + 100.0).abs() < 1.0,
        "pan from {enlarged:?} to {shifted:?} with {gestures:?}"
    );
    assert_eq!(comparison_split(&app), 50.0);
    input(
        &mut app,
        &mut preview,
        InputEvent::PointerMove(pointer(400.0, 0)),
    );
    assert_eq!(image_bounds(&mut app), shifted);
    drag(&mut app, &mut preview, 400.0, 200.0);
    assert_eq!(comparison_split(&app), 25.0);
    assert_eq!(image_bounds(&mut app), shifted);
    input(
        &mut app,
        &mut preview,
        InputEvent::PointerDown(pointer(600.0, 1), PointerButton::Primary),
    );
    input(
        &mut app,
        &mut preview,
        InputEvent::PointerCancel { contact: 0 },
    );
    input(
        &mut app,
        &mut preview,
        InputEvent::PointerMove(pointer(700.0, 1)),
    );
    assert_eq!(image_bounds(&mut app), shifted);
    input(&mut app, &mut preview, wheel(128.0));
    assert_eq!(preview.pan, Point::new(0.0, 0.0));
    assert_eq!(comparison_split(&app), 25.0);

    pinch_then_drag_divider(&mut app, &mut preview, input);
    assert!(image_bounds(&mut app)[0].w > viewport.w);
    assert_eq!(comparison_split(&app), 50.0);
}

fn pinch_then_drag_divider(
    app: &mut aqua::UiApp,
    preview: &mut Preview,
    input: impl Fn(&mut aqua::UiApp, &mut Preview, InputEvent),
) {
    let mut contacts = aqua::touch::TouchGestures::default();
    let finger = |contact, x, buttons| aqua_core::PointerEvent {
        contact,
        kind: aqua_core::PointerKind::Touch,
        ..pointer(x, buttons)
    };
    let down = |id, x| InputEvent::PointerDown(finger(id, x, 1), PointerButton::Primary);
    let up = |id, x| InputEvent::PointerUp(finger(id, x, 0), PointerButton::Primary);
    let mut send = |event| {
        let inputs = contacts.input(&event, aqua::Instant::ZERO, |at| {
            crate::ui::touch::target(app, at, app.touch_target(at))
        });
        for event in inputs {
            input(app, preview, event);
        }
    };
    for event in [
        down(1, 300.0),
        down(2, 500.0),
        InputEvent::PointerMove(finger(2, 600.0, 1)),
        up(2, 600.0),
        up(1, 300.0),
        down(3, 200.0),
        InputEvent::PointerMove(finger(3, 400.0, 1)),
        up(3, 400.0),
    ] {
        send(event);
    }
}
