use aqua::UiApp;
use aqua::images::{DecodedImage, ImageAssets};
use aqua_core::ImageRef;
use aqua_core::{CornerRadii, DisplayItem};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_aqua::frame::imprint;
use editor_aqua::ui::kit::Radius;

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test reads the raw clip corners the display list carries"
)]
fn artwork_is_clipped_to_the_sheet_when_painting_in_encoded_srgb() {
    let assets = ImageAssets::default();
    let pixels = DecodedImage::from_rgba(1, 1, vec![255; 4]).unwrap();
    let image = ImageRef::from(assets.insert(pixels).unwrap());
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.tree_mut().set_encoded_paint(true);
    app.mount(move |_| {
        Container::new()
            .width(400.0)
            .height(300.0)
            .child(imprint::layer(image.clone()))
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
fn resizing_the_sheet_keeps_the_branch_in_the_upper_left_and_clear_of_the_composer() {
    use aqua_core::{Size, image::ImagePlacement};

    let assets = ImageAssets::default();
    let pixels = DecodedImage::from_rgba(3, 2, vec![255; 24]).unwrap();
    let image = ImageRef::from(assets.insert(pixels).unwrap());
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        Container::new()
            .width(aqua_ui::style::Length::Pct(100.0))
            .height(aqua_ui::style::Length::Pct(100.0))
            .child(imprint::layer(image.clone()))
            .build()
    })
    .unwrap();

    for (width, height) in [(1200.0, 760.0), (340.0, 800.0), (860.0, 360.0)] {
        app.set_viewport(width, height, 1.25);
        app.build_frame().unwrap();
        let scene = app.tree_mut().emit_scene();
        let branch = scene
            .iter()
            .find_map(|(_, item)| {
                if let DisplayItem::Image {
                    bounds,
                    fit,
                    position,
                    source,
                    ..
                } = item
                {
                    Some(
                        ImagePlacement::resolve(
                            *bounds,
                            Size::new(3.0, 2.0),
                            *fit,
                            *position,
                            *source,
                        )
                        .unwrap()
                        .destination,
                    )
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!((branch.x, branch.y), (0.0, 0.0));
        assert!(branch.bottom() < height / 2.0);
        assert!(branch.right() < width);
    }
}
