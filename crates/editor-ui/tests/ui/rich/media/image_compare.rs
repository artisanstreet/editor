use super::*;
use crate::ui::media::source::{MediaFailure, MediaLoadError};
use aqua::images::ImageAssets;
use std::sync::Arc;

const SHOWN: ImageSize = ImageSize::Fit(artisan_api::Edge::fit(768));

fn fetcher() -> MediaFetcher {
    MediaFetcher::new("test", |_| {
        Box::pin(async { Err(MediaLoadError::Fetch(MediaFailure::Missing)) })
    })
    .owned_by(&[1], 1)
}

fn model() -> ImageCompare {
    serde_json::from_str(r#"{"before":{"src":""},"after":{"src":""}}"#).unwrap()
}

fn mount_compare(
    state: &CompareState,
    model: &ImageCompare,
    actions: &Rc<std::cell::RefCell<Vec<Action>>>,
) -> aqua::UiApp {
    use aqua_text::{SharedFonts, SharedRuns};
    let sink = Rc::clone(actions);
    let view = state
        .view(
            model,
            &crate::ui::theme::ArtisanTheme::resolved(),
            "compare",
            800.0,
            Rc::new(move |action| sink.borrow_mut().push(action)),
        )
        .unwrap();
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| view).unwrap();
    app.set_viewport(900.0, 700.0, 1.0);
    app.build_frame().unwrap();
    app
}

#[test]
fn dragging_near_the_divider_preserves_the_pointer_offset_at_any_height() {
    let mut state = CompareState::new(&model(), fetcher(), Images::new(), SHOWN);
    let bounds = Size::new(600.0, 400.0);
    let motion = |x, y| Action::Move {
        at: Point::new(x, y),
        bounds,
    };
    assert!(state.dispatch(Action::Hover(true)));
    assert!(!state.dispatch(Action::Press(Point::new(303.0, 17.0))));
    assert!(!state.dispatch(motion(305.0, 18.0)));
    assert!((state.position.get() - 0.5).abs() < f32::EPSILON);
    assert!(!state.dispatch(motion(303.0, 297.0)));
    assert!(state.dispatch(motion(453.0, 297.0)));
    assert!((state.position.get() - 0.75).abs() < f32::EPSILON);
    assert!(!state.dispatch(Action::Hover(false)));
    assert!(state.highlighted());
    assert!(state.dispatch(motion(-10.0, 500.0)));
    assert!((state.position.get() - 0.0).abs() < f32::EPSILON);
    assert!(state.dispatch(Action::Release));
    assert!(!state.highlighted());
    assert!(!state.dispatch(motion(300.0, 200.0)));
    assert!(state.dispatch(Action::Key {
        key: Key::Named(NamedKey::Right),
        shift: false
    }));
    assert!(!state.dispatch(Action::Key {
        key: Key::Named(NamedKey::Up),
        shift: true
    }));
    assert!((state.position.get() - 0.05).abs() < f32::EPSILON);
}

#[test]
fn sizing_uses_hints_and_height_cap_when_images_are_unavailable() {
    let hint = super::super::super::SizeHint {
        width: Some(1200.0),
        height: Some(600.0),
    };
    let images = [ImageState::Loading(None), ImageState::Loading(None)];
    assert_eq!(frame_size(&images, hint), (2.0, 960.0));
    assert_eq!(
        frame_size(&images, super::super::super::SizeHint::default()),
        (16.0 / 9.0, 480.0 * 16.0 / 9.0)
    );
}

#[test]
fn data_images_use_asset_decoder_and_release_leases_on_scope_change() {
    use base64::Engine as _;
    use std::io::Cursor;

    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    let data = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(encoded.into_inner())
    );
    let value = serde_json::json!({"before": {"src": data}, "after": {"src": data}});
    let model: ImageCompare = serde_json::from_value(value).unwrap();
    let assets = ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let loader = Images::new();
    let fetcher = fetcher();
    let mut state = CompareState::new(&model, fetcher.clone(), loader.clone(), SHOWN);
    state.demand.request();
    test_support::wait::wait_until(
        "both images to decode",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            state.refresh();
            state.images.iter().all(|image| matches!(image, ImageState::Decoding(preview, _) if matches!(preview.handle.status(), ImageStatus::Ready { width: 2, height: 1 })))
        },
    );
    assert_eq!(frame_size(&state.images, model.hint), (2.0, 48.0));
    state.dispatch(Action::Press(Point::new(10.0, 10.0)));
    assert!(state.opens(Action::Release));
    state.dispatch(Action::Release);
    let mut full = state.expanded(&model);
    full.dispatch(Action::Press(Point::new(300.0, 150.0)));
    assert!(full.dispatch(Action::Move {
        at: Point::new(450.0, 75.0),
        bounds: Size::new(600.0, 300.0)
    }));
    assert!(!full.opens(Action::Release));
    full.dispatch(Action::Release);
    drop(full);
    assert!((state.position.get() - 0.75).abs() < f32::EPSILON);
    assert!(!state.reconcile(&model, fetcher.clone(), false));
    assert!(state.reconcile(&model, fetcher.clone(), true));
    drop(state);
    fetcher.retain_resources(&[]);
    assert_eq!(assets.stats().images, 0);
}

