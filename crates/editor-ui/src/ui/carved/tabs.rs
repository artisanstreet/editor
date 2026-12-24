use crate::ui::kit::{Inset, bare_button};
use aqua_core::Role;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};

use super::face::{Face, outline_layer};
use super::glyph::{Icon, glyph};
use super::{Carve, RADIUS_MD, Type};
use crate::ui::theme::ArtisanTheme;

const WELL_HEIGHT: f32 = 36.0;
const GAP: f32 = Inset::Edge.px();
const HEIGHT: f32 = 2.0f32.mul_add(-GAP, WELL_HEIGHT);
const TAB_RADIUS: f32 = RADIUS_MD - GAP;
const MIN_WIDTH: f32 = 72.0;
const ICON_WIDTH: f32 = 36.0;
const PAD_X: f32 = 12.0;
const LABEL: Type = Type::sans(13.0, 20.0, 500);

#[must_use]
pub(crate) fn well(carve: &Carve) -> Style {
    Style::new()
        .padding(Length::Px(GAP))
        .radius(Length::Px(RADIUS_MD))
        .background(carve.well.to_paint())
        .shadows(carve.inset())
}

#[must_use]
pub fn selection(carve: &Carve, radius: f32, bounds: Style) -> Element {
    let mut shadows = carve.rest();
    shadows.extend(carve.press());
    Container::new()
        .style(bounds.radius(Length::Px(radius)).shadows(shadows))
        .child(Face::pill(radius).layer())
        .child(outline_layer(carve, radius))
        .build()
        .exclude_from_hit_testing()
}

#[derive(Debug)]
pub struct Tab {
    pub(crate) index: usize,
    pub(crate) label: String,
    pub(crate) glyph: Option<Icon>,
    pub(crate) chosen: bool,
    pub(crate) disabled: bool,
}

#[must_use]
pub(crate) fn tab(
    theme: &ArtisanTheme,
    carve: &Carve,
    tab: Tab,
    on_activate: Option<Box<dyn Fn()>>,
) -> Element {
    let ink = if tab.chosen {
        super::white(1.0)
    } else {
        carve.ink_dim
    };
    let content = tab.glyph.map_or_else(
        || {
            LABEL
                .text(theme, ink, tab.label.clone())
                .wrap(false)
                .build()
        },
        |icon| glyph(icon, 16.0, ink),
    );
    let width = if tab.glyph.is_some() {
        Style::new().width(Length::Px(ICON_WIDTH))
    } else {
        Style::new()
            .min_width(Length::Px(MIN_WIDTH))
            .padding_insets(aqua_core::Insets {
                left: PAD_X,
                right: PAD_X,
                top: 0.0,
                bottom: 0.0,
            })
    };
    let mut style = Style::new()
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER)
        .radius(Length::Px(TAB_RADIUS));
    style.merge(&width);
    let mut button = bare_button().height(HEIGHT).style(style);
    if tab.chosen {
        button = button.child(selection(
            carve,
            TAB_RADIUS,
            Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)),
        ));
    }
    button = button.child(content);
    if tab.disabled {
        button = button.opacity(0.5);
    }
    if let Some(handler) = on_activate {
        button = button.on_activate(handler);
    }
    let mut item = button
        .build()
        .with_key(tab.index)
        .role(Role::RadioButton)
        .aria_label(tab.label)
        .aria_checked(tab.chosen)
        .focusable(false)
        .disabled(tab.disabled);
    if tab.chosen {
        item = item.aria_active_descendant();
    }
    if !tab.disabled {
        item = item.cursor(aqua_core::CursorIcon::Pointer);
    }
    item
}
