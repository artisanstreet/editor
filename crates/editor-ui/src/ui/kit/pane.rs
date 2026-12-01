use crate::ui::theme::{ArtisanTheme, Elevation};
use aqua::style::BackgroundPaint;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{HslaShadowLayer, Length, Style};

const LINE: f32 = 1.0;

#[must_use]
pub fn sheet(theme: &ArtisanTheme) -> Style {
    Style::new()
        .background_paint(BackgroundPaint::Solid(
            theme.colors.background.to_reference_paint(),
        ))
        .hsla_shadows(
            theme
                .elevation
                .drops(Elevation::Raised)
                .iter()
                .copied()
                .map(HslaShadowLayer::from)
                .collect(),
        )
}

#[must_use]
pub fn split(theme: &ArtisanTheme) -> Element {
    Container::new()
        .style(
            Style::new()
                .width(Length::Px(LINE))
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.line.to_reference_paint(),
                )),
        )
        .build()
}
