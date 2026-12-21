use super::*;
use aqua::images::ImageStatus;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use test_support::wait::{LIVENESS, wait_until};

const INLINE: ImageSize = ImageSize::Fit(artisan_api::Edge::fit(512));

fn request_all(state: &ImageState) {
    for interaction in &state.interactions {
        interaction.demand.request();
    }
}

#[test]
fn retry_refetches_the_failed_file_and_releases_the_cached_image() {
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let bytes: Arc<[u8]> = encoded.into_inner().into();
    let exists = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&exists);
    let fetcher = MediaFetcher::new("test", move |_| {
        let result = if flag.load(Ordering::SeqCst) {
            Ok(Arc::clone(&bytes))
        } else {
            Err(MediaLoadError::Fetch(
                crate::ui::media::source::MediaFailure::Missing,
            ))
        };
        Box::pin(async move { result })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(std::iter::once((
        "image.png".to_owned().into(),
        String::new(),
    )));
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let mut state = ImageState::new(&block, fetcher.clone(), loader.clone(), INLINE);
    request_all(&state);
    wait_until("the missing image to fail", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        matches!(state.loaded[0], Loaded::Failed(_))
    });
    exists.store(true, Ordering::SeqCst);
    assert!(state.retry(0));
    wait_until("the retried image to load", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        matches!(state.loaded[0], Loaded::Ready(..))
    });
    assert!(!state.retry(0));
    drop(state);
    fetcher.retain_resources(&[]);
    assert_eq!(assets.stats().images, 0);
}

