use aqua::Instant;
use aqua_core::{InputEvent, Point, ScrollDelta};
use aqua_text::{SharedFonts, SharedRuns};
use editor_aqua::conversation::scroll::{
    SmoothScroll, Step, apply_step, enter_tail, following_tail, pause_tail,
};
use editor_aqua::shell::wheel::{Surface, WheelGlides};
use std::time::Duration;
use test_support::editor::ui::twenty_row_transcript as transcript;

fn offset(app: &aqua::UiApp) -> f32 {
    let root = app.tree().root().unwrap();
    app.tree().scroll_offset(root).unwrap().y
}

fn notch(lines: f32) -> InputEvent {
    InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(50.0, 50.0),
        delta: ScrollDelta::Lines { x: 0.0, y: lines },
    }
}

fn glide_to_rest(app: &mut aqua::UiApp, glides: &mut WheelGlides, start: Instant) {
    let mut now = start;
    for _ in 0..60 {
        now += Duration::from_millis(16);
        let advance = glides.advance(app, now);
        app.build_frame().unwrap();
        if !advance.active {
            return;
        }
    }
    panic!("the wheel glide never settled");
}

#[test]
fn a_wheel_notch_up_from_the_tail_leaves_the_transcript_where_the_glide_ends() {
    let mut app = transcript();
    let mut glides = WheelGlides::default();
    let start = Instant::ZERO;
    assert!(enter_tail(&mut app));
    app.build_frame().unwrap();
    assert!(following_tail(&app));
    test_support::assert_near!(offset(&app), 300.0);

    assert!(pause_tail(&mut app));
    assert_eq!(
        glides.offer(&app, &notch(-3.0), start),
        Some(Surface::Transcript)
    );
    glide_to_rest(&mut app, &mut glides, start);

    let rested = offset(&app);
    assert!(
        rested < 300.0 - 40.0,
        "the notch moved the transcript up, got {rested}"
    );
    assert!(!following_tail(&app));
    assert!(!glides.active());
}

#[test]
fn frames_after_the_glide_never_snap_the_transcript_back_to_the_tail() {
    let mut app = transcript();
    let mut glides = WheelGlides::default();
    let start = Instant::ZERO;
    let mut smooth = SmoothScroll::default();
    assert!(enter_tail(&mut app));
    app.build_frame().unwrap();
    assert!(pause_tail(&mut app));
    glides.offer(&app, &notch(-3.0), start);
    glide_to_rest(&mut app, &mut glides, start);
    let rested = offset(&app);

    for _ in 0..30 {
        let step = smooth.step(
            false,
            false,
            false,
            false,
            following_tail(&app),
            -rested,
            300.0,
            start,
        );
        assert_eq!(step, Step::Idle);
        apply_step(&mut app, step, 0.0);
        app.build_frame().unwrap();
        test_support::assert_near!(offset(&app), rested);
    }
}

#[test]
fn a_notch_down_from_a_scrolled_position_moves_toward_the_tail_without_reentering_it() {
    let mut app = transcript();
    let mut glides = WheelGlides::default();
    let start = Instant::ZERO;
    assert!(apply_step(
        &mut app,
        Step::Scroll {
            offset: -100.0,
            continue_animation: false
        },
        0.0
    ));
    app.build_frame().unwrap();
    test_support::assert_near!(offset(&app), 100.0);

    assert_eq!(
        glides.offer(&app, &notch(1.0), start),
        Some(Surface::Transcript)
    );
    glide_to_rest(&mut app, &mut glides, start);

    let rested = offset(&app);
    assert!(rested > 100.0 && rested < 300.0, "got {rested}");
    assert!(!following_tail(&app));
}

#[test]
fn a_precise_scroll_tracks_the_gesture_and_stops_with_it() {
    let mut app = transcript();
    let mut glides = WheelGlides::default();
    let start = Instant::ZERO;
    assert!(enter_tail(&mut app));
    app.build_frame().unwrap();
    pause_tail(&mut app);
    let initial = offset(&app);
    let mut now = start;
    for _ in 0..16 {
        let previous = offset(&app);
        let precise = InputEvent::Scroll {
            source: aqua_core::ScrollSource::Wheel,
            phase: aqua_core::ScrollPhase::NotReported,
            at: Point::new(50.0, 50.0),
            delta: ScrollDelta::Pixels { x: 0.0, y: -7.5 },
        };
        glides.offer(&app, &precise, now);
        glides.advance(&mut app, now);
        app.build_frame().unwrap();
        assert!(offset(&app) < previous, "the gesture stalled");
        now += Duration::from_millis(8);
    }
    let target = initial - 120.0;
    let behind = offset(&app) - target;
    assert!(
        behind > 0.0 && behind < 15.0,
        "the glide trailed the gesture by {behind} pixels"
    );
    glides.advance(&mut app, now + Duration::from_millis(50));
    app.build_frame().unwrap();
    test_support::assert_near!(offset(&app), target);
    assert!(!glides.active());
}

