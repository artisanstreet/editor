use std::{rc::Rc, time::Duration};

use aqua_core::{CursorIcon, Role, Transform2D};
use aqua_ui::element::{Button as UiButton, Container, Element, Key};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use web_time::Instant;

use super::button::{HEIGHT, focus};
use super::face::{Face, outline_layer};
use super::glyph::{Icon, glyph};
use super::{Carve, RADIUS_SM, tokens};
use crate::ui::chrome::glide::{CubicBezier, Glide, Transition};
use crate::ui::kit::control::pressable;
use crate::ui::theme::ArtisanTheme;

const SWAP: Transition = Transition {
    duration: Duration::from_millis(250),
    easing: CubicBezier::new(0.42, 0.0, 0.58, 1.0),
};
const BLUR: f32 = 2.0;
const START: f32 = 0.25;
const GLYPH: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Offered,
    Arriving(u64),
    Kept { used: bool, aimed: bool },
}

impl Stage {
    const fn weights(self) -> [f32; 4] {
        match self {
            Self::Offered => [1.0, 0.0, 0.0, 0.0],
            Self::Arriving(_) => [0.0, 1.0, 0.0, 0.0],
            Self::Kept { aimed: false, .. } => [0.0, 0.0, 1.0, 0.0],
            Self::Kept { aimed: true, .. } => [0.0, 0.0, 0.0, 1.0],
        }
    }

    const fn percent(self) -> u64 {
        match self {
            Self::Offered => 0,
            Self::Arriving(percent) => percent,
            Self::Kept { .. } => 100,
        }
    }

    const fn locked(self) -> bool {
        match self {
            Self::Offered | Self::Kept { .. } => false,
            Self::Arriving(_) => true,
        }
    }

    fn label(self, name: &str) -> String {
        match self {
            Self::Offered => format!("Download {name}"),
            Self::Arriving(percent) => format!("Downloading {name}, {percent}%"),
            Self::Kept { used: false, .. } => format!("Delete {name}"),
            Self::Kept { used: true, .. } => format!("Delete {name}, in use"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub offer: f32,
    pub percent: f32,
    pub check: f32,
    pub remove: f32,
}

impl Shown {
    #[must_use]
    pub const fn resting(stage: Stage) -> Self {
        let [offer, percent, check, remove] = stage.weights();
        Self {
            offer,
            percent,
            check,
            remove,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    glides: [Glide; 4],
    shown: Shown,
}

impl Turn {
    #[must_use]
    pub fn resting(stage: Stage) -> Self {
        Self {
            glides: stage.weights().map(Glide::Resting),
            shown: Shown::resting(stage),
        }
    }

    pub fn step(&mut self, stage: Stage, now: Instant, reduced: bool) -> bool {
        for (glide, weight) in self.glides.iter_mut().zip(stage.weights()) {
            let moved = (glide.target() - weight).abs() > f32::EPSILON;
            *glide = if moved || (reduced && glide.running()) {
                glide.retarget(weight, now, SWAP, reduced)
            } else {
                glide.settle(now)
            };
        }
        let [offer, percent, check, remove] = self.glides.map(|glide| glide.value(now, SWAP));
        let shown = Shown {
            offer,
            percent,
            check,
            remove,
        };
        let changed = self.shown != shown;
        self.shown = shown;
        changed
    }

    #[must_use]
    pub fn running(&self) -> bool {
        self.glides.iter().any(Glide::running)
    }

    #[must_use]
    pub const fn shown(&self) -> Shown {
        self.shown
    }
}

fn swapped(content: Element, visible: f32, key: &'static str) -> Element {
    let scale = (1.0 - START).mul_add(visible, START);
    let center = HEIGHT / 2.0;
    let mut style = Style::new()
        .absolute_at(Some(0.0), Some(0.0), None, None)
        .width(Length::Px(HEIGHT))
        .height(Length::Px(HEIGHT))
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER)
        .opacity(visible)
        .transform(
            Transform2D::translate(-center, -center)
                .then(Transform2D::scale(scale, scale))
                .then(Transform2D::translate(center, center)),
        );
    if visible < 0.99 {
        style = style.content_blur(BLUR * (1.0 - visible));
    }
    Container::new()
        .style(style)
        .child(content)
        .build()
        .with_key(key)
        .exclude_from_hit_testing()
}

#[must_use]
pub fn download_button(
    key: impl Into<Key>,
    theme: &ArtisanTheme,
    name: &str,
    stage: Stage,
    shown: Shown,
    on_aim: impl Fn(bool) + 'static,
    on_activate: impl Fn() + 'static,
) -> Element {
    let carve = Carve::of(theme);
    let blue = Container::new()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(Length::Px(RADIUS_SM))
                .shadows(carve.press())
                .opacity(shown.offer),
        )
        .child(Face::horizon(RADIUS_SM).layer())
        .build()
        .exclude_from_hit_testing();
    let percent = tokens::DESC
        .text(theme, carve.ink, format!("{}%", stage.percent()))
        .wrap(false)
        .build();
    let check = match stage {
        Stage::Kept { used: false, .. } => carve.ink_faint,
        Stage::Offered | Stage::Arriving(_) | Stage::Kept { used: true, .. } => carve.ink,
    };
    let mut button = UiButton::builder()
        .style(
            Style::new()
                .width(Length::Px(HEIGHT))
                .height(Length::Px(HEIGHT))
                .flex_shrink(0.0)
                .radius(Length::Px(RADIUS_SM))
                .shadows(carve.rest()),
        )
        .child(Face::secondary(&carve, RADIUS_SM, false).layer())
        .child(blue)
        .child(swapped(
            glyph(Icon::Download, GLYPH, super::white(1.0)),
            shown.offer,
            "download-offer",
        ))
        .child(swapped(percent, shown.percent, "download-percent"))
        .child(swapped(
            glyph(Icon::Check, GLYPH, check),
            shown.check,
            "download-check",
        ))
        .child(swapped(
            glyph(Icon::Close, GLYPH, carve.ink),
            shown.remove,
            "download-remove",
        ))
        .child(outline_layer(&carve, RADIUS_SM));
    if !stage.locked() {
        button = button.on_activate_event(move |_| on_activate());
    }
    let element = button
        .build()
        .with_key(key)
        .role(Role::Button)
        .aria_label(stage.label(name))
        .keyboard_activation()
        .disabled(stage.locked())
        .focusable(!stage.locked());
    let aim = Rc::new(on_aim);
    let focused = Rc::clone(&aim);
    let element = element
        .on_hover_change(move |inside| aim(inside))
        .on_focus_change(move |inside| focused(inside));
    if stage.locked() {
        element
    } else {
        pressable(
            element
                .cursor(CursorIcon::Pointer)
                .focus_visible_style(focus(theme))
                .hover_style(Style::new().opacity(0.96)),
            theme,
            tokens::BUTTON_PRESS,
        )
    }
}
