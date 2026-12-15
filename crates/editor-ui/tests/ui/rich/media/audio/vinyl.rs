use super::*;

#[test]
fn pausing_freezes_the_label_and_resuming_continues_from_that_angle() {
    let now = Instant::now();
    let playing = Rotation::Upright.update(true, now);
    let paused = playing.update(false, now + REVOLUTION / 4);
    let later = now + Duration::from_secs(9);
    let resumed = paused.update(false, later).update(true, later);
    assert!((resumed.angle() - TAU / 4.0).abs() < 0.001);
    let stopped = resumed.update(false, later + REVOLUTION / 2);
    let three_quarters = 0.75 * TAU;
    assert!((stopped.angle() - three_quarters).abs() < 0.001);
}

#[test]
fn playback_keeps_the_record_centered_in_a_scrolled_conversation() {
    use aqua::render::lower::Lowering;
    use aqua_core::Size;
    use aqua_gpu_ref::{RefBackend, conformance::render};
    use aqua_protocol::GpuBackend;
    use aqua_text::{SharedFonts, SharedRuns};
    use aqua_ui::element::Scroll;

    let size = Size::new(96.0, 128.0);
    let theme = ArtisanTheme::resolved();
    let draw = |playing| {
        let fonts = SharedFonts::new();
        let runs = SharedRuns::new();
        let mut app = aqua::UiApp::new(fonts.clone(), runs.clone());
        app.mount(|_| {
            Scroll::new()
                .width(size.w)
                .height(size.h)
                .offset_xy((0.0, 48.0))
                .child(
                    Container::column()
                        .width(size.w)
                        .height(224.0)
                        .style(Style::new().flex_shrink(0.0).align(AlignItems::CENTER))
                        .child(Container::new().height(80.0).build())
                        .child(record(&theme, None, &Cell::default(), playing))
                        .build(),
                )
                .build()
        })
        .unwrap();
        app.set_viewport(size.w, size.h, 1.0);
        app.build_frame().unwrap();
        let mut gpu = RefBackend::new();
        let mut lowering = Lowering::new(fonts, runs);
        let mut frame = |time| {
            let lowered = lowering
                .at(time)
                .lower(app.scene(), size, 1.0, gpu.capabilities().plan_limits())
                .unwrap();
            gpu.upload(lowered.uploads).unwrap();
            let pixels = render(&mut gpu, &lowered.plan).unwrap();
            image::RgbaImage::from_raw(pixels.extent.width, pixels.extent.height, pixels.rgba8)
                .unwrap()
        };
        frame(aqua_protocol::Instant::ZERO);
        frame(aqua_protocol::Instant::ZERO + REVOLUTION / 4)
    };
    let idle = draw(false);
    let spinning = draw(true);
    for y in [44, 84] {
        assert_ne!(idle.get_pixel(48, y), idle.get_pixel(48, 0));
        assert_ne!(spinning.get_pixel(48, y), spinning.get_pixel(48, 0));
    }
    assert_ne!(idle, spinning);
}