#[test]
fn a_horizontal_gesture_still_cancels_the_glide() {
    let mut app = transcript();
    let mut glides = WheelGlides::default();
    let start = Instant::ZERO;
    assert!(enter_tail(&mut app));
    app.build_frame().unwrap();
    pause_tail(&mut app);
    glides.offer(&app, &notch(-3.0), start);
    assert!(glides.active());
    let sideways = InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(50.0, 50.0),
        delta: ScrollDelta::Pixels { x: 12.0, y: -7.5 },
    };
    assert_eq!(glides.offer(&app, &sideways, start), None);
    assert!(!glides.active());
}

fn model_list(scroll: f32) -> aqua_ui::element::Element {
    let mut rows = aqua_ui::element::Container::column().gap(3.0);
    for _ in 0..30 {
        rows = rows.child(
            aqua_ui::element::Container::new()
                .style(
                    aqua_ui::style::Style::new()
                        .height(aqua_ui::style::px(36.0))
                        .flex_shrink(0.0),
                )
                .build(),
        );
    }
    aqua_ui::element::Scroll::new()
        .height(192.0)
        .width(200.0)
        .offset(Point::new(0.0, scroll))
        .style(aqua_ui::style::Style::new().column())
        .child(rows.build())
        .build()
        .with_key(editor_aqua::shell::wheel::MODEL_MENU)
}

#[test]
fn a_fast_wheel_run_keeps_up_with_the_notches_in_a_menu() {
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(200.0, 192.0, 1.0);
    app.mount(|_| model_list(0.0)).unwrap();
    app.build_frame().unwrap();
    let mut glides = WheelGlides::default();
    let mut now = Instant::ZERO;
    for _ in 0..8 {
        glides.offer(&app, &notch(1.0), now);
        glides.advance(&mut app, now);
        app.build_frame().unwrap();
        now += Duration::from_millis(16);
    }
    let released = offset(&app);
    glide_to_rest(&mut app, &mut glides, now);
    let rested = offset(&app);
    assert!(
        released >= rested * 0.75 && released < rested,
        "more than two notches left to scroll at release: {released} of {rested}"
    );
}

#[test]
fn a_model_list_keeps_its_wheel_position_when_the_menu_rebuilds() {
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(200.0, 192.0, 1.0);
    app.mount(|_| model_list(0.0)).unwrap();
    app.build_frame().unwrap();
    let mut glides = WheelGlides::default();
    let start = Instant::ZERO;

    assert_eq!(glides.offer(&app, &notch(3.0), start), Some(Surface::Model));
    glide_to_rest(&mut app, &mut glides, start);

    let rested =
        editor_aqua::shell::wheel::kept_offset(&app, editor_aqua::shell::wheel::MODEL_MENU).y;
    assert!(rested > 40.0, "the notch moved the list, got {rested}");

    app.refresh_subtree(editor_aqua::shell::wheel::MODEL_MENU, model_list(rested))
        .unwrap();
    app.build_frame().unwrap();
    let kept =
        editor_aqua::shell::wheel::kept_offset(&app, editor_aqua::shell::wheel::MODEL_MENU).y;
    test_support::assert_near!(kept, rested);
}

#[test]
fn repainting_a_keyed_loader_advances_it_without_touching_its_ancestors() {
    use aqua_ui::element::{Canvas, Container};
    use std::{cell::Cell, rc::Rc};
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    let paints = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&paints);
    app.mount(move |_| {
        Container::new()
            .width(200.0)
            .height(200.0)
            .child(
                Container::new()
                    .child(
                        Canvas::new()
                            .width(50.0)
                            .height(50.0)
                            .on_paint(move |_| {
                                counted.set(counted.get() + 1);
                                Vec::new()
                            })
                            .build()
                            .with_key("loader"),
                    )
                    .build(),
            )
            .build()
            .with_key("page")
    })
    .unwrap();
    app.set_viewport(200.0, 200.0, 1.0);
    app.build_frame().unwrap();
    app.tree_mut().emit_scene();
    let before = paints.get();
    let since = app.tree().content_version();
    let layout = app.tree().layout_version();
    assert!(editor_aqua::shell::wheel::repaint(&mut app, "loader"));
    app.build_frame().unwrap();
    app.tree_mut().emit_scene();
    let loader = editor_aqua::shell::wheel::keyed_node(&app, "loader").unwrap();
    assert_eq!(app.tree().changed_paint(since), vec![loader]);
    assert_eq!(app.tree().layout_version(), layout);
    assert!(paints.get() > before, "the loader paints its next frame");
    assert!(!editor_aqua::shell::wheel::repaint(&mut app, "missing"));
}