#[test]
fn a_failed_side_offers_retry_that_refetches_only_that_side() {
    use std::{cell::RefCell, sync::atomic::AtomicBool};
    let reachable = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&reachable);
    let fetcher = MediaFetcher::new("test", move |_| {
        let up = flag.load(Ordering::SeqCst);
        Box::pin(async move {
            if up {
                Err(MediaLoadError::Fetch(MediaFailure::Missing))
            } else {
                Err(MediaLoadError::Fetch(MediaFailure::ForgeUnreachable(
                    Arc::new(std::io::Error::other("Forge did not answer")),
                )))
            }
        })
    })
    .owned_by(&[1], 1);
    let model: ImageCompare = serde_json::from_str(
        r#"{"before":{"src":"before.png"},"after":{"src":"after.png"},"mode":"side-by-side"}"#,
    )
    .unwrap();
    let loader = Images::new();
    let assets = ImageAssets::default();
    let mut state = CompareState::new(&model, fetcher, loader.clone(), SHOWN);
    state.demand.request();
    test_support::wait::wait_until("both sides to fail", test_support::wait::LIVENESS, || {
        loader.drain(&assets);
        state.refresh();
        state.failure(Side::Before).is_some() && state.failure(Side::After).is_some()
    });
    let actions = Rc::new(RefCell::new(Vec::new()));
    let mut app = mount_compare(&state, &model, &actions);
    let said = test_support::editor::ui::painted_texts(&app);
    assert_eq!(
        said.iter()
            .filter(|text| *text == "Forge didn't answer")
            .count(),
        2
    );
    assert!(app.focus_key("compare-retry-after"));
    let enter = aqua_core::KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: aqua_core::Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    assert_eq!(actions.borrow().as_slice(), &[Action::Retry(Side::After)]);
    reachable.store(true, Ordering::SeqCst);
    assert!(state.dispatch(Action::Retry(Side::After)));
    test_support::wait::wait_until(
        "the retried side to settle",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            state.refresh();
            state.failure(Side::After)
                == Some(ImageError::Load(MediaLoadError::Fetch(
                    MediaFailure::Missing,
                )))
        },
    );
    assert_eq!(
        state.failure(Side::Before),
        Some(ImageError::Load(MediaLoadError::Fetch(
            MediaFailure::ForgeUnreachable(Arc::new(std::io::Error::other("Forge did not answer")))
        )))
    );
}

#[test]
fn legacy_comparisons_expose_a_single_keyboard_operable_slider() {
    use aqua_core::Role;
    use aqua_ui::tree::{AccessibilityRequest, ActionEvent, ActionKind};
    use std::cell::RefCell;
    let model: ImageCompare = serde_json::from_str(
        r#"{"before":{"src":"","label":"Old"},"after":{"src":"","label":"New"},"mode":"toggle"}"#,
    )
    .unwrap();
    let mut state = CompareState::new(&model, fetcher(), Images::new(), SHOWN);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let split_control = |app: &aqua::UiApp| {
        let mut sliders = app
            .tree()
            .emit_semantics()
            .into_iter()
            .filter(|node| node.role == Role::Slider);
        let slider = sliders.next().expect("the comparison exposes a slider");
        assert!(sliders.next().is_none(), "one control adjusts both images");
        assert_eq!(slider.label, "Split between Old and New");
        slider
    };
    let fire = |app: &aqua::UiApp, node, kind, request| {
        app.tree().fire_action(ActionEvent {
            source: None,
            node,
            kind,
            text: None,
            focused: None,
            request,
        });
    };
    let app = mount_compare(&state, &model, &actions);
    let slider = split_control(&app);
    assert!(slider.focusable);
    assert_eq!(
        slider
            .numeric_range
            .map(|range| (range.min, range.max, range.value)),
        Some((0.0, 100.0, 50.0))
    );
    for request in [
        AccessibilityRequest::SetValue(30.0),
        AccessibilityRequest::Increment,
    ] {
        fire(
            &app,
            slider.node,
            ActionKind::AccessibilityRequest,
            Some(request),
        );
    }
    let emitted = actions.borrow_mut().split_off(0);
    assert_eq!(
        emitted,
        vec![
            Action::Split(0.3),
            Action::Key {
                key: Key::Named(NamedKey::Right),
                shift: false
            }
        ]
    );
    for action in emitted {
        assert!(state.dispatch(action));
    }
    let mut app = mount_compare(&state, &model, &actions);
    let slider = split_control(&app);
    assert_eq!(
        slider.numeric_range.map(|range| range.value.round()),
        Some(35.0)
    );
    assert!(app.focus_key("compare-frame"));
    for (key, modifiers) in [
        (NamedKey::Left, aqua_core::Modifiers::default()),
        (NamedKey::Right, aqua_core::Modifiers::SHIFT),
    ] {
        let event = aqua_core::KeyEvent {
            key: Key::Named(key),
            modifiers,
            repeat: false,
        };
        app.handle_input(&InputEvent::KeyDown(event));
        app.handle_input(&InputEvent::KeyUp(event));
    }
    for action in actions.borrow_mut().drain(..) {
        state.dispatch(action);
    }
    let app = mount_compare(&state, &model, &actions);
    let slider = split_control(&app);
    assert_eq!(
        slider.numeric_range.map(|range| range.value.round()),
        Some(31.0)
    );
    fire(&app, slider.node, ActionKind::AccessibilityActivate, None);
    assert_eq!(
        *actions.borrow(),
        vec![Action::Key {
            key: Key::Named(NamedKey::Enter),
            shift: false
        }]
    );
}

