use aqua::UiApp;
use aqua::images::{DecodedImage, ImageAssets};
use aqua_core::{CornerRadii, DisplayItem};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::element::Container;
use editor_aqua::frame::imprint;
use editor_aqua::ui::kit::Radius;
use std::sync::Arc;

#[test]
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
