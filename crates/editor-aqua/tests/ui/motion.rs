use aqua::{UiApp, prelude::DisplayItem};
use aqua_core::{CornerRadii, Insets, Oklch, Rect};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::{Canvas, Container};
use editor_aqua::ui::motion::{WorkingPulse, spinning};

#[test]
fn working_pulse_keeps_mount_clock_and_reduced_motion_removes_scope() {
    let pulse = WorkingPulse::default();
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        Container::new()
            .width(50.0)
            .height(50.0)
            .child(pulse.wrap(Container::new().width(6.0).height(6.0).build(), false))
            .build()
    })
    .unwrap();
    app.set_viewport(50.0, 50.0, 1.0);
    app.build_frame().unwrap();
    let scene = |app: &mut UiApp| {
        app.tree_mut()
            .emit_scene()
            .into_iter()
            .map(|(_, item)| item)
            .collect::<Vec<_>>()
    };
    let first = scene(&mut app);
    let start = first
        .iter()
        .find_map(|item| {
            if let DisplayItem::PushQuadPulse(pulse) = item {
                Some(pulse.start_ms)
            } else {
                None
            }
        })
        .unwrap();
    let end = first
        .iter()
        .position(|item| matches!(item, DisplayItem::PopQuadPulse))
        .unwrap();
    let begin = first
        .iter()
        .position(|item| matches!(item, DisplayItem::PushQuadPulse(_)))
        .unwrap();
    assert!(begin < end);
    let second = scene(&mut app);
    assert!(
        second.iter().any(
            |item| matches!(item, DisplayItem::PushQuadPulse(pulse) if pulse.start_ms == start)
        )
    );
    let mut reduced = UiApp::new(SharedFonts::new(), SharedRuns::new());
    reduced
        .mount(|_| {
            Container::new()
                .width(50.0)
                .height(50.0)
                .child(pulse.wrap(Container::new().width(6.0).height(6.0).build(), true))
                .build()
        })
        .unwrap();
    reduced.set_viewport(50.0, 50.0, 1.0);
    reduced.build_frame().unwrap();
    assert!(!scene(&mut reduced).iter().any(|item| matches!(
        item,
        DisplayItem::PushQuadPulse(_) | DisplayItem::PopQuadPulse
    )));
}

fn spinner_scene(reduced_motion: bool) -> Vec<DisplayItem> {
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        let glyph = Canvas::new()
            .width(24.0)
            .height(24.0)
            .on_paint(|bounds| {
                vec![DisplayItem::Quad {
                    bounds,
                    corners: CornerRadii::uniform(0.0),
                    fill: Oklch::WHITE,
                    border_widths: Insets::uniform(0.0),
                    border_color: Oklch::TRANSPARENT,
                    dashed: false,
                }]
            })
            .build();
        Container::new()
            .width(200.0)
            .height(60.0)
            .child(Container::new().width(120.0).height(60.0).build())
            .child(spinning(glyph, 24.0, reduced_motion))
            .build()
    })
    .unwrap();
    app.set_viewport(200.0, 60.0, 1.0);
    app.build_frame().unwrap();
    app.tree_mut()
        .emit_scene()
        .into_iter()
        .map(|(_, item)| item)
        .collect()
}

fn glyph_bounds(items: &[DisplayItem]) -> Rect {
    items
        .iter()
        .find_map(|item| match item {
            DisplayItem::Quad { bounds, .. } if bounds.w == 24.0 => Some(*bounds),
            _ => None,
        })
        .expect("the glyph paints a 24 px box")
}

#[test]
fn a_spinner_turns_about_its_own_centre_and_holds_still_under_reduced_motion() {
    let turning = spinner_scene(false);
    let glyph = glyph_bounds(&turning);
    let push = turning
        .iter()
        .position(|item| matches!(item, DisplayItem::PushSpin(_)))
        .expect("a spinning glyph opens a spin scope");
    let pop = turning
        .iter()
        .position(|item| matches!(item, DisplayItem::PopSpin))
        .expect("the spin scope closes");
    let painted = turning
        .iter()
        .position(|item| matches!(item, DisplayItem::Quad { bounds, .. } if bounds.w == 24.0))
        .expect("the glyph is painted");
    assert!(
        push < painted && painted < pop,
        "the glyph turns inside the scope"
    );
    let DisplayItem::PushSpin(spin) = turning[push] else {
        unreachable!("position found a spin push");
    };
    assert_eq!(
        spin.center,
        glyph.center(),
        "the spinner turns about its own centre"
    );

    let still = spinner_scene(true);
    assert_eq!(
        glyph_bounds(&still),
        glyph,
        "reduced motion keeps the layout"
    );
    assert!(
        !still
            .iter()
            .any(|item| matches!(item, DisplayItem::PushSpin(_) | DisplayItem::PopSpin))
    );
}
