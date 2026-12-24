use super::close;
use aqua_core::{
    DisplayItem, InputEvent, Point, PointerEvent, PointerKind, Rect, Size, Transform2D,
};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_ui::kit::{Highlight, Hover, live};
use editor_ui::theme::ArtisanTheme;
use std::time::{Duration, Instant};

#[test]
fn lighting_settles_at_full_size_and_fades_back_to_rest() {
    let start = Instant::now();
    let lit = Highlight::default().light(true, start, false);
    assert!(lit.lit(), "lighting targets the lit state");
    assert!(lit.running(), "the opening animates");
    let settled = lit.settle(start + Duration::from_secs(1));
    assert!(
        close(settled.opacity(start + Duration::from_secs(1)), 1.0),
        "settles fully opaque"
    );
    assert!(
        close(settled.scale(start + Duration::from_secs(1)), 1.0),
        "settles at full scale"
    );
    let dark = settled.light(false, start + Duration::from_secs(1), false);
    let later = start + Duration::from_secs(2);
    assert!(close(dark.settle(later).opacity(later), 0.0), "fades out");
    assert!(
        dark.settle(later).scale(later) < 1.0,
        "shrinks back to its rest scale"
    );
}

#[test]
fn reduced_motion_jumps_without_running() {
    let now = Instant::now();
    let lit = Highlight::default().light(true, now, true);
    assert!(!lit.running(), "reduced motion never animates");
    assert!(close(lit.opacity(now), 1.0), "and lands immediately");
}

#[test]
fn relighting_an_already_lit_highlight_keeps_its_timeline() {
    let now = Instant::now();
    let lit = Highlight::default().light(true, now, false);
    assert_eq!(
        lit.light(true, now + Duration::from_millis(40), false),
        lit,
        "no restart"
    );
}

#[test]
fn the_highlight_opens_and_settles_around_the_center_of_each_control() {
    let start = Instant::now();
    let lit = Highlight::default().light(true, start, false);
    for size in [Size::new(314.0, 36.0), Size::new(32.0, 32.0)] {
        let bounds = Rect::from_origin_size(Point::new(14.0, 52.0), size);
        let center = bounds.center();
        let mut expanded = false;
        let mut contracted = false;
        for ms in (0..=300).step_by(10) {
            let now = start + Duration::from_millis(ms);
            let (alpha, transform) = lit.paint(now, bounds);
            let point = transform.apply(center);
            assert!(
                close(point.x, center.x) && close(point.y, center.y),
                "the center of {size:?} moved at {ms} ms"
            );
            contracted |= alpha > 0.0 && transform.a < 1.0 && transform.d < 1.0;
            expanded |= transform.a > 1.0 && transform.d > 1.0;
        }
        assert!(
            contracted && expanded,
            "the visible highlight should open and ease back"
        );
        let end = start + Duration::from_millis(300);
        assert_eq!(
            lit.paint(end, bounds).1,
            Transform2D::IDENTITY,
            "settled at the control bounds"
        );
    }
}

#[test]
fn a_quick_pass_and_return_preserve_the_visible_pose() {
    let start = Instant::now();
    let bounds = Rect::from_origin_size(Point::new(18.0, 20.0), Size::new(221.0, 36.0));
    let entering = Highlight::default().light(true, start, false);
    let left = start + Duration::from_millis(34);
    let leaving = entering.light(false, left, false);
    assert_eq!(
        leaving.paint(left, bounds),
        entering.paint(left, bounds),
        "no jump on exit"
    );
    let back = left + Duration::from_millis(18);
    let returning = leaving.light(true, back, false);
    assert_eq!(
        returning.paint(back, bounds),
        leaving.paint(back, bounds),
        "no jump on return"
    );
    let mut alpha = leaving.opacity(back);
    assert!(
        alpha > 0.0 && alpha < entering.opacity(left),
        "a partial fade"
    );
    for ms in (1..=300).step_by(5) {
        let next = returning.opacity(back + Duration::from_millis(ms));
        assert!(next >= alpha, "reentry must never dim the highlight");
        alpha = next;
    }
    assert!(close(alpha, 1.0), "returns to full brightness");
}

