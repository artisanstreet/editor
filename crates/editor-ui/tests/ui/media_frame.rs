use super::{ArtisanTheme, Container, Element, ImageHandle, ImageSurface, MediaFrame, Size, Style};
use crate::ui::{
    attachment_tile::{AttachmentTile, Readiness},
    kit::{Space, Spaced},
};
use aqua::{
    ImageAssets, Instant, ManagedUiApp, UiApp, images::DecodedImage, render::lower::Lowering,
};
use aqua_gpu_ref::{RefBackend, conformance::render};
use aqua_protocol::GpuBackend;
use aqua_text::{SharedFonts, SharedRuns};
use image::RgbaImage;
use std::time::Duration;

fn paint(
    size: Size,
    scale: f32,
    source: (u32, u32),
    view: impl FnOnce(ImageHandle) -> Element,
) -> RgbaImage {
    let assets = ImageAssets::default();
    let (width, height) = source;
    let red = [255, 0, 0, 255].repeat((width * height) as usize);
    let pixels = DecodedImage::from_rgba(width, height, red).unwrap();
    let image = assets.insert(pixels).unwrap();
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = UiApp::new(fonts.clone(), runs.clone());
    app.tree_mut().set_encoded_paint(true);
    assert!(
        app.tree_mut().set_layout_pixel_scale(Some(scale)),
        "layout scale must match the renderer"
    );
    let root = Container::new()
        .width(size.w)
        .height(size.h)
        .child(view(image))
        .build();
    app.mount(|_| root).unwrap();
    app.set_viewport(size.w, size.h, scale);
    app.build_frame().unwrap();
    let mut managed = ManagedUiApp::new(app, assets);
    let mut lower = Lowering::new(fonts, runs).with_frozen_shaders(Instant::ZERO);
    for upload in managed.synchronize_images(Instant::ZERO).unwrap() {
        lower.register_image(upload.layer, upload.width, upload.height, &upload.rgba);
    }
    let mut gpu = RefBackend::new();
    let frame = lower
        .lower(
            managed.ui().scene(),
            size,
            scale,
            gpu.capabilities().plan_limits(),
        )
        .unwrap();
    gpu.upload(frame.uploads).unwrap();
    let result = render(&mut gpu, &frame.plan).unwrap();
    RgbaImage::from_raw(result.extent.width, result.extent.height, result.rgba8).unwrap()
}

fn corners(image: &RgbaImage, inset: u32) -> [u8; 4] {
    let right = image.width() - 1 - inset;
    let bottom = image.height() - 1 - inset;
    [
        (inset, inset),
        (right, inset),
        (right, bottom),
        (inset, bottom),
    ]
    .map(|(x, y)| image.get_pixel(x, y)[3])
}

#[test]
fn drafts_keep_the_same_clear_corners_from_preparation_through_reveal() {
    let theme = ArtisanTheme::resolved();
    let revealing = Some(Duration::from_millis(115));
    for (state, elapsed, reduced) in [
        (Readiness::Preparing, None, false),
        (Readiness::Waiting, None, false),
        (Readiness::Ready, revealing, false),
        (Readiness::Ready, revealing, true),
        (Readiness::Ready, None, false),
    ] {
        let image = paint(Size::new(72.0, 72.0), 1.25, (16, 8), |handle| {
            AttachmentTile::new("draft", theme, "preview.jpg")
                .preview(Some(handle), elapsed)
                .readiness(state)
                .reduced_motion(reduced)
                .on_activate(|| {})
                .on_remove(|| {})
                .build()
        });
        assert_eq!(corners(&image, 1), [0; 4], "{state:?} leaks beyond the rim");
        let [r, g, _, a] = image.get_pixel(image.width() / 4, image.height() / 3).0;
        assert!(
            r > 200 && g < 40 && a > 240,
            "{state:?} must still show the preview"
        );
    }
}

#[test]
fn a_failed_draft_marks_all_four_outer_edges_without_filling_the_corners() {
    let theme = ArtisanTheme::resolved();
    let draft = |error| {
        paint(Size::new(72.0, 72.0), 3.0, (16, 8), |_| {
            AttachmentTile::new("draft", theme, "photo.jpg")
                .error(error)
                .on_remove(|| {})
                .build()
        })
    };
    let normal = draft(None);
    let failed = draft(Some(editor_core::Problem::new(
        "Couldn't attach photo.jpg.",
    )));
    assert_eq!(corners(&failed, 0), [0; 4]);
    let last = failed.width() - 1;
    let mid = last / 2;
    for (x, y) in [(mid, 0), (last, mid), (mid, last), (0, mid)] {
        assert_ne!(
            normal.get_pixel(x, y),
            failed.get_pixel(x, y),
            "error rim is inset at ({x}, {y})"
        );
    }
}