#[test]
fn a_new_item_revision_fetches_fresh_image_pixels() {
    use std::sync::atomic::AtomicUsize;
    let mut first = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut first, image::ImageFormat::Png)
        .unwrap();
    let mut second = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(3, 1)
        .write_to(&mut second, image::ImageFormat::Png)
        .unwrap();
    let frames: [Arc<[u8]>; 2] = [first.into_inner().into(), second.into_inner().into()];
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let fetcher = MediaFetcher::new("test", move |_| {
        let index = count.fetch_add(1, Ordering::SeqCst).min(1);
        let bytes = Arc::clone(&frames[index]);
        Box::pin(async move { Ok(bytes) })
    });
    let block = ImageBlock::linked(std::iter::once((
        "image.png".to_owned().into(),
        String::new(),
    )));
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::default();
    let mut first = ImageState::new(
        &block,
        fetcher.clone().owned_by(&[42], 1),
        loader.clone(),
        INLINE,
    );
    request_all(&first);
    wait_until("the first revision's pixels", LIVENESS, || {
        loader.drain(&assets);
        first.refresh();
        matches!(&first.loaded[0], Loaded::Ready(image, _) if matches!(image.handle.status(), ImageStatus::Ready { width: 2, .. }))
    });
    let mut second = ImageState::new(&block, fetcher.owned_by(&[42], 2), loader.clone(), INLINE);
    request_all(&second);
    wait_until("the second revision's pixels", LIVENESS, || {
        loader.drain(&assets);
        second.refresh();
        matches!(&second.loaded[0], Loaded::Ready(image, _) if matches!(image.handle.status(), ImageStatus::Ready { width: 3, .. }))
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn a_failed_image_offers_a_keyboard_reachable_retry_button() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Role};
    use aqua_text::{SharedFonts, SharedRuns};
    use std::cell::RefCell;
    let fetcher = MediaFetcher::new("test", |_| {
        Box::pin(async {
            Err(MediaLoadError::Fetch(
                crate::ui::media::source::MediaFailure::ForgeUnreachable(Arc::new(
                    std::io::Error::other("Forge did not answer"),
                )),
            ))
        })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(std::iter::once((
        "chart.png".to_owned().into(),
        "Chart".into(),
    )));
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let mut state = ImageState::new(&block, fetcher, loader.clone(), INLINE);
    request_all(&state);
    wait_until("the fetch to fail", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        matches!(state.loaded[0], Loaded::Failed(_))
    });
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let emit: Rc<dyn Fn(Action)> = Rc::new(move |action| sink.borrow_mut().push(action));
    let view = state
        .view(&block, &ArtisanTheme::resolved(), "gallery", 400.0, &emit)
        .unwrap();
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).unwrap();
    app.set_viewport(500.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let semantics = app.tree().emit_semantics();
    assert!(
        !semantics
            .iter()
            .any(|node| node.label.contains("chart.png"))
    );
    assert!(
        semantics
            .iter()
            .any(|node| node.role == Role::Button && node.label == "Try again")
    );
    assert!(app.focus_key("gallery-retry-0"));
    let enter = KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    assert!(matches!(actions.borrow().as_slice(), [Action::Retry(0)]));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one gallery session walks open, redraw, keyboard and copy actions in order"
)]
fn gallery_opens_across_redraws_and_offers_accessible_copy_actions() {
    use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::tree::{ActionEvent, ActionKind};
    use std::cell::RefCell;
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let bytes: Arc<[u8]> = encoded.into_inner().into();
    let fetcher = MediaFetcher::new("test", move |_| {
        let bytes = Arc::clone(&bytes);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(std::iter::once((
        "chart.png".to_owned().into(),
        "Chart".into(),
    )));
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let mut state = ImageState::new(&block, fetcher, loader.clone(), INLINE);
    request_all(&state);
    wait_until("the image to load", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        matches!(state.loaded[0], Loaded::Ready(..))
    });
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let emit: Rc<dyn Fn(Action)> = Rc::new(move |action| sink.borrow_mut().push(action));
    let view = state
        .view(&block, &ArtisanTheme::resolved(), "gallery", 400.0, &emit)
        .unwrap();
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).unwrap();
    app.set_viewport(500.0, 400.0, 1.0);
    app.build_frame().unwrap();
    assert!(app.focus_key("gallery-image-0"));
    let copies = |actions: &RefCell<Vec<Action>>| {
        actions
            .borrow()
            .iter()
            .filter(|action| matches!(action, Action::CopyPath { index: 0, .. }))
            .count()
    };
    for (key, modifiers) in [
        (Key::Named(NamedKey::Function(10)), Modifiers::SHIFT),
        (Key::Named(NamedKey::ContextMenu), Modifiers::default()),
        (Key::Named(NamedKey::Function(10)), Modifiers::default()),
    ] {
        let event = KeyEvent {
            key,
            modifiers,
            repeat: false,
        };
        app.handle_input(&InputEvent::KeyDown(event));
        app.handle_input(&InputEvent::KeyUp(event));
    }
    assert_eq!(copies(&actions), 2);
    let frame = app
        .tree()
        .emit_semantics()
        .into_iter()
        .find(|node| node.label == "Chart. Open image preview")
        .unwrap();
    app.tree().fire_action(ActionEvent {
        source: None,
        node: frame.node,
        kind: ActionKind::AccessibilityRequest,
        text: None,
        focused: None,
        request: Some(AccessibilityRequest::ShowContextMenu),
    });
    assert_eq!(copies(&actions), 3);
    assert_eq!(actions.borrow().len(), 3);
    actions.borrow_mut().clear();
    let pointer = |buttons| aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: aqua_core::PointerKind::Mouse,
        position: aqua_core::Point::new(100.0, 70.0),
        buttons,
    };
    app.handle_input(&InputEvent::PointerMove(pointer(0)));
    app.handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
    app.refresh(vec![
        state
            .view(&block, &ArtisanTheme::resolved(), "gallery", 400.0, &emit)
            .unwrap(),
    ])
    .unwrap();
    app.build_frame().unwrap();
    app.handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
    assert!(matches!(
        actions.borrow().as_slice(),
        [Action::Open { index: 0, .. }]
    ));
    actions.borrow_mut().clear();
    app.handle_input(&InputEvent::PointerDown(pointer(1), PointerButton::Primary));
    app.handle_input(&InputEvent::PointerMove(aqua_core::PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        position: aqua_core::Point::new(470.0, 350.0),
        ..pointer(1)
    }));
    app.handle_input(&InputEvent::PointerMove(pointer(1)));
    app.handle_input(&InputEvent::PointerUp(pointer(0), PointerButton::Primary));
    assert!(actions.borrow().is_empty());
}

#[test]
fn evicted_gallery_images_stay_ready_without_refetching() {
    use std::sync::atomic::AtomicUsize;

    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let bytes: Arc<[u8]> = encoded.into_inner().into();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let fetcher = MediaFetcher::new("test", move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        let bytes = Arc::clone(&bytes);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(
        (0..12).map(|index| (format!("variant-{index:02}.png").into(), String::new())),
    );
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let mut state = ImageState::new(&block, fetcher.clone(), loader.clone(), INLINE);
    request_all(&state);
    wait_until("all 12 gallery images to load", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        state
            .loaded
            .iter()
            .all(|slot| matches!(slot, Loaded::Ready(..)))
    });
    let fetched_before_refresh = calls.load(Ordering::SeqCst);
    for (index, source) in state.sources.iter().take(4).enumerate() {
        let key = cache_key(&fetcher, source, &format!("image-{index}"), INLINE);
        fetcher.resources().forget::<ImageLoader>(&key);
    }
    assert!(!state.refresh());
    assert!(
        state
            .loaded
            .iter()
            .all(|slot| matches!(slot, Loaded::Ready(..)))
    );
    assert_eq!(calls.load(Ordering::SeqCst), fetched_before_refresh);
}

