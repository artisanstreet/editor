use super::{ArtisanTheme, Lamp};
use aqua_core::DisplayItem;
use aqua_protocol::{
    Instant, Machine, RenderEvent, RenderInput, RuntimeInput, ShellEvent, WindowId,
};
use aqua_runtime::{RenderSide, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::{element::Container, motion::ReducedMotion};

fn frame(app: &mut Runtime, render: &mut RenderSide, seconds: f64) -> [f32; 2] {
    let presentation = Instant::from_secs_f64(seconds);
    let output = app.step(RuntimeInput::Shell(ShellEvent::Frame {
        window: WindowId::new(1).unwrap(),
        presentation,
    }));
    let presented = render.step(RenderInput {
        commands: output.render,
        feedback: Vec::new(),
        present_at: presentation,
    });
    for event in presented.events {
        if matches!(event, RenderEvent::Motion(_)) {
            app.step(RuntimeInput::Render(event));
        }
    }
    let mut brightness = [0.0; 2];
    let mut opacity = 1.0;
    for (_, item) in render.scene().ordered() {
        if let DisplayItem::PushOpacity(value) = item {
            opacity = *value;
        }
        if matches!(item, DisplayItem::PopOpacity) {
            opacity = 1.0;
        }
        if let DisplayItem::SvgMask {
            bounds,
            opacity: mask,
            ..
        } = item
        {
            let slot = usize::from(bounds.center().x > 80.0);
            brightness[slot] += opacity * mask;
        }
    }
    brightness
}

#[test]
fn switching_back_while_a_lamp_cools_relights_it_from_its_current_brightness() {
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    let mut render = RenderSide::new();
    app.set_viewport(160.0, 60.0, 1.0);
    let theme = ArtisanTheme::resolved();
    let (right, select_right) = app.scope().signal(false);
    app.mount_reactive((right,), move |(right,)| {
        let center = if right { 120.0 } else { 40.0 };
        Container::new()
            .width(160.0)
            .height(60.0)
            .child(Lamp::Top.layer(&theme, 0.0, center, right))
            .build()
    })
    .unwrap();

    let [full, _] = frame(&mut app, &mut render, 0.0);
    select_right.set(true);
    frame(&mut app, &mut render, 1.0);
    let [cooling, warming] = frame(&mut app, &mut render, 1.07);
    assert!(cooling > 0.0 && cooling < full);
    assert!(warming > 0.0 && warming < full);
    select_right.set(false);
    let [relit, dimmed] = frame(&mut app, &mut render, 1.07);
    assert!((relit - cooling).abs() < f32::EPSILON);
    assert!((dimmed - warming).abs() < f32::EPSILON);
    let [first, second] = frame(&mut app, &mut render, 1.12);
    assert!(first > cooling && second < warming);
    assert_eq!(frame(&mut app, &mut render, 2.0), [full, 0.0]);
    assert!(app.tree().exiting_nodes().is_empty());
    assert!(render.tracks().is_idle());

    app.host_mut()
        .motion_mut()
        .set_reduced_motion(ReducedMotion::Reduce, 2.0);
    select_right.set(true);
    assert_eq!(frame(&mut app, &mut render, 3.0), [0.0, full]);
    assert!(render.tracks().is_idle());
}
