use aqua::UiApp;
use aqua_core::{
    DisplayItem, Rect,
    vector::{PathCommand, PathPaint},
};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    AlignItems,
    element::{Container, Key},
    style::{Axis, Length, Style},
    tree::hash_key,
};
use editor_aqua::ui::{
    chat_bubble::{ChatBubbleSegment, MessageArrival, SegmentPosition},
    fonts::register_bundled_fonts,
    kit::TextRole,
    theme::ArtisanTheme,
};
use std::time::Duration;

fn bounds(app: &UiApp, key: &str) -> Rect {
    let key = hash_key(Key::from(key));
    let node = app
        .tree()
        .traverse()
        .into_iter()
        .find(|node| {
            app.tree()
                .get(*node)
                .is_some_and(|record| record.key == Some(key))
        })
        .unwrap();
    app.tree().rect(node).unwrap()
}

#[test]
fn outgoing_messages_keep_one_polar_face_across_paragraph_boundaries() {
    use aqua_core::Size;
    use aqua_ui::element::Canvas;
    use editor_aqua::ui::chrome::card::polar_face;
    use test_support::editor::shell::render_region;

    let size = Size::new(240.0, 192.0);
    let face = Canvas::new()
        .style(
            Style::new()
                .width(Length::Px(size.w))
                .height(Length::Px(size.h)),
        )
        .on_paint(|bounds| vec![polar_face(bounds, 0.0, 0.0)])
        .build()
        .with_key("face");
    let expected = render_region(size, face, "face");
    let theme = ArtisanTheme::resolved();
    for (count, height) in [(1, size.h), (3, size.h / 3.0)] {
        let rows = (0..count).map(|index| {
            let position = SegmentPosition::for_index(index, count);
            ChatBubbleSegment::new(theme, position, Container::new().build())
                .outgoing()
                .build()
                .style(
                    Style::new()
                        .height(Length::Px(height))
                        .width(Length::Px(size.w)),
                )
        });
        let bubble = Container::column()
            .width(size.w)
            .height(size.h)
            .children(rows)
            .build()
            .with_key("message");
        let actual = render_region(size, bubble, "message");
        let (w, h) = expected.dimensions();
        assert_ne!(
            actual[(0, 0)],
            expected[(0, 0)],
            "the corner must be clipped"
        );
        for x in [w / 4, w / 2] {
            for y in h / 8..h - h / 8 {
                assert_eq!(
                    actual[(x, y)],
                    expected[(x, y)],
                    "{count} rows at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn segments_join_and_resize_to_the_available_width() {
    let theme = ArtisanTheme::resolved();
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        let mut root = Container::new()
            .width(Length::Pct(100.0))
            .height(240.0)
            .style(Style::new().axis(Axis::Column).align(AlignItems::END));
        for index in 0..3 {
            let content = Container::new().height(20.0).build();
            let bubble =
                ChatBubbleSegment::new(theme, SegmentPosition::for_index(index, 3), content);
            let segment = bubble.build().with_key(format!("segment-{index}"));
            root = root.child(segment);
        }
        root.build()
    })
    .unwrap();
    app.set_viewport(720.0, 240.0, 1.0);
    app.build_frame().unwrap();
    let head = bounds(&app, "segment-0");
    let body = bounds(&app, "segment-1");
    let tail = bounds(&app, "segment-2");
    assert!(head.w < 720.0, "a wide window caps the bubble");
    test_support::assert_near!(head.w, body.w);
    test_support::assert_near!(body.w, tail.w);
    test_support::assert_near!(head.bottom(), body.y);
    test_support::assert_near!(body.bottom(), tail.y);
    assert!(
        head.h > body.h && tail.h > body.h,
        "the ends carry the bubble padding"
    );
    let painted_tail = painted_bubble(&mut app);
    test_support::assert_near!(painted_tail.bottom(), tail.bottom());
    app.set_viewport(360.0, 240.0, 1.0);
    app.build_frame().unwrap();
    for key in ["segment-0", "segment-1", "segment-2"] {
        test_support::assert_near!(bounds(&app, key).w, 360.0);
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "only filled vector paths with curves are bubbles; every other display item is skipped"
)]
fn painted_bubble(app: &mut UiApp) -> Rect {
    let tails: Vec<_> = app
        .tree_mut()
        .emit_scene()
        .into_iter()
        .filter_map(|(_, item)| match item {
            DisplayItem::VectorPath {
                path,
                transformed_window_logical_bounds,
            } if matches!(path.style, PathPaint::Fill { .. })
                && path
                    .commands_local
                    .iter()
                    .any(|command| matches!(command, PathCommand::Cubic { .. })) =>
            {
                Some(transformed_window_logical_bounds)
            }
            _ => None,
        })
        .collect();
    let [painted_bubble] = tails.as_slice() else {
        panic!("expected one painted bubble with a tail, found {tails:?}");
    };
    *painted_bubble
}

#[test]
fn answered_questions_keep_the_message_tail_when_the_column_narrows() {
    let theme = ArtisanTheme::resolved();
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        let content = Container::column().height(72.0).build();
        let answer = ChatBubbleSegment::new(theme, SegmentPosition::Single, content)
            .answer()
            .build()
            .with_key("answer");
        Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().align(AlignItems::END))
            .child(answer)
            .build()
    })
    .unwrap();
    for width in [720.0, 360.0] {
        app.set_viewport(width, 240.0, 1.0);
        app.build_frame().unwrap();
        let answer = bounds(&app, "answer");
        let painted = painted_bubble(&mut app);
        test_support::assert_near!(painted.right(), width);
        test_support::assert_near!(painted.bottom(), answer.bottom());
    }
}

