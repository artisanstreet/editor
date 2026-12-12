use aqua_core::DisplayItem;
use aqua_ui::element::{Canvas, Element};
use editor_assets::{AssetId, Presentation};
use std::sync::Arc;

pub(crate) fn source_asset_glyph(id: AssetId, edge: f32, tint: aqua::style::Hsla) -> Element {
    let asset = editor_assets::get(id);
    let source: Arc<str> = asset.source.into();
    let tint = match asset.presentation {
        Presentation::Tinted => Some(tint),
        Presentation::FullColor => None,
    };
    svg_glyph(source, edge, tint)
}

pub(crate) fn svg_glyph(source: Arc<str>, edge: f32, tint: Option<aqua::style::Hsla>) -> Element {
    Canvas::new()
        .width(edge)
        .height(edge)
        .scroll_stable()
        .on_paint(move |bounds| {
            vec![DisplayItem::SvgMask {
                bounds,
                source: Arc::clone(&source),
                tint,
                opacity: 1.0,
            }]
        })
        .build()
}
