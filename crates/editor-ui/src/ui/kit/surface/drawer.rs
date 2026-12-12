use super::Surface;
use crate::ui::kit::Radius;
use crate::ui::theme::ArtisanTheme;
use aqua_core::{CornerRadii, Insets, Transform2D};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};

pub const TURN_SHEET: &str = "turn-navigator-sheet";
const SHEET: Surface = Surface::Menu;

#[must_use]
pub fn build(theme: &ArtisanTheme, width: f32, progress: f32, children: Vec<Element>) -> Element {
    let tuck = Radius::Shell.px();
    let pad = SHEET.padding_px();
    let hidden = 1.0 - progress.clamp(0.0, 1.0);
    let sheet = Container::column()
        .style(
            Style::new()
                .absolute_at(Some(-tuck), Some(0.0), None, Some(0.0))
                .width(Length::Px(width + tuck))
                .padding_insets(Insets {
                    left: pad + tuck,
                    top: pad,
                    right: pad,
                    bottom: pad,
                })
                .background_paint(aqua_core::BackgroundPaint::Solid(
                    crate::ui::chrome::card::Surfaces::of(theme)
                        .inner
                        .to_reference_paint(),
                ))
                .transform(Transform2D::translate(-width * hidden, 0.0)),
        )
        .children(children)
        .build()
        .with_key(TURN_SHEET);
    Container::column()
        .width(width)
        .height(Length::Pct(100.0))
        .style(Style::new().clip(true).corners(CornerRadii {
            bottom_left: tuck,
            ..CornerRadii::default()
        }))
        .child(sheet)
        .build()
}
