use super::Carve;
use crate::ui::{
    chrome::card::{POLAR_BLUE, POLAR_HAZE, POLAR_NAVY, POLAR_SKY, hex},
    motion::MotionDuration::{self, Fast, Medium, Quick},
    theme::ArtisanTheme,
};
use aqua_core::DisplayItem;
use aqua_ui::{
    element::{Canvas, Element},
    motion::{Easing, Motion, Presence},
    style::Style,
};
use std::{fmt::Display, sync::Arc};

#[derive(Debug)]
pub enum Lamp {
    Left,
    Top,
}

impl Lamp {
    #[must_use]
    pub fn layer(
        self,
        theme: &ArtisanTheme,
        inset: f32,
        center: f32,
        key: impl Display,
    ) -> Element {
        let (width, height, left, top, transform) = match self {
            Self::Left => (44.0, 42.0, inset, center - 21.0, "translate(0 0)"),
            Self::Top => (
                42.0,
                44.0,
                center - 21.0,
                inset,
                "translate(42 0) rotate(90)",
            ),
        };
        let colors = if theme.colors.mode.is_dark() {
            [Carve::of(theme).ink; 4]
        } else {
            [POLAR_NAVY, POLAR_BLUE, POLAR_SKY, POLAR_HAZE]
        };
        let [navy, blue, sky, haze] = colors.map(hex);
        let glow = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}">
  <defs>
    <linearGradient id="g" x1="0" y1="0" x2="44" y2="0" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="{blue}" stop-opacity="0.34"/>
      <stop offset="0.28" stop-color="{sky}" stop-opacity="0.11"/>
      <stop offset="0.55" stop-color="{haze}" stop-opacity="0.022"/>
      <stop offset="0.78" stop-color="{haze}" stop-opacity="0"/>
    </linearGradient>
    <radialGradient id="m" gradientUnits="userSpaceOnUse" cx="14.08" cy="21" r="30.8" gradientTransform="translate(14.08 21) scale(1 0.6545) translate(-14.08 -21)">
      <stop offset="0" stop-color="#fff" stop-opacity="1"/>
      <stop offset="0.42" stop-color="#fff" stop-opacity="0.5"/>
      <stop offset="0.68" stop-color="#fff" stop-opacity="0.1"/>
      <stop offset="0.88" stop-color="#fff" stop-opacity="0"/>
    </radialGradient>
    <mask id="k" maskUnits="userSpaceOnUse" x="0" y="0" width="44" height="42"><rect width="44" height="42" fill="url(#m)"/></mask>
    <filter id="b" x="-10" y="-10" width="64" height="62" filterUnits="userSpaceOnUse"><feGaussianBlur stdDeviation="2.5"/></filter>
  </defs>
  <g transform="{transform}">
    <g mask="url(#k)"><rect width="44" height="42" fill="url(#g)" filter="url(#b)"/></g>
  </g>
</svg>"##
        );
        let filament = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}">
  <defs>
    <linearGradient id="v" x1="0" y1="12" x2="0" y2="30" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="{navy}" stop-opacity="0"/>
      <stop offset="0.5" stop-color="{blue}" stop-opacity="0.55"/>
      <stop offset="1" stop-color="{navy}" stop-opacity="0"/>
    </linearGradient>
  </defs>
  <g transform="{transform}">
    <rect x="0" y="12" width="1.5" height="18" rx="0.75" fill="url(#v)"/>
  </g>
</svg>"#
        );
        let fade = |duration: MotionDuration| {
            Motion::tween(duration.as_duration().as_secs_f64(), Easing::EaseOut)
        };
        let layer = |part: &str, source: Arc<str>, on: MotionDuration, off: MotionDuration| {
            Canvas::new()
                .width(width)
                .height(height)
                .style(Style::new().absolute_at(Some(left), Some(top), None, None))
                .presence(Presence::new().enter(fade(on)).exit(fade(off)))
                .scroll_stable()
                .on_paint(move |bounds| {
                    vec![DisplayItem::SvgMask {
                        bounds,
                        source: Arc::clone(&source),
                        tint: None,
                        opacity: 1.0,
                    }]
                })
                .build()
                .with_key(format!("lamp-{key}-{part}"))
                .exclude_from_hit_testing()
        };
        Element::fragment(vec![
            layer("glow", glow.into(), Fast, Fast),
            layer("filament", filament.into(), Quick, Medium),
        ])
    }
}

#[cfg(test)]
#[path = "../../../tests/ui/carved/lamp.rs"]
mod tests;
