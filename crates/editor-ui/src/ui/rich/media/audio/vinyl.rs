use crate::ui::{
    asset::svg_glyph,
    carved::face::Outline,
    chrome::card::{hex, vertical},
    kit::{IconSize, Surface},
    media_frame::{MediaFrame, rounded_clip},
    motion::rotating,
    theme::ArtisanTheme,
};
use aqua::ImageHandle;
use aqua_core::{Point, Transform2D};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element},
    style::Style,
};
use editor_assets::AssetId;
use std::{
    cell::Cell,
    f32::consts::TAU,
    fmt::Write as _,
    sync::{Arc, LazyLock},
    time::Duration,
};
use web_time::Instant;

const EDGE: f32 = 64.0;
const LABEL: f32 = 28.0;
const REVOLUTION: Duration = Duration::from_millis(1800);

#[derive(Clone, Copy, Default)]
pub(super) enum Rotation {
    #[default]
    Upright,
    Playing {
        start: Instant,
        offset: f32,
    },
    Paused(f32),
}

impl Rotation {
    fn update(self, playing: bool, now: Instant) -> Self {
        match (self, playing) {
            (Self::Upright | Self::Paused(_), true) => Self::Playing {
                start: now,
                offset: self.angle(),
            },
            (Self::Playing { start, offset }, false) => {
                let elapsed = now.saturating_duration_since(start);
                Self::Paused(
                    (offset + TAU * elapsed.as_secs_f32() / REVOLUTION.as_secs_f32()) % TAU,
                )
            }
            (Self::Playing { .. }, true) | (Self::Upright | Self::Paused(_), false) => self,
        }
    }

    fn angle(self) -> f32 {
        match self {
            Self::Upright => 0.0,
            Self::Playing { offset, .. } | Self::Paused(offset) => offset,
        }
    }
}

static DISC: LazyLock<Arc<str>> = LazyLock::new(|| {
    let colors = &ArtisanTheme::resolved().colors;
    let black = hex(colors.black);
    let white = hex(colors.white);
    let mut grooves = String::new();
    for index in 0..16 {
        let radius = 31 + index * 2;
        let opacity = if index % 5 == 0 { ".24" } else { ".11" };
        write!(
            grooves,
            r#"<circle r="{radius}" stroke-opacity="{opacity}"/>"#
        )
        .expect("invariant: writing vinyl grooves to a string cannot fail");
    }
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-64 -64 128 128">
<defs>
<linearGradient id="rim" x1="0" y1="0" x2=".3" y2="1">
<stop stop-color="{white}" stop-opacity=".68"/><stop offset=".42" stop-color="{white}" stop-opacity=".20"/><stop offset="1" stop-color="{white}" stop-opacity=".05"/>
</linearGradient>
<linearGradient id="gloss" gradientTransform="rotate(-32 .5 .5)">
<stop stop-color="{white}" stop-opacity=".04"/><stop offset=".27" stop-color="{white}" stop-opacity=".085"/>
<stop offset=".39" stop-color="{white}" stop-opacity=".18"/><stop offset=".47" stop-color="{white}" stop-opacity=".37"/>
<stop offset=".53" stop-color="{white}" stop-opacity=".25"/><stop offset=".65" stop-color="{white}" stop-opacity=".08"/>
<stop offset=".84" stop-color="{white}" stop-opacity=".02"/><stop offset="1" stop-color="{white}" stop-opacity=".13"/>
</linearGradient>
<linearGradient id="reflection" gradientTransform="rotate(58 .5 .5)">
<stop stop-color="{white}" stop-opacity="0"/><stop offset=".36" stop-color="{white}" stop-opacity=".02"/>
<stop offset=".50" stop-color="{white}" stop-opacity=".14"/><stop offset=".6" stop-color="{white}" stop-opacity=".02"/>
<stop offset="1" stop-color="{white}" stop-opacity="0"/>
</linearGradient>
</defs>
<circle r="64" fill="{black}"/><circle r="63" fill="none" stroke="url(#rim)" stroke-width="2"/>
<circle r="61" fill="url(#gloss)"/><circle r="61" fill="url(#reflection)"/>
<g fill="none" stroke="{white}" stroke-width=".85">{grooves}</g>
<circle r="30" fill="{black}" fill-opacity=".76" stroke="{black}" stroke-width="2"/>
</svg>"#).into()
});

fn center() -> Style {
    Style::new()
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER)
        .flex_shrink(0.0)
}

fn label(theme: &ArtisanTheme, artwork: Option<ImageHandle>) -> Element {
    let colors = &theme.colors;
    let content = match artwork {
        Some(image) => MediaFrame::thumbnail(image),
        None => IconSize::Md.glyph(
            AssetId::ARTISAN_STARBURST,
            colors.white.to_reference_paint(),
        ),
    };
    Container::new()
        .width(LABEL)
        .height(LABEL)
        .radius(LABEL / 2.0)
        .style(
            center()
                .clip_path(rounded_clip(LABEL, LABEL, LABEL / 2.0))
                .background_paint(vertical(colors.action_top, colors.action_bottom)),
        )
        .child(content)
        .child(Outline::of(theme).layer(LABEL / 2.0))
        .build()
}

pub(super) fn record(
    theme: &ArtisanTheme,
    artwork: Option<ImageHandle>,
    rotation: &Cell<Rotation>,
    playing: bool,
) -> Element {
    let spinning = playing && !theme.reduced_motion();
    let turn = rotation.get().update(spinning, Instant::now());
    rotation.set(turn);
    let center_point = Point::new(EDGE / 2.0, EDGE / 2.0);
    let face = Container::new()
        .width(EDGE)
        .height(EDGE)
        .style(center().transform(Transform2D::rotate_about(center_point, turn.angle())))
        .child(
            svg_glyph(Arc::clone(&DISC), EDGE, None).style(Style::new().absolute_at(
                Some(0.0),
                Some(0.0),
                Some(0.0),
                Some(0.0),
            )),
        )
        .child(label(theme, artwork))
        .build();
    let spindle = Container::new()
        .width(3.0)
        .height(3.0)
        .radius(1.5)
        .style(
            Style::new()
                .absolute_at(Some(30.5), Some(30.5), None, None)
                .background(theme.colors.black.to_paint()),
        )
        .child(Outline::of(theme).layer(1.5))
        .build();
    Container::new()
        .width(EDGE)
        .height(EDGE)
        .radius(EDGE / 2.0)
        .style(center().shadows(Surface::Card.shadows(theme)))
        .child(rotating(face, EDGE, REVOLUTION, spinning))
        .child(spindle)
        .build()
        .exclude_from_hit_testing()
}

#[cfg(test)]
#[path = "../../../../../tests/ui/rich/media/audio/vinyl.rs"]
mod tests;
