use aqua::UiApp;
use aqua::images::{DecodedImage, ImageAssets};
use aqua_core::{CornerRadii, DisplayItem};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_aqua::frame::imprint;
use editor_aqua::ui::kit::Radius;
use std::sync::Arc;

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test reads the raw clip corners the display list carries"
)]
fn artwork_is_clipped_to_the_sheet_when_painting_in_encoded_srgb() {
    let assets = ImageAssets::default();
    let pixels = DecodedImage::from_rgba(1, 1, vec![255; 4]).unwrap();
    let image = Arc::new(assets.insert(pixels).unwrap());
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.tree_mut().set_encoded_paint(true);
    app.mount(move |_| {
        Container::new()
            .width(400.0)
            .height(300.0)
            .child(imprint::layer(&image))
            .build()
    })
    .unwrap();
    app.set_viewport(400.0, 300.0, 1.25);
    app.build_frame().unwrap();
    let scene = app.tree_mut().emit_scene();
    assert!(scene.windows(2).any(|pair| matches!(
        pair,
        [
            (_, DisplayItem::PushRoundedClip { bounds, corners }),
            (_, DisplayItem::Image { bounds: artwork, .. })
        ] if bounds == artwork && corners == &CornerRadii::uniform(Radius::Shell.px())
    )));
}

#[test]
fn sidebar_motion_reveals_the_same_engraving_at_the_same_window_coordinates() {
    use aqua_core::image::ImagePlacement;
    use aqua_core::{Rect, Size};
    use editor_aqua::frame::imprint::engraving::Canvas;
    use editor_aqua::frame::sidebar::{COLLAPSED_WIDTH, OPEN_WIDTH};

    let assets = ImageAssets::default();
    let pixels = DecodedImage::from_rgba(1, 1, vec![255; 4]).unwrap();
    let image = Arc::new(assets.insert(pixels).unwrap());
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| imprint::layer(&image)).unwrap();
    app.set_viewport(1200.0, 760.0, 1.25);
    app.build_frame().unwrap();
    let scene = app.tree_mut().emit_scene();
    let (fit, position, source) = scene
        .iter()
        .find_map(|(_, item)| {
            if let DisplayItem::Image {
                fit,
                position,
                source,
                ..
            } = item
            {
                Some((*fit, *position, *source))
            } else {
                None
            }
        })
        .unwrap();
    let placement = |left| {
        let sheet = Rect::from_edges(left, 44.0, 1188.0, 748.0);
        let canvas = Canvas::of_sheet(sheet, 1.25).unwrap();
        let size = Size::new(
            f32::from(u16::try_from(canvas.width).unwrap()),
            f32::from(u16::try_from(canvas.height).unwrap()),
        );
        let placed = ImagePlacement::resolve(sheet, size, fit, position, source).unwrap();
        (canvas, placed.destination.right(), placed.destination.w)
    };
    let collapsed = placement(COLLAPSED_WIDTH);
    for left in [OPEN_WIDTH, 201.5, 110.0] {
        assert_eq!(placement(left), collapsed);
    }
}