#[test]
fn evicted_compare_images_stay_ready_without_refetching() {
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
    let model: ImageCompare = serde_json::from_str(
        r#"{"before":{"src":"before.png"},"after":{"src":"after.png"},"mode":"side-by-side"}"#,
    )
    .unwrap();
    let loader = Images::new();
    let assets = ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let mut state = CompareState::new(&model, fetcher.clone(), loader.clone(), SHOWN);
    state.demand.request();
    test_support::wait::wait_until(
        "both comparison images to load",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            state.refresh();
            state
                .images
                .iter()
                .all(|image| matches!(image, ImageState::Decoding(preview, _) if matches!(preview.handle.status(), ImageStatus::Ready { .. })))
        },
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for side in [Side::Before, Side::After] {
        let key = cache_key(
            &fetcher,
            state.source(side),
            CompareState::part(side),
            SHOWN,
        );
        fetcher.resources().forget::<ImageLoader>(&key);
    }
    assert!(!state.refresh());
    assert!(
        state
            .images
            .iter()
            .all(|image| matches!(image, ImageState::Decoding(preview, _) if matches!(preview.handle.status(), ImageStatus::Ready { .. })))
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn clipped_comparisons_leave_the_decoder_available_for_the_visible_pair() {
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::{element::Container, style::Style};

    let assets = ImageAssets::new(aqua::images::ImageAssetBudget {
        images: 2,
        ..aqua::images::ImageAssetBudget::editor()
    });
    let loader = Images::new();
    let pair = |shade| {
        serde_json::from_value::<ImageCompare>(serde_json::json!({
            "before": {"src": test_support::editor::forge::png_data_url(shade)},
            "after": {"src": test_support::editor::forge::png_data_url(shade + 1)}
        }))
        .unwrap()
    };
    let fetcher = fetcher();
    let models = (0..=254).step_by(2).map(pair).collect::<Vec<_>>();
    let mut states = models
        .iter()
        .map(|model| CompareState::new(model, fetcher.clone(), loader.clone(), SHOWN))
        .collect::<Vec<_>>();
    let render = |states: &[CompareState], current: usize| {
        let mut root = Container::new().width(320.0).height(180.0).clip(true);
        for (index, state) in states.iter().enumerate() {
            let top = if index == current { 0.0 } else { -320.0 };
            let frame = state
                .view(
                    &models[index],
                    &crate::ui::theme::ArtisanTheme::resolved(),
                    &format!("pair-{index}"),
                    320.0,
                    Rc::new(|_| {}),
                )
                .unwrap();
            root =
                root.child(frame.style(Style::new().absolute_at(Some(0.0), Some(top), None, None)));
        }
        root.build()
    };
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| render(&states, 0)).unwrap();
    app.set_viewport(320.0, 180.0, 1.0);
    for current in (0..states.len()).chain([0]) {
        app.refresh(vec![render(&states, current)]).unwrap();
        app.build_frame().unwrap();
        for state in &mut states {
            state.refresh();
        }
        app.refresh(vec![render(&states, current)]).unwrap();
        app.build_frame().unwrap();
        test_support::wait::wait_until(
            "visible comparison to reuse two image slots",
            test_support::wait::LIVENESS,
            || {
                loader.drain(&assets);
                states[current].refresh();
                states[current]
                    .images
                    .iter()
                    .all(|image| matches!(image, ImageState::Decoding(..)))
            },
        );
        assert_eq!(assets.stats().images, 2);
        for (index, state) in states.iter().enumerate() {
            if index != current {
                assert!(
                    state
                        .images
                        .iter()
                        .all(|image| matches!(image, ImageState::Loading(_)))
                );
            }
        }
        if current > 0 {
            assert_eq!(
                frame_size(&states[current - 1].images, models[current - 1].hint),
                (1.0, 48.0)
            );
        }
    }
}