#[test]
fn taller_draft_messages_keep_their_text_visible_through_the_bounce() {
    let theme = ArtisanTheme::resolved();
    let fonts = SharedFonts::new();
    register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, SharedRuns::new());
    let (frame, set_frame) = app.scope().signal((0.0, None));
    app.mount_reactive((frame,), move |((height, arrival),)| {
        Container::column()
            .width(480.0)
            .height(540.0)
            .child(
                ChatBubbleSegment::new(
                    theme,
                    SegmentPosition::Single,
                    Container::column()
                        .height(height)
                        .children(
                            [
                                "Every line stays visible.",
                                "The text moves with the bubble.",
                                "The message settles in place.",
                            ]
                            .into_iter()
                            .map(|line| TextRole::Prose.text(&theme, line.to_owned()).build()),
                        )
                        .build(),
                )
                .arrival(arrival)
                .build()
                .style(Style::new().width(Length::Px(280.0)))
                .with_key("draft-bubble"),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(480.0, 540.0, 1.0);

    let [
        (short_layout, short_compression),
        (tall_layout, tall_compression),
    ] = [100.0, 300.0].map(|height| {
        set_frame.set((height, None));
        app.build_frame().unwrap();
        let resting_runs = visible_text_runs(&mut app);
        assert_eq!(resting_runs, 3);

        set_frame.set((height, MessageArrival::at(Duration::ZERO)));
        app.build_frame().unwrap();
        let row = bounds(&app, "draft-bubble");
        let first = painted_bubble(&mut app);
        assert_eq!(visible_text_runs(&mut app), resting_runs);
        assert!(first.bottom() > row.bottom());
        let mut rose_past_rest = false;
        let mut expanded_past_rest = false;

        let duration_ms = u64::try_from(MessageArrival::DURATION.as_millis())
            .expect("the arrival lasts well under u64 milliseconds");
        for elapsed_ms in (16..duration_ms).step_by(16) {
            set_frame.set((
                height,
                MessageArrival::at(Duration::from_millis(elapsed_ms)),
            ));
            app.build_frame().unwrap();
            assert_eq!(bounds(&app, "draft-bubble"), row);
            let painted = painted_bubble(&mut app);
            assert!((painted.h - row.h).abs() <= row.h - first.h);
            rose_past_rest |= painted.bottom() < row.bottom();
            expanded_past_rest |= painted.w > row.w;
            assert_eq!(visible_text_runs(&mut app), resting_runs);
        }
        assert!(rose_past_rest && expanded_past_rest);

        set_frame.set((height, MessageArrival::at(MessageArrival::DURATION)));
        app.build_frame().unwrap();
        assert_eq!(painted_bubble(&mut app), row);
        (row.h, row.h - first.h)
    });
    assert!(tall_layout > short_layout);
    assert!(short_compression > 0.0);
    test_support::assert_near!(short_compression, tall_compression);
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the walker tracks opacity groups and text runs; every other display item leaves visibility unchanged"
)]
fn visible_text_runs(app: &mut UiApp) -> usize {
    let mut opacity_stack = Vec::new();
    let mut visible = 0;
    for (_, item) in app.tree_mut().emit_scene() {
        match item {
            DisplayItem::PushOpacity(opacity) => opacity_stack.push(opacity),
            DisplayItem::PopOpacity => {
                opacity_stack
                    .pop()
                    .expect("the scene has balanced opacity groups");
            }
            DisplayItem::Text { opacity, .. }
                if opaque(opacity) && opacity_stack.iter().copied().all(opaque) =>
            {
                visible += 1;
            }
            _ => {}
        }
    }
    visible
}

#[test]
fn stacked_segments_carry_one_outline_across_their_joins() {
    let theme = ArtisanTheme::resolved();
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        let mut root = Container::new()
            .width(Length::Pct(100.0))
            .height(240.0)
            .style(Style::new().axis(Axis::Column).align(AlignItems::END));
        for (index, height) in [20.0, 33.3, 46.6].into_iter().enumerate() {
            let content = Container::new().height(height).build();
            let bubble =
                ChatBubbleSegment::new(theme, SegmentPosition::for_index(index, 3), content);
            root = root.child(bubble.build().with_key(format!("segment-{index}")));
        }
        root.build()
    })
    .unwrap();
    app.set_viewport(720.0, 240.0, 1.0);
    app.build_frame().unwrap();
    let segments = ["segment-0", "segment-1", "segment-2"].map(|key| bounds(&app, key));
    let outlines = segment_outlines(&mut app, &segments);
    for (upper, lower) in outlines.iter().zip(&outlines[1..]) {
        assert_eq!(upper.len(), lower.len());
        for ((_, upper_bottom), (lower_top, _)) in upper.iter().zip(lower) {
            assert_eq!(
                upper_bottom, lower_top,
                "the outline changes colour where two segments meet"
            );
        }
    }
}

