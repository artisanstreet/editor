use aqua::UiApp;
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{
    element::{Container, Key},
    style::{Axis, Style},
    tree::hash_key,
};
use editor_aqua::ui::{media_frame::MediaFrame, theme::ArtisanTheme};

fn frame_bounds(app: &UiApp, key: &str) -> aqua_core::Rect {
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

fn frames(width: f32) -> aqua_ui::element::Element {
    let theme = ArtisanTheme::resolved();
    Container::new()
        .width(700.0)
        .height(960.0)
        .style(Style::new().axis(Axis::Column))
        .child(
            MediaFrame::new(theme, 2.0, width, Container::new().build())
                .build()
                .with_key("aspect"),
        )
        .child(
            MediaFrame::sent_attachment(theme, Container::new().build())
                .build()
                .with_key("sent"),
        )
        .child(
            MediaFrame::transcript_image(theme, 1.0, width, Container::new().build())
                .build()
                .with_key("transcript"),
        )
        .build()
}

#[test]
fn measured_width_changes_generic_and_transcript_frames_but_not_sent_thumbnail() {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| frames(640.0)).unwrap();
    app.set_viewport(700.0, 960.0, 1.0);
    app.build_frame().unwrap();
    let aspect = frame_bounds(&app, "aspect");
    let sent = frame_bounds(&app, "sent");
    let transcript = frame_bounds(&app, "transcript");
    assert_eq!((aspect.w, aspect.h), (640.0, 320.0));
    assert!(sent.w > 0.0);
    assert_eq!(sent.w, sent.h);
    let sent_size = (sent.w, sent.h);
    assert_eq!(transcript.w, transcript.h);
    assert!(transcript.w < 640.0);
    app.refresh(vec![frames(320.0)]).unwrap();
    app.build_frame().unwrap();
    let aspect = frame_bounds(&app, "aspect");
    let sent = frame_bounds(&app, "sent");
    let transcript = frame_bounds(&app, "transcript");
    assert_eq!((aspect.w, aspect.h), (320.0, 160.0));
    assert_eq!((sent.w, sent.h), sent_size);
    assert_eq!((transcript.w, transcript.h), (320.0, 320.0));
}

#[test]
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the walker reads only the rotation, the attachment surface and its outline; every other display item is skipped"
)]
fn tilted_attachment_outline_uses_the_same_rounded_geometry_as_its_frame() {
    use aqua_core::DisplayItem;

    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        let edge = MediaFrame::sent_attachment_edge(true, 2);
        Container::new()
            .width(100.0)
            .height(100.0)
            .child(
                MediaFrame::sent_attachment(ArtisanTheme::resolved(), Container::new().build())
                    .sent_attachment_width(edge)
                    .build()
                    .style(Style::new().transform(MediaFrame::sent_attachment_tilt(0, 2, edge)))
                    .with_key("tilted-attachment"),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(100.0, 100.0, 1.0);
    app.build_frame().unwrap();
    let frame = app
        .tree()
        .sole_node_with_key(hash_key(Key::from("tilted-attachment")))
        .expect("mounted thumbnail");
    let scene = app.tree_mut().emit_scene();
    let mut rotated = false;
    let mut surface = None;
    let mut outline = None;
    for (_, item) in scene.into_iter().filter(|(node, _)| *node == frame) {
        match item {
            DisplayItem::PushTransform(transform) => rotated = !transform.is_axis_aligned(),
            DisplayItem::PopTransform => rotated = false,
            DisplayItem::BackgroundPaint {
                bounds, corners, ..
            } if rotated => {
                surface = Some((bounds, corners));
            }
            DisplayItem::HslaBorder {
                bounds,
                corners,
                color,
                ..
            } if rotated && color.a > 0.0 => {
                outline = Some((bounds, corners));
            }
            _ => {}
        }
    }
    assert_eq!(
        outline.expect("visible outline painted under the frame rotation"),
        surface.expect("attachment surface painted under the frame rotation"),
    );
}

#[test]
fn visibility_waits_for_paint_and_actual_clip_intersection() {
    use std::{cell::Cell, rc::Rc};
    let count = Rc::new(Cell::new(0));
    let frame = |top: f32| {
        let count = Rc::clone(&count);
        Container::new()
            .width(100.0)
            .height(100.0)
            .clip(true)
            .child(
                MediaFrame::new(
                    ArtisanTheme::resolved(),
                    1.0,
                    60.0,
                    Container::new().build(),
                )
                .on_visible(move || count.set(count.get() + 1))
                .build()
                .style(Style::new().absolute_at(Some(0.0), Some(top), None, None)),
            )
            .build()
    };
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| frame(100.0)).unwrap();
    app.set_viewport(100.0, 100.0, 1.0);
    app.layout().unwrap();
    assert_eq!(count.get(), 0);
    app.build_frame().unwrap();
    assert_eq!(count.get(), 0);
    app.refresh(vec![frame(90.0)]).unwrap();
    app.layout().unwrap();
    assert_eq!(count.get(), 0);
    app.build_frame().unwrap();
    assert_eq!(count.get(), 1);
    app.build_frame().unwrap();
    assert_eq!(count.get(), 1);
    app.refresh(vec![frame(120.0)]).unwrap();
    app.build_frame().unwrap();
    assert_eq!(count.get(), 1);
}

#[test]
fn visible_probe_does_not_intercept_nested_retry_activation() {
    use aqua_core::{InputEvent, Point, PointerButton, PointerEvent, PointerKind};
    use aqua_ui::element::Button;
    use std::{cell::Cell, rc::Rc};

    let retries = Rc::new(Cell::new(0));
    let visible = Rc::new(Cell::new(0));
    let retry_count = Rc::clone(&retries);
    let visible_count = Rc::clone(&visible);
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        let retry = Button::builder()
            .width(50.0)
            .height(30.0)
            .on_activate(move || retry_count.set(retry_count.get() + 1))
            .build();
        Container::new()
            .width(100.0)
            .height(100.0)
            .child(
                MediaFrame::new(ArtisanTheme::resolved(), 1.0, 100.0, retry)
                    .on_visible(move || visible_count.set(visible_count.get() + 1))
                    .build(),
            )
            .build()
    })
    .unwrap();
    app.set_viewport(100.0, 100.0, 1.0);
    app.build_frame().unwrap();
    assert_eq!(visible.get(), 1);
    let pointer = PointerEvent {
        detail: aqua_core::PointerDetail::NOT_REPORTED,
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(10.0, 10.0),
        buttons: 1,
    };
    app.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Primary));
    app.handle_input(&InputEvent::PointerUp(
        PointerEvent {
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            buttons: 0,
            ..pointer
        },
        PointerButton::Primary,
    ));
    assert_eq!(retries.get(), 1);
}
