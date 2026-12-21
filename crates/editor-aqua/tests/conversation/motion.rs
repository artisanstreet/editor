use editor_aqua::conversation::compaction::{CompactionMotion, CompactionPhase};
use editor_aqua::conversation::scroll::{SmoothScroll, Step, wants_older};
use std::time::{Duration, Instant};
use test_support::editor::ui::twenty_row_transcript as transcript;

#[test]
fn scroll_easing_uses_elapsed_time_and_preserves_tail_following() {
    let now = aqua::Instant::ZERO;
    let mut scroll = SmoothScroll::Tail { frame: now };
    let first = scroll.step(
        true,
        false,
        false,
        false,
        false,
        0.0,
        100.0,
        now + Duration::from_millis(90),
    );
    let Step::Scroll {
        offset,
        continue_animation,
    } = first
    else {
        panic!("expected eased scrolling")
    };
    assert!(continue_animation);
    assert!((-100.0f32).mul_add(-(1.0 - (-1.0_f32).exp()), offset).abs() < 0.001);
    assert_eq!(
        scroll.step(true, true, false, false, false, offset, 100.0, now),
        Step::FollowTail
    );
}

#[test]
fn a_settled_transcript_glides_as_the_tail_grows_and_yields_to_the_reader() {
    use editor_aqua::conversation::scroll::{apply_step, enter_tail, following_tail};

    let mut app = transcript();
    let mut scroll = SmoothScroll::default();
    let start = aqua::Instant::ZERO;
    assert!(enter_tail(&mut app));
    app.build_frame().unwrap();
    let root = app.tree().root().unwrap();
    let bottom = app.tree().scroll_offset(root).unwrap().y;
    let settled = scroll.step(
        true,
        false,
        false,
        false,
        following_tail(&app),
        -bottom,
        bottom,
        start,
    );
    assert!(apply_step(&mut app, settled, 0.0));
    app.build_frame().unwrap();
    assert!(!following_tail(&app));
    test_support::assert_near!(app.tree().scroll_offset(root).unwrap().y, bottom);

    let mut current = -bottom;
    for (ms, growth) in [(1000, 24.0), (1016, 48.0), (1032, 72.0)] {
        let now = start + Duration::from_millis(ms);
        let Step::Scroll {
            offset,
            continue_animation: true,
        } = scroll.step(
            true,
            false,
            false,
            false,
            false,
            current,
            bottom + growth,
            now,
        )
        else {
            panic!("the transcript must keep chasing the moving tail")
        };
        assert!(offset > -bottom - growth);
        if ms == 1000 {
            test_support::assert_near!(offset, current);
        } else {
            assert!(offset < current);
        }
        current = offset;
    }
    assert_eq!(
        scroll.step(
            false,
            false,
            false,
            false,
            false,
            current,
            bottom + 96.0,
            start + Duration::from_millis(1048)
        ),
        Step::Idle
    );
}

#[test]
fn a_transcript_pushed_off_its_end_by_a_width_change_returns_in_one_frame() {
    use editor_aqua::conversation::scroll::{apply_step, following_tail};

    let mut app = transcript();
    let root = app.tree().root().unwrap();
    let mut scroll = SmoothScroll::default();
    let start = aqua::Instant::ZERO;
    let frame = |app: &mut aqua::UiApp, scroll: &mut SmoothScroll, ms| {
        let step = scroll.step(
            true,
            false,
            false,
            false,
            following_tail(app),
            -app.tree().scroll_offset(root).unwrap().y,
            300.0,
            start + Duration::from_millis(ms),
        );
        apply_step(app, step, 0.0);
        app.build_frame().unwrap();
        app.tree().scroll_offset(root).unwrap().y
    };

    app.scroll_collection_to("conversation-transcript", aqua_core::Point::new(0.0, 120.0));
    app.build_frame().unwrap();
    assert!(scroll.reflow());
    test_support::assert_near!(frame(&mut app, &mut scroll, 0), 300.0);
    assert!(following_tail(&app));
    test_support::assert_near!(frame(&mut app, &mut scroll, 200), 300.0);
    assert!(scroll.active());
    test_support::assert_near!(frame(&mut app, &mut scroll, 400), 300.0);
    assert!(!scroll.active());
}