#[test]
fn returning_between_frames_resumes_the_last_visible_brightness_and_size() {
    let start = Instant::now();
    let bounds = Rect::from_origin_size(Point::new(12.0, 80.0), Size::new(180.0, 36.0));
    let displayed = start + Duration::from_millis(7);
    let back = start + Duration::from_millis(15);
    let leaving = Highlight::default()
        .light(true, start, true)
        .light(false, start, false)
        .settle(displayed);
    let returning = leaving.light(true, back, false);
    assert_eq!(
        returning.paint(back, bounds),
        leaving.paint(displayed, bounds)
    );
}

#[test]
fn enabling_reduced_motion_finishes_an_opening_or_fade_immediately() {
    let start = Instant::now();
    let now = start + Duration::from_millis(40);
    let opening = Highlight::default().light(true, start, false);
    let held = opening.light(true, now, true);
    assert!(
        !held.running() && close(held.opacity(now), 1.0),
        "finish opening"
    );
    let fading = held.light(false, now, false);
    let later = now + Duration::from_millis(20);
    assert_eq!(
        fading.light(false, later, true),
        Highlight::default(),
        "finish fading"
    );
}

#[test]
fn moving_between_rows_releases_the_previous_surface_even_with_motion_disabled() {
    let theme = ArtisanTheme::resolved();
    let row = || {
        live::track(
            Container::new()
                .width(180.0)
                .height(40.0)
                .child(live::layer(Hover::Neutral, &theme, 6.0, false))
                .build(),
        )
    };
    let mut app = aqua::UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| Container::column().child(row()).child(row()).build())
        .unwrap();
    app.set_viewport(200.0, 160.0, 1.25);
    app.build_frame().unwrap();
    for (y, expected) in [
        (10.0, vec![1.0]),
        (55.0, vec![41.0]),
        (100.0, vec![]),
        (10.0, vec![1.0]),
        (120.0, vec![]),
    ] {
        app.handle_input(&InputEvent::PointerMove(PointerEvent {
            detail: aqua_core::PointerDetail::NOT_REPORTED,
            contact: 0,
            kind: PointerKind::Mouse,
            position: Point::new(30.0, y),
            buttons: 0,
        }));
        let frame = live::advance(&mut app, Instant::now(), true);
        assert!(!frame.animating, "no animation should remain at y={y}");
        app.build_frame().unwrap();
        let lit: Vec<_> = app
            .scene()
            .ordered()
            .filter_map(|(_, item)| {
                if let DisplayItem::Vector { bounds, .. } = item {
                    Some(bounds.y)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            lit, expected,
            "only the row under the pointer should paint at y={y}"
        );
    }
}

#[test]
fn opening_a_wide_row_paints_both_ends_before_it_reaches_full_height() {
    use aqua::render::lower::Lowering;
    use aqua_gpu_ref::{RefBackend, conformance::render};
    use aqua_protocol::GpuBackend;
    use aqua_ui::style::Style;

    let size = Size::new(320.0, 40.0);
    let now = Instant::now();
    let (opacity, transform) = Highlight::default().light(true, now, false).paint(
        now + Duration::from_millis(20),
        Rect::from_origin_size(Point::ZERO, size),
    );
    let layer = live::layer(Hover::Neutral, &ArtisanTheme::resolved(), 6.0, true)
        .style(Style::new().opacity(opacity).transform(transform));
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = aqua::UiApp::new(fonts.clone(), runs.clone());
    app.mount(|_| {
        Container::new()
            .width(size.w)
            .height(size.h)
            .child(layer)
            .build()
    })
    .unwrap();
    app.set_viewport(size.w, size.h, 1.0);
    app.build_frame().unwrap();
    let mut gpu = RefBackend::new();
    let frame = Lowering::new(fonts, runs)
        .lower(app.scene(), size, 1.0, gpu.capabilities().plan_limits())
        .unwrap();
    gpu.upload(frame.uploads).unwrap();
    let result = render(&mut gpu, &frame.plan).unwrap();
    let image = image::RgbaImage::from_raw(result.extent.width, result.extent.height, result.rgba8)
        .unwrap();
    let background = image.get_pixel(0, 0);
    let y = image.height() / 2;
    for x in [12, image.width() - 13] {
        assert_ne!(
            image.get_pixel(x, y),
            background,
            "the shortened outline should reach both ends"
        );
    }
    assert_eq!(
        image.get_pixel(image.width() / 2, 0),
        background,
        "the outline is still opening vertically"
    );
}
