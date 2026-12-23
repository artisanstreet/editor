use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};

use super::Carve;
use super::face::{Face, outline_layer};
use crate::ui::kit::Inset;

pub(crate) const SWITCH_WIDTH: f32 = 62.0;
pub(crate) const SWITCH_HEIGHT: f32 = 36.0;
pub(crate) const SWITCH_RADIUS: f32 = SWITCH_HEIGHT * 0.5;
const THUMB_INSET: f32 = Inset::Edge.px();
const THUMB: f32 = 2.0f32.mul_add(-THUMB_INSET, SWITCH_HEIGHT);
const TRAVEL: f32 = SWITCH_WIDTH - SWITCH_HEIGHT;

#[must_use]
pub fn sunken(carve: &Carve, radius: f32) -> Style {
    Style::new()
        .radius(Length::Px(radius))
        .background(carve.well.to_paint())
        .shadows(carve.inset())
}

#[must_use]
pub(crate) fn switch_track(carve: &Carve, checked: bool) -> Element {
    let radius = THUMB * 0.5;
    let (face, shadows) = if checked {
        let mut shadows = carve.rest();
        shadows.extend(carve.press());
        (Face::pill(radius), shadows)
    } else {
        (Face::thumb(carve, radius), carve.rest())
    };
    let left = THUMB_INSET + if checked { TRAVEL } else { 0.0 };
    let thumb = Container::new()
        .width(THUMB)
        .height(THUMB)
        .style(
            Style::new()
                .absolute_at(Some(left), Some(THUMB_INSET), None, None)
                .radius(Length::Px(radius))
                .shadows(shadows),
        )
        .child(face.layer())
        .child(outline_layer(carve, radius))
        .build()
        .exclude_from_hit_testing();
    Container::new()
        .width(SWITCH_WIDTH)
        .height(SWITCH_HEIGHT)
        .style(sunken(carve, SWITCH_RADIUS).flex_shrink(0.0))
        .child(thumb)
        .child(outline_layer(carve, SWITCH_RADIUS))
        .build()
}