#[test]
fn a_width_change_leaves_a_reader_and_a_jump_to_a_row_alone() {
    let start = aqua::Instant::ZERO;
    let mut reading = SmoothScroll::default();
    assert!(reading.reflow());
    assert_eq!(
        reading.step(false, false, false, false, false, -120.0, 300.0, start),
        Step::Idle
    );
    assert!(!reading.active());

    let mut jumping = SmoothScroll::Row {
        destination: -40.0,
        frame: start,
    };
    assert!(!jumping.reflow());
    assert!(matches!(jumping, SmoothScroll::Row { .. }));
}

#[test]
fn automatic_following_stops_requesting_frames_and_restarts_after_rest() {
    let mut scroll = SmoothScroll::default();
    let mut current = -100.0;
    for tick in 0..60 {
        let now = aqua::Instant::ZERO + Duration::from_millis(tick * 16);
        match scroll.step(true, false, false, false, false, current, 140.0, now) {
            Step::Scroll { offset, .. } => current = offset,
            Step::Idle => {
                test_support::assert_near!(current, -140.0);
                assert!(matches!(
                    scroll.step(
                        true,
                        false,
                        false,
                        false,
                        false,
                        current,
                        160.0,
                        now + Duration::from_secs(2)
                    ),
                    Step::Scroll {
                        continue_animation: true,
                        ..
                    }
                ));
                return;
            }
            Step::FollowTail | Step::ReleaseTail => panic!("unexpected native pin"),
        }
    }
    panic!("automatic scrolling never settled");
}

#[test]
fn sending_during_a_glide_keeps_moving_even_with_a_new_target_each_frame() {
    use editor_aqua::conversation::adapter::{ScrollResolution, resolve_scroll};
    use editor_aqua::conversation::controller::ScrollAction;
    use editor_aqua::conversation::scroll::{apply_directive, apply_step, following_tail};
    use test_support::editor::shell::{Motion, ThreadShell};

    let mut opened = ThreadShell::open("send-host", "send-thread", Motion::Full);
    let conversation = opened.workspace().conversation_mut();
    conversation.landing = None;
    let mut app = transcript();
    let mut scroll = SmoothScroll::default();
    let root = app.tree().root().unwrap();
    let mut previous = 0.0;
    for tick in 0..4 {
        let now = aqua::Instant::ZERO + Duration::from_millis(tick * 16);
        let ScrollResolution::Ready(directive) =
            resolve_scroll(conversation, &ScrollAction::Tail, false)
        else {
            panic!("a sent message should be reachable")
        };
        apply_directive(&mut app, &mut scroll, &directive, now, 0.0).unwrap();
        let step = scroll.step(
            true,
            false,
            false,
            false,
            following_tail(&app),
            -previous,
            300.0,
            now,
        );
        apply_step(&mut app, step, 0.0);
        app.build_frame().unwrap();
        let offset = app.tree().scroll_offset(root).unwrap().y;
        assert!(offset < 300.0);
        if tick > 0 {
            assert!(offset > previous);
        }
        previous = offset;
    }
}

#[test]
fn scrolling_up_in_a_tall_window_fetches_earlier_before_the_next_page_up() {
    let remaining = -1800.0;
    assert!(!wants_older(0.0, 0.0));
    assert!(!wants_older(350.0, remaining));
    assert!(wants_older(750.0, remaining));
    assert!(wants_older(350.0, -850.0));
}