#[test]
fn tilted_pictures_do_not_paint_outside_their_empty_frames() {
    let theme = ArtisanTheme::resolved();
    let edge = MediaFrame::sent_attachment_edge(true, 5);
    for index in [0, 2, 4] {
        let tile = |filled: bool| {
            paint(Size::new(46.0, 46.0), 3.0, (16, 8), |image| {
                let content = if filled {
                    MediaFrame::thumbnail(image)
                } else {
                    Container::new().build()
                };
                let frame = MediaFrame::sent_attachment(theme, content)
                    .sent_attachment_width(edge)
                    .build()
                    .style(
                        Style::new().transform(MediaFrame::sent_attachment_tilt(index, 5, edge)),
                    );
                Container::new().padded(Space::S4).child(frame).build()
            })
        };
        let empty = tile(false);
        let full = tile(true);
        assert_eq!(
            full.get_pixel(full.width() / 2, full.height() / 2).0,
            [255, 0, 0, 255]
        );
        for (x, y, pixel) in empty.enumerate_pixels() {
            if pixel[3] == 0 {
                assert_eq!(
                    full.get_pixel(x, y)[3],
                    0,
                    "image {index} leaked at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn only_framed_transcript_images_clip_the_source_corners() {
    let theme = ArtisanTheme::resolved();
    for (surface, alpha) in [(ImageSurface::Opaque, 0), (ImageSurface::Unframed, 255)] {
        let image = paint(Size::new(96.0, 48.0), 1.0, (16, 8), |handle| {
            MediaFrame::transcript_image(theme, 2.0, 96.0, MediaFrame::image_content(handle))
                .surface(surface)
                .build()
        });
        assert_eq!(corners(&image, 0), [alpha; 4], "{surface:?}");
        assert_eq!(image.get_pixel(48, 24).0, [255, 0, 0, 255]);
    }
}

#[test]
fn narrow_messages_keep_the_picture_when_the_bubble_tail_cannot_fit() {
    let theme = ArtisanTheme::resolved();
    for (size, source) in [
        (Size::new(240.0, 6.0), (40, 1)),
        (Size::new(8.0, 320.0), (1, 40)),
    ] {
        let image = paint(size, 2.0, source, |handle| {
            MediaFrame::message_image(theme, size.w / size.h, MediaFrame::image_content(handle))
                .surface(ImageSurface::Opaque)
                .build()
        });
        assert_eq!(corners(&image, 0), [0; 4]);
        assert_eq!(
            image.get_pixel(image.width() / 2, image.height() / 2).0,
            [255, 0, 0, 255]
        );
    }
}

#[test]
fn a_failed_preview_keeps_retry_and_remove_separate_from_open() {
    use aqua_core::{
        InputEvent, Key, KeyEvent, Modifiers, NamedKey, Point, PointerButton, PointerEvent,
        PointerKind,
    };
    use std::{cell::RefCell, rc::Rc};

    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.tree_mut().set_encoded_paint(true);
    let actions = Rc::new(RefCell::new(Vec::new()));
    let record = |action| {
        let actions = Rc::clone(&actions);
        move || actions.borrow_mut().push(action)
    };
    let theme = ArtisanTheme::resolved();
    let tile = AttachmentTile::new("draft", theme, "photo.jpg")
        .error(Some(editor_core::Problem::new(
            "Couldn't show a preview of photo.jpg.",
        )))
        .on_retry(record("retry"))
        .on_remove(record("remove"))
        .on_activate(record("open"))
        .build();
    let retry = record("sent");
    let edge = MediaFrame::sent_attachment_edge(true, 2);
    let sent = MediaFrame::sent_attachment(
        theme,
        MediaFrame::sent_attachment_retry(&theme, "retry-sent", edge, move |_| retry()),
    )
    .sent_attachment_width(edge)
    .error(true)
    .build()
    .style(Style::new().transform(MediaFrame::sent_attachment_tilt(0, 2, edge)));
    app.mount(|_| Container::row().child(tile).child(sent).build())
        .unwrap();
    app.set_viewport(480.0, 200.0, 1.25);
    app.build_frame().unwrap();
    app.handle_input(&InputEvent::PointerMove(PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position: Point::new(36.0, 36.0),
        buttons: 0,
    }));
    app.advance_clock(1.0);
    app.build_frame().unwrap();
    assert!(
        !app.host().render_plan().is_empty(),
        "hovering the failed preview must reveal the full problem"
    );
    for position in [Point::new(15.0, 57.0), Point::new(57.0, 15.0)] {
        let pointer = PointerEvent {
            contact: 0,
            kind: PointerKind::Mouse,
            position,
            buttons: 1,
        };
        app.handle_input(&InputEvent::PointerMove(PointerEvent {
            buttons: 0,
            ..pointer
        }));
        app.build_frame().unwrap();
        app.handle_input(&InputEvent::PointerDown(pointer, PointerButton::Primary));
        app.handle_input(&InputEvent::PointerUp(
            PointerEvent {
                buttons: 0,
                ..pointer
            },
            PointerButton::Primary,
        ));
    }
    assert!(
        app.focus_key("retry-sent"),
        "the compact retry must accept keyboard focus"
    );
    let enter = KeyEvent {
        key: Key::Named(NamedKey::Enter),
        modifiers: Modifiers::default(),
        repeat: false,
    };
    app.handle_input(&InputEvent::KeyDown(enter));
    app.handle_input(&InputEvent::KeyUp(enter));
    assert_eq!(*actions.borrow(), ["retry", "remove", "sent"]);
}
