use super::Surface;
use crate::ui::kit::{Inset, Radius};
use crate::ui::theme::ArtisanTheme;
use aqua_core::{CornerRadii, Insets, Transform2D};
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};

pub const TURN_SHEET: &str = "turn-navigator-sheet";
const SHEET: Surface = Surface::Menu;

#[must_use]
pub fn build(theme: &ArtisanTheme, width: f32, progress: f32, children: Vec<Element>) -> Element {
    let gap = Inset::Edge.px();
    let pad = SHEET.padding_px();
    let hidden = 1.0 - progress.clamp(0.0, 1.0);
    let sheet = Container::column()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), Some(gap), Some(gap))
                .corners(CornerRadii {
                    bottom_left: Radius::Well.px(),
                    bottom_right: Radius::Well.px(),
                    ..CornerRadii::default()
                })
                .padding_insets(Insets::uniform(pad))
                .shadows(SHEET.elevation().shadows(theme))
                .background_paint(
                    super::Depth::Raised.paint(
                        theme,
                        super::Underlay::Card
                            .floating_fill(&crate::ui::chrome::card::Surfaces::of(theme)),
                    ),
                )
                .transform(Transform2D::translate(-width * hidden, 0.0)),
        )
        .children(children)
        .child(crate::ui::carved::face::Outline::of(theme).layer(Radius::Well.px()))
        .build()
        .with_key(TURN_SHEET);
    Container::column()
        .width((width - gap).max(0.0))
        .height(Length::Pct(100.0))
        .style(
            Style::new()
                .margin_insets(Insets {
                    left: gap,
                    ..Insets::default()
                })
                .clip(true)
                .corners(CornerRadii {
                    bottom_left: Radius::Well.px(),
                    ..CornerRadii::default()
                }),
        )
        .child(sheet)
        .build()
}