#[test]
fn scrolling_a_select_tracks_the_option_under_a_stationary_pointer() {
    scroll_past_pointer(editor_ui::select::SCROLLER);
}

#[test]
fn a_stationary_pointer_tracks_the_new_project_for_the_sidebar_hint_after_scrolling() {
    scroll_past_pointer("daemon-projects");
}

fn scroll_past_pointer(scroller: &'static str) {
    use aqua_core::{PointerEvent, PointerKind};
    use aqua_ui::element::{Container, Scroll};
    use editor_ui::kit::{Row, RowItem, Surface as Material};
    use editor_ui::theme::ArtisanTheme;
    use std::cell::Cell;
    use std::rc::Rc;

    let theme = ArtisanTheme::resolved();
    let hovered = Rc::new(Cell::new(None));
    let mut rows = Container::column();
    for index in 0..20 {
        let current = Rc::clone(&hovered);
        rows = rows.child(
            RowItem::new(
                index.to_string(),
                theme,
                Row::MenuItem,
                Material::Menu,
                format!("Language {index}"),
            )
            .on_hover(move |inside| current.set(inside.then_some(index)))
            .build(),
        );
    }
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(240.0, 200.0, 1.0);
    app.mount(|_| {
        Scroll::new()
            .layout("column")
            .width(240.0)
            .height(200.0)
            .child(rows.build())
            .build()
            .with_key(scroller)
    })
    .unwrap();
    app.build_frame().unwrap();
    let mut glides = WheelGlides::default();
    let at = Point::new(50.0, 50.0);
    let pointer = InputEvent::PointerMove(PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: at,
        buttons: 0,
    });
    glides.offer(&app, &pointer, Instant::ZERO);
    app.handle_input(&pointer);
    let first = hovered.get().unwrap();
    glides.offer(&app, &notch(1.0), Instant::ZERO);
    for frame in 1..=40 {
        let now = Instant::ZERO + Duration::from_millis(frame * 16);
        glides.advance(&mut app, now);
        app.build_frame().unwrap();
        let row = hovered.get().expect("a row stays lit throughout the glide");
        let node = editor_aqua::shell::wheel::keyed_node(&app, &row.to_string()).unwrap();
        assert!(
            app.tree().visual_rect(node).unwrap().contains(at),
            "row {row} missed the cursor on frame {frame}"
        );
    }
    assert!(hovered.get().unwrap() >= first + 2);
    let reverse = Instant::ZERO + Duration::from_secs(1);
    glides.offer(&app, &notch(-1.0), reverse);
    glide_to_rest(&mut app, &mut glides, reverse);
    assert_eq!(hovered.get(), Some(first));
}

#[test]
fn wheel_zoom_keeps_the_surrounding_transcript_still() {
    use aqua_ui::element::{Container, Scroll};
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(200.0, 200.0, 1.0);
    app.mount(|_| {
        let diagram = Container::new()
            .height(100.0)
            .width(200.0)
            .build()
            .debug_selector(editor_aqua::ui::preferences::WHEEL_ZOOM);
        Scroll::new()
            .height(200.0)
            .width(200.0)
            .child(
                Container::column()
                    .height(600.0)
                    .style(aqua_ui::style::Style::new().flex_shrink(0.0))
                    .child(diagram)
                    .build(),
            )
            .build()
            .with_key("conversation-transcript")
    })
    .unwrap();
    app.build_frame().unwrap();
    let mut glides = WheelGlides::default();
    assert_eq!(glides.offer(&app, &notch(1.0), Instant::ZERO), None);
    let outside = InputEvent::Scroll {
        source: aqua_core::ScrollSource::Wheel,
        phase: aqua_core::ScrollPhase::NotReported,
        at: Point::new(50.0, 150.0),
        delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
    };
    assert_eq!(
        glides.offer(&app, &outside, Instant::ZERO),
        Some(Surface::Transcript)
    );
}