#[test]
fn compaction_completes_entrance_and_plays_checkpoint_after_settling() {
    let now = Instant::now();
    let mut motion = CompactionMotion::first_seen(CompactionPhase::Running, true, now);
    let (start, active) = motion.advance(CompactionPhase::Running, true, now);
    assert!(active);
    test_support::assert_near!(start.open, 0.0);
    let (rest, _) = motion.advance(
        CompactionPhase::Running,
        true,
        now + Duration::from_millis(600),
    );
    test_support::assert_near!(rest.open, 1.0);
    let (swap, _) = motion.advance(
        CompactionPhase::Done,
        true,
        now + Duration::from_millis(601),
    );
    assert_eq!(swap.swap, Some((CompactionPhase::Running, 0.0)));
    let (pulse, _) = motion.advance(
        CompactionPhase::Done,
        true,
        now + Duration::from_millis(1001),
    );
    assert!(pulse.pulse.is_some());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one entrance scenario walked step by step through eviction"
)]
fn work_entrance_measures_unclipped_content_and_restarts_only_after_eviction() {
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::{Container, Key};
    use aqua_ui::style::{Length, Style};
    use editor_aqua::conversation::fold::RowKey;
    use editor_aqua::conversation::view::motion::RowMotion;
    use editor_aqua::ui::motion::MotionCurve;
    use std::cell::Cell;
    use std::rc::Rc;

    let key = RowKey::Item(artisan_api::ItemId("work".into()));
    let now = Instant::now();
    let mut motion = RowMotion::default();
    let first = motion
        .entrance(key.clone(), true, true, false, now)
        .unwrap();
    assert!(first.settling());
    let invalidated = Rc::new(Cell::new(false));
    let notification = Rc::clone(&invalidated);
    let element = first
        .wrap(
            Container::new()
                .style(
                    Style::new()
                        .width(Length::Px(120.0))
                        .height(Length::Px(32.0)),
                )
                .build(),
            8.0,
            Rc::new(move || notification.set(true)),
        )
        .with_key("entrance-test");
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.set_viewport(300.0, 200.0, 128.0);
    app.tree_mut().set_layout_pixel_scale(Some(128.0));
    app.mount(|_| element).unwrap();
    app.layout().unwrap();
    app.build_frame().unwrap();
    assert!(invalidated.get());

    let halfway = motion
        .entrance(
            key.clone(),
            true,
            true,
            false,
            now + Duration::from_millis(125),
        )
        .unwrap();
    assert!(halfway.settling());
    let element = halfway
        .wrap(
            Container::new()
                .style(
                    Style::new()
                        .width(Length::Px(120.0))
                        .height(Length::Px(32.0)),
                )
                .build(),
            8.0,
            Rc::new(|| {}),
        )
        .with_key("entrance-test");
    let mut next = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    next.set_viewport(300.0, 200.0, 128.0);
    next.tree_mut().set_layout_pixel_scale(Some(128.0));
    next.mount(|_| element).unwrap();
    next.layout().unwrap();
    let hash = aqua_ui::tree::hash_key(Key::from("entrance-test"));
    let node = next
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            next.tree()
                .get(*node)
                .is_some_and(|record| record.key == Some(hash))
        })
        .unwrap();
    let height = next.tree().pre_transform_rect(node).unwrap().h;
    assert!(
        32.0f32
            .mul_add(-MotionCurve::SmoothOut.sample_f32(0.5), height)
            .abs()
            < 0.01
    );

    let scale = 1.25_f32;
    let grow = MotionCurve::SmoothOut.sample_f32(0.5);
    let element = motion
        .entrance(
            key.clone(),
            true,
            true,
            false,
            now + Duration::from_millis(125),
        )
        .unwrap()
        .wrap(
            Container::new()
                .style(
                    Style::new()
                        .width(Length::Px(120.0))
                        .height(Length::Px(32.0)),
                )
                .build(),
            8.0,
            Rc::new(|| {}),
        )
        .with_key("entrance-scaled");
    let root = Container::column()
        .style(
            Style::new()
                .width(Length::Px(300.0))
                .height(Length::Px(200.0)),
        )
        .child(element)
        .build();
    let mut scaled = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    scaled.set_viewport(300.0, 200.0, scale);
    scaled.tree_mut().set_layout_pixel_scale(Some(scale));
    scaled.mount(|_| root).unwrap();
    scaled.layout().unwrap();
    let hash = aqua_ui::tree::hash_key(Key::from("entrance-scaled"));
    let node = scaled
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            scaled
                .tree()
                .get(*node)
                .is_some_and(|record| record.key == Some(hash))
        })
        .unwrap();
    let bounds = scaled.tree().pre_transform_rect(node).unwrap();
    let snap = |value: f32| (value.abs() - 0.5).ceil().copysign(value);
    let origin = snap(-8.0 * (1.0 - grow) * scale);
    let extent = snap(32.0 * grow * scale);
    let expected = (snap(origin + extent) - snap(origin)) / scale;
    assert!((bounds.y - origin / scale).abs() < 0.01);
    assert!((bounds.h - expected).abs() < 0.01);
    assert!(
        motion
            .entrance(
                key.clone(),
                true,
                true,
                false,
                now + Duration::from_millis(401)
            )
            .is_none()
    );
    assert!(
        motion
            .entrance(
                key.clone(),
                true,
                true,
                false,
                now + Duration::from_millis(402)
            )
            .is_none()
    );
    assert!(
        motion
            .entrance(key, true, true, false, now + Duration::from_millis(403))
            .is_none()
    );

    let history = RowKey::Item(artisan_api::ItemId("history".into()));
    assert!(
        motion
            .entrance(history.clone(), false, true, false, now)
            .is_none()
    );
    assert!(
        motion
            .entrance(history, true, true, false, now + Duration::from_millis(1))
            .is_none()
    );
    let reduced = RowKey::Item(artisan_api::ItemId("reduced".into()));
    assert!(motion.entrance(reduced, true, true, true, now).is_none());
}