#[test]
fn mixed_gallery_preserves_aspects_and_source_order_across_width_changes() {
    let aspects = [0.75, 1.5, 2.5, 1.5, 1.25];
    for width in [130.0, 360.0, 680.0, 970.0] {
        let rows = layout::rows(&aspects, width, 8.0);
        let mut fitted = Vec::new();
        for row in rows {
            let mut extent = 0.0;
            for (index, tile) in row.widths.into_iter().enumerate() {
                if index > 0 {
                    extent += 8.0;
                }
                extent += tile;
                fitted.push(tile / row.height);
            }
            assert!(extent <= width + 0.01);
        }
        assert_eq!(fitted.len(), aspects.len());
        for (original, displayed) in aspects.iter().zip(fitted) {
            assert!((original - displayed).abs() < 0.001);
        }
    }
    let portrait = layout::rows(&[0.5], 720.0, 8.0);
    assert!(portrait[0].height < 720.0);
    assert!((portrait[0].widths[0].mul_add(2.0, -portrait[0].height)).abs() < 0.01);
}

#[test]
fn png_and_webp_transparency_survives_the_gallery_cache() {
    let wide = aqua_media::decode::Detail::STANDARD.long_side() + 1;
    let rgba = |width, alpha| {
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            width,
            3,
            image::Rgba([3, 30, 90, alpha]),
        ))
    };
    let mut images = Vec::new();
    let mut expected = Vec::new();
    for format in [image::ImageFormat::Png, image::ImageFormat::WebP] {
        for (picture, surface) in [
            (image::DynamicImage::new_rgb8(4, 3), ImageSurface::Opaque),
            (rgba(4, 0), ImageSurface::Unframed),
            (rgba(4, 255), ImageSurface::Opaque),
            (rgba(wide, 255), ImageSurface::Opaque),
            (rgba(wide, 128), ImageSurface::Unframed),
        ] {
            let mut encoded = std::io::Cursor::new(Vec::new());
            picture.write_to(&mut encoded, format).unwrap();
            images.push(Arc::<[u8]>::from(encoded.into_inner()));
            expected.push(surface);
        }
    }
    let block = ImageBlock::linked(
        (0..images.len()).map(|index| (MediaSource::from(index.to_string()), String::new())),
    );
    let fetcher = MediaFetcher::new("test", move |request| {
        let bytes = Arc::clone(&images[request.path.parse::<usize>().unwrap()]);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::default();
    for _ in 0..2 {
        let mut state = ImageState::new(&block, fetcher.clone(), loader.clone(), INLINE);
        request_all(&state);
        wait_until("the gallery to decode", LIVENESS, || {
            loader.drain(&assets);
            state.refresh();
            state
                .loaded
                .iter()
                .all(|image| matches!(image, Loaded::Ready(..)))
        });
        let surfaces = state
            .loaded
            .iter()
            .map(|image| match image {
                Loaded::Ready(image, _) => image.surface,
                Loaded::Loading(_) | Loaded::Failed(_) => unreachable!("the gallery has settled"),
            })
            .collect::<Vec<_>>();
        assert_eq!(surfaces, expected);
    }
}

#[test]
fn a_valid_image_rejected_by_the_asset_limit_can_be_retried_after_release() {
    use aqua::images::{DecodedImage, ImageAssetBudget, ImageAssetError, ImageAssets};

    let assets = ImageAssets::new(ImageAssetBudget {
        images: 1,
        ..ImageAssetBudget::editor()
    });
    let occupied = assets
        .insert(DecodedImage::from_rgba(1, 1, vec![255; 4]).unwrap())
        .unwrap();
    let loader = Images::new();
    let fetcher = MediaFetcher::new("test", |_| {
        Box::pin(async { Ok(test_support::editor::forge::png(24).into()) })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(std::iter::once((
        "image.png".to_owned().into(),
        String::new(),
    )));
    let mut state = ImageState::new(&block, fetcher, loader.clone(), INLINE);
    request_all(&state);
    wait_until(
        "the full image store to reject the preview",
        LIVENESS,
        || {
            loader.drain(&assets);
            state.refresh();
            matches!(state.loaded[0], Loaded::Failed(_))
        },
    );
    assert!(matches!(
        state.loaded[0],
        Loaded::Failed(ImageError::Asset(ImageAssetError::OverBudget))
    ));
    drop(occupied);
    assert!(state.retry(0));
    wait_until("the same image to load after release", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        matches!(state.loaded[0], Loaded::Ready(..))
    });
}

#[test]
fn gallery_releases_pixels_offscreen_without_changing_the_row_height() {
    use aqua_text::{SharedFonts, SharedRuns};

    let assets = aqua::ImageAssets::default();
    let loader = Images::new();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    let fetcher = MediaFetcher::new("test", move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(test_support::editor::forge::png(24).into()) })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(std::iter::once((
        "image.png".to_owned().into(),
        String::new(),
    )));
    let mut state = ImageState::new(&block, fetcher, loader.clone(), INLINE);
    let emit: Rc<dyn Fn(Action)> = Rc::new(|_| {});
    let frame = |state: &ImageState, top| {
        let view = state
            .view(&block, &ArtisanTheme::resolved(), "gallery", 320.0, &emit)
            .unwrap();
        Container::new()
            .width(320.0)
            .height(320.0)
            .clip(true)
            .child(view.style(Style::new().absolute_at(Some(0.0), Some(top), None, None)))
            .build()
    };
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| frame(&state, 0.0)).unwrap();
    app.set_viewport(320.0, 320.0, 1.0);
    for expected in 1..=2 {
        app.refresh(vec![frame(&state, 0.0)]).unwrap();
        app.build_frame().unwrap();
        wait_until("gallery to reload its square image", LIVENESS, || {
            loader.drain(&assets);
            state.refresh();
            matches!(state.loaded[0], Loaded::Ready(..))
        });
        for top in [-340.0, 0.0, 340.0, 0.0] {
            app.refresh(vec![frame(&state, top)]).unwrap();
            app.build_frame().unwrap();
            assert!(!state.refresh());
            assert!(matches!(state.loaded[0], Loaded::Ready(..)));
        }
        assert_eq!(calls.load(Ordering::SeqCst), expected);
        let aspect = image_aspect(&state.loaded[0]);
        app.refresh(vec![frame(&state, -600.0)]).unwrap();
        app.build_frame().unwrap();
        assert!(state.refresh());
        app.refresh(vec![frame(&state, -600.0)]).unwrap();
        app.build_frame().unwrap();
        assert_eq!(assets.stats().images, 0);
        assert!((aspect - image_aspect(&state.loaded[0])).abs() < f32::EPSILON);
    }
}