fn segment_outlines(app: &mut UiApp, segments: &[Rect; 3]) -> Vec<Vec<(String, String)>> {
    let mut outlines = vec![Vec::new(); segments.len()];
    for (_, item) in app.tree_mut().emit_scene() {
        let DisplayItem::VectorPath {
            path,
            transformed_window_logical_bounds,
        } = item
        else {
            continue;
        };
        let (PathPaint::Stroke { .. }, aqua_core::BackgroundPaint::LinearGradient { stops, .. }) =
            (&path.style, path.background)
        else {
            continue;
        };
        let centre = transformed_window_logical_bounds.center();
        let segment = segments
            .iter()
            .position(|segment| segment.contains(centre))
            .expect("every outline belongs to a segment");
        outlines[segment].push((
            format!("{:?}", stops[0].color),
            format!("{:?}", stops[1].color),
        ));
    }
    outlines
}

fn opaque(opacity: f32) -> bool {
    (opacity - 1.0).abs() <= f32::EPSILON
}

#[test]
fn a_long_message_wraps_inside_a_phone_column() {
    let theme = ArtisanTheme::resolved();
    let fonts = SharedFonts::new();
    register_bundled_fonts(&fonts);
    let mut app = UiApp::new(fonts, SharedRuns::new());
    app.mount(|_| {
        let text = TextRole::Prose
            .text(
                &theme,
                "Do the 0.0.3 release. Merge everything in Aqua and Editor, make sure they both build",
            )
            .wrap(true)
            .build();
        Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().align(AlignItems::END))
            .child(
                ChatBubbleSegment::new(theme, SegmentPosition::Single, text)
                    .build()
                    .with_key("message"),
            )
            .build()
    })
    .unwrap();
    for width in [342.0, 720.0] {
        app.set_viewport(width, 400.0, 1.0);
        app.build_frame().unwrap();
        let message = bounds(&app, "message");
        assert!(
            message.x >= 0.0,
            "a {width} pt column cuts {} pt off the message",
            -message.x
        );
        test_support::assert_near!(message.right(), width);
        assert!(message.w <= ChatBubbleSegment::MAX_WIDTH);
    }
}