#[test]
fn transcript_follows_the_native_tail_and_yields_to_glides_and_the_reader() {
    use aqua_ui::collection::FollowState;
    use editor_aqua::conversation::adapter::ScrollDirective;
    use editor_aqua::conversation::scroll::{
        apply_directive, apply_step, following_tail, pause_tail,
    };

    let mut app = transcript();
    let now = aqua::Instant::ZERO;
    let mut scroll = SmoothScroll::default();
    assert!(!following_tail(&app));

    assert!(apply_step(&mut app, Step::FollowTail, 0.0));
    app.build_frame().unwrap();
    assert!(following_tail(&app));
    let root = app.tree().root().unwrap();
    test_support::assert_near!(app.tree().scroll_offset(root).unwrap().y, 300.0);
    assert!(!apply_step(&mut app, Step::FollowTail, 0.0));

    assert_eq!(
        apply_directive(&mut app, &mut scroll, &ScrollDirective::EaseToEnd, now, 0.0),
        Some(true)
    );
    assert_eq!(
        app.collection_follow_state("conversation-transcript"),
        Some(FollowState::Normal)
    );
    assert!(matches!(scroll, SmoothScroll::Tail { frame } if frame == now));

    assert!(apply_step(
        &mut app,
        Step::Scroll {
            offset: -120.0,
            continue_animation: true
        },
        0.0
    ));
    app.build_frame().unwrap();
    test_support::assert_near!(app.tree().scroll_offset(root).unwrap().y, 120.0);
    assert!(!following_tail(&app));

    assert_eq!(
        apply_directive(&mut app, &mut scroll, &ScrollDirective::FollowEnd, now, 0.0),
        Some(true)
    );
    app.build_frame().unwrap();
    assert!(following_tail(&app));
    test_support::assert_near!(app.tree().scroll_offset(root).unwrap().y, 300.0);

    assert!(pause_tail(&mut app));
    assert_eq!(
        app.collection_follow_state("conversation-transcript"),
        Some(FollowState::Tail {
            is_following: false
        })
    );
    assert!(!pause_tail(&mut app));
}