#[test]
fn holding_a_finger_on_an_image_offers_its_menu_without_opening_the_preview() {
    use aqua::touch::TouchGestures;
    use aqua_core::{InputEvent, PointerEvent, PointerKind};
    use aqua_text::{SharedFonts, SharedRuns};
    use std::cell::RefCell;
    use std::time::Duration;
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let bytes: Arc<[u8]> = encoded.into_inner().into();
    let fetcher = MediaFetcher::new("test", move |_| {
        let bytes = Arc::clone(&bytes);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let block = ImageBlock::linked(std::iter::once((
        "chart.png".to_owned().into(),
        "Chart".into(),
    )));
    let loader = Images::new();
    let assets = aqua::images::ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let mut state = ImageState::new(&block, fetcher, loader.clone(), INLINE);
    request_all(&state);
    wait_until("the image to load", LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        matches!(state.loaded[0], Loaded::Ready(..))
    });
    let actions = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&actions);
    let emit: Rc<dyn Fn(Action)> = Rc::new(move |action| sink.borrow_mut().push(action));
    let view = state
        .view(&block, &ArtisanTheme::resolved(), "gallery", 400.0, &emit)
        .unwrap();
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).unwrap();
    app.set_viewport(500.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let at = aqua_core::Point::new(100.0, 70.0);
    let finger = |buttons| PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 7,
        kind: PointerKind::Touch,
        position: at,
        buttons,
    };
    let after = |millis| aqua::Instant::ZERO + Duration::from_millis(millis);
    let target = app.touch_target(at);
    let mut gestures = TouchGestures::default();
    let mut recognized = gestures.input(
        &InputEvent::PointerDown(finger(1), PointerButton::Primary),
        after(0),
        |_| target,
    );
    recognized.extend(gestures.advance(after(150)));
    recognized.extend(gestures.advance(after(600)));
    recognized.extend(gestures.input(
        &InputEvent::PointerUp(finger(0), PointerButton::Primary),
        after(700),
        |_| target,
    ));
    for event in &recognized {
        app.handle_input(event);
    }
    assert!(
        matches!(
            actions.borrow().as_slice(),
            [Action::CopyPath { index: 0, position }] if *position == at
        ),
        "a held finger asks for the image menu where it rests and nothing else"
    );
}
