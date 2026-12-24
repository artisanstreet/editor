use aqua::UiApp;
use aqua::images::{DecodedImage, ImageAssets};
use aqua_core::ImageRef;
use aqua_core::{CornerRadii, DisplayItem};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_aqua::frame::imprint;
use editor_aqua::ui::kit::Radius;
use editor_core::Artwork;

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the test reads the raw clip corners the display list carries"
)]
fn artwork_is_clipped_to_the_sheet_when_painting_in_encoded_srgb() {
    let assets = ImageAssets::default();
    let pixels = DecodedImage::from_rgba(1, 1, vec![255; 4]).unwrap();
    let image = ImageRef::from(assets.insert(pixels).expect("store the image"));
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.tree_mut().set_encoded_paint(true);
    app.mount(move |_| {
        Container::new()
            .width(400.0)
            .height(300.0)
            .child(imprint::layer(Artwork::CherryBlossom, image))
            .build()
    })
    .expect("mount the artwork");
    app.set_viewport(400.0, 300.0, 1.25);
    app.build_frame().expect("lay out the artwork");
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
fn resizing_keeps_the_paintings_at_the_edges_and_the_koi_in_opposite_corners() {
    for artwork in Artwork::ALL {
        check_placement(artwork);
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "the paintings are a few thousand pixels wide"
)]
fn check_placement(artwork: Artwork) {
    use aqua_core::{Size, image::ImagePlacement};
    let assets = ImageAssets::default();
    let pixels = image::load_from_memory(editor_aqua::ui::artwork::picture(artwork))
        .expect("decode the painting")
        .into_rgba8();
    let (width, height) = pixels.dimensions();
    let natural = Size::new(width as f32, height as f32);
    let pixels = DecodedImage::from_rgba(width, height, pixels.into_raw()).expect("a full image");
    let image = ImageRef::from(assets.insert(pixels).expect("store the image"));
    let mut app = UiApp::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        Container::new()
            .width(aqua_ui::style::Length::Pct(100.0))
            .height(aqua_ui::style::Length::Pct(100.0))
            .child(imprint::layer(artwork, image))
            .build()
    })
    .expect("mount the artwork");

    for (width, height) in [(1200.0, 760.0), (340.0, 800.0), (860.0, 360.0)] {
        app.set_viewport(width, height, 1.25);
        app.build_frame().expect("lay out the artwork");
        let scene = app.tree_mut().emit_scene();
        let mut paintings = scene.iter().filter_map(|(_, item)| {
            let DisplayItem::Image {
                bounds,
                fit,
                position,
                source,
                ..
            } = item
            else {
                return None;
            };
            Some(
                ImagePlacement::resolve(*bounds, natural, *fit, *position, *source)
                    .expect("a visible painting"),
            )
        });
        let first = paintings.next().expect("a painting");
        let bounds = first.destination;
        match artwork {
            Artwork::CherryBlossom | Artwork::Swallows | Artwork::Koi => {
                assert_eq!((bounds.x, bounds.y), (0.0, 0.0), "starts at the top left");
                assert!(bounds.bottom() < height / 2.0, "stays in the top half");
                assert!(bounds.right() < width, "leaves the right edge free");
                if artwork == Artwork::Koi {
                    let second = paintings.next().expect("a second painting");
                    assert!(
                        first.source.right() <= second.source.x,
                        "each koi has its own part of the picture"
                    );
                    assert!(
                        second.destination.y > height / 2.0,
                        "the second koi is in the bottom half"
                    );
                    assert!(
                        (second.destination.right() - width).abs() < 1.0,
                        "the second koi touches the right edge"
                    );
                    assert!(
                        (second.destination.bottom() - height).abs() < 1.0,
                        "the second koi touches the bottom edge"
                    );
                }
            }
            Artwork::Heron | Artwork::Jellyfish => {
                assert!(bounds.x > width / 2.0, "stays in the right half");
                assert!(bounds.y > 0.0, "leaves the top edge free");
                assert!(bounds.bottom() <= height, "ends inside the sheet");
            }
        }
        assert!(paintings.next().is_none(), "nothing else is painted");
    }
}