#[test]
fn row_directives_move_the_transcript_off_the_tail() {
    use editor_aqua::conversation::adapter::ScrollDirective;
    use editor_aqua::conversation::scroll::{apply_directive, enter_tail, following_tail};

    let mut app = transcript();
    let now = aqua::Instant::ZERO;
    let mut scroll = SmoothScroll::default();
    assert!(enter_tail(&mut app));
    app.build_frame().unwrap();
    assert_eq!(
        apply_directive(
            &mut app,
            &mut scroll,
            &ScrollDirective::ToRow {
                index: 2,
                animate: true
            },
            now,
            0.0
        ),
        Some(true)
    );
    assert!(!following_tail(&app));
    let SmoothScroll::Row { destination, .. } = scroll else {
        panic!("expected the selected row as the target")
    };
    test_support::assert_near!(destination, -40.0);
    assert_eq!(
        apply_directive(
            &mut app,
            &mut scroll,
            &ScrollDirective::ToRow {
                index: 99,
                animate: false
            },
            now,
            0.0
        ),
        None
    );
}

#[test]
fn status_labels_type_only_replacements_and_cancel_interrupted_reveals() {
    use editor_aqua::conversation::view::motion::RowMotion;
    let now = Instant::now();
    let mut motion = RowMotion::default();
    let mut show = |label: Option<&str>, ms, reduced| {
        let mut text = label.map(str::to_owned);
        motion.swap(text.as_mut(), reduced, now + Duration::from_millis(ms));
        text
    };
    assert_eq!(
        show(Some("Thinking"), 0, false).as_deref(),
        Some("Thinking")
    );
    assert_eq!(show(Some("👩‍💻 Read"), 10, false).as_deref(), Some("👩‍💻"));
    assert_eq!(show(Some("👩‍💻 Read"), 260, false).as_deref(), Some("👩‍💻 Re"));
    assert_eq!(show(Some("Working"), 280, false).as_deref(), Some("W"));
    assert_eq!(
        show(Some("Working"), 780, false).as_deref(),
        Some("Working")
    );
    assert_eq!(show(Some("Reading"), 810, false).as_deref(), Some("R"));
    assert_eq!(show(Some("Reading"), 820, true).as_deref(), Some("Reading"));
    assert_eq!(
        show(Some("Reading"), 830, false).as_deref(),
        Some("Reading")
    );
    assert_eq!(show(Some("Thinking"), 840, false).as_deref(), Some("T"));
    assert_eq!(show(None, 850, false), None);
    assert_eq!(
        show(Some("Writing"), 860, false).as_deref(),
        Some("Writing")
    );
}

#[test]
fn images_fade_in_when_they_finish_loading_but_not_when_cached() {
    use editor_aqua::conversation::view::motion::RowMotion;
    let now = Instant::now();
    let mut motion = RowMotion::default();
    assert_eq!(motion.arrival("cached".into(), true, false, now), None);
    assert_eq!(motion.arrival("loading".into(), false, false, now), None);
    assert_eq!(
        motion.arrival("loading".into(), true, false, now),
        Some(0.0)
    );
    assert_eq!(
        motion.arrival(
            "loading".into(),
            true,
            false,
            now + Duration::from_millis(350)
        ),
        None
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    clippy::wildcard_enum_match_arm,
    reason = "one bounce walked frame by frame; the scene walker reads only the bubble fill, opacity groups and text"
)]
fn a_new_outgoing_message_bounces_with_all_its_text_visible_and_preserves_the_row() {
    use aqua_core::{DisplayItem, vector::PathPaint};
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::{
        element::{Container, Key},
        tree::hash_key,
    };
    use editor_aqua::conversation::view::motion::RowMotion;
    use editor_aqua::ui::{
        chat_bubble::{ChatBubbleSegment, MessageArrival, SegmentPosition},
        fonts::register_bundled_fonts,
        kit::TextRole,
        theme::ArtisanTheme,
    };

    let start = Instant::now();
    let mut motion = RowMotion::default();
    assert!(motion.outgoing_message(None, false, start).is_none());
    assert!(motion.outgoing_message(Some(start), true, start).is_none());
    assert!(!motion.animating());
    let fonts = SharedFonts::new();
    register_bundled_fonts(&fonts);
    let mut app = aqua::UiApp::new(fonts, SharedRuns::new());
    app.set_viewport(400.0, 400.0, 1.0);
    let (frame, set_frame) = app.scope().signal(None::<MessageArrival>);
    app.mount_reactive((frame,), |(arrival,)| {
        let theme = ArtisanTheme::resolved();
        Container::new()
            .width(400.0)
            .height(400.0)
            .child(
                ChatBubbleSegment::new(
                    theme,
                    SegmentPosition::Single,
                    Container::column()
                        .width(200.0)
                        .children(
                            [
                                "Keep the attachments",
                                "above the bubble so",
                                "every line stays readable.",
                            ]
                            .into_iter()
                            .map(|line| TextRole::Prose.text(&theme, line.to_owned()).build()),
                        )
                        .build(),
                )
                .arrival(arrival)
                .build()
                .with_key("bubble"),
            )
            .build()
    })
    .unwrap();
    let measure = |app: &mut aqua::UiApp| {
        app.build_frame().unwrap();
        let node = app
            .tree()
            .sole_node_with_key(hash_key(Key::from("bubble")))
            .unwrap();
        let layout = app.tree().pre_transform_rect(node).unwrap();
        let mut fill = None;
        let mut opacities = Vec::new();
        let mut visible_text = 0;
        for (_, item) in app.tree_mut().emit_scene() {
            match item {
                DisplayItem::VectorPath {
                    path,
                    transformed_window_logical_bounds,
                } if matches!(path.style, PathPaint::Fill { .. }) => {
                    fill = Some(transformed_window_logical_bounds);
                }
                DisplayItem::PushOpacity(opacity) => opacities.push(opacity),
                DisplayItem::PopOpacity => {
                    opacities
                        .pop()
                        .expect("the scene has balanced opacity groups");
                }
                DisplayItem::Text { opacity, .. }
                    if (opacity - 1.0).abs() <= f32::EPSILON
                        && opacities
                            .iter()
                            .all(|value| (value - 1.0).abs() <= f32::EPSILON) =>
                {
                    visible_text += 1;
                }
                _ => {}
            }
        }
        assert_eq!(visible_text, 3);
        (layout, fill.unwrap())
    };
    let (layout, rest) = measure(&mut app);
    set_frame.set(motion.outgoing_message(Some(start), false, start));
    assert!(motion.animating());
    let (during_layout, launched) = measure(&mut app);
    assert_eq!(during_layout, layout);
    assert!(launched.w < rest.w && launched.h < rest.h);
    assert!(launched.x > rest.x && launched.y > rest.y);

    let now = start + Duration::from_millis(90);
    set_frame.set(motion.outgoing_message(Some(start), false, now));
    let (_, in_flight) = measure(&mut app);
    assert!(in_flight.w > launched.w && in_flight.h > launched.h);
    assert!(in_flight.x < launched.x && in_flight.y < launched.y);

    let crest = start + Duration::from_millis(320);
    set_frame.set(motion.outgoing_message(Some(start), false, crest));
    let (crest_layout, crest_fill) = measure(&mut app);
    assert_eq!(crest_layout, layout);
    assert!(crest_fill.bottom() < rest.bottom());

    let finished = motion.outgoing_message(Some(start), false, start + MessageArrival::DURATION);
    assert!(finished.is_none());
    set_frame.set(finished);
    assert_eq!(measure(&mut app), (layout, rest));
}

#[test]
fn typing_advances_from_left_to_right_and_reduced_motion_needs_no_frames() {
    use editor_aqua::conversation::view::motion::RowMotion;
    let now = Instant::now();
    let mut motion = RowMotion::default();
    let still = motion.typing(now, true);
    assert!(
        motion
            .typing(now + Duration::from_millis(150), true)
            .iter()
            .zip(still)
            .all(|(a, b)| (*a - b).abs() < f32::EPSILON)
    );
    assert!(!motion.animating());
    motion.typing(now, false);
    for index in 0..3 {
        let dots = motion.typing(now + Duration::from_millis(250 + 150 * index), false);
        assert!(dots[index as usize] > dots[((index + 1) % 3) as usize]);
    }
    assert!(motion.animating());
}
