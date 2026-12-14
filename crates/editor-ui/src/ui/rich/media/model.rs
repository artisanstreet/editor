mod view;
pub(crate) use view::{ModelServices, ModelState};

use super::SizeHint;
use crate::ui::kit::TextRole;
use crate::ui::media::{
    color,
    model::{Format, Up, srgb_to_linear},
    source::MediaSource,
};
use glam::Vec3;
use serde::Deserialize;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Shading {
    #[default]
    Shaded,
    Wireframe,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "Spec")]
pub(crate) struct ModelBlock {
    src: MediaSource,
    name: Option<String>,
    format: Option<Format>,
    up: Option<Up>,
    color: Option<Vec3>,
    shading: Shading,
    yaw: Option<f32>,
    pitch: Option<f32>,
    hint: SizeHint,
}

#[derive(Debug, Deserialize)]
struct Spec {
    src: MediaSource,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    format: Option<Format>,
    #[serde(default)]
    up: Option<Up>,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    shading: Shading,
    #[serde(default)]
    yaw: Option<f32>,
    #[serde(default)]
    pitch: Option<f32>,
    #[serde(flatten)]
    hint: SizeHint,
}

impl TryFrom<Spec> for ModelBlock {
    type Error = String;

    fn try_from(spec: Spec) -> Result<Self, String> {
        let src = spec.src;
        if src.is_empty() {
            return Err("a model needs a `src`".to_owned());
        }
        let color = match spec.color.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(text) => {
                let parsed = color::parse(text)
                    .ok_or_else(|| format!("`{text}` is not a CSS color"))?
                    .clipped();
                #[expect(clippy::cast_possible_truncation, reason = "channels are 0..=1")]
                let channel = |value: f64| srgb_to_linear(value.clamp(0.0, 1.0) as f32);
                Some(Vec3::new(
                    channel(parsed.r),
                    channel(parsed.g),
                    channel(parsed.b),
                ))
            }
        };
        let finite = |angle: Option<f32>| angle.filter(|angle| angle.is_finite());
        Ok(Self {
            src,
            name: spec
                .name
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty()),
            format: spec.format,
            up: spec.up,
            color,
            shading: spec.shading,
            yaw: finite(spec.yaw),
            pitch: finite(spec.pitch),
            hint: spec.hint,
        })
    }
}

impl ModelBlock {
    pub(crate) fn resident_bytes(&self) -> usize {
        size_of::<Self>()
            + self.src.resident_bytes()
            + crate::ui::rich::kit::retained_optional(self.name.as_ref())
    }
    fn display_name(&self) -> String {
        self.name.clone().unwrap_or_else(|| {
            self.src
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty() && !self.src.starts_with("data:"))
                .unwrap_or("Model")
                .to_owned()
        })
    }
}

pub(crate) fn services(
    id: &str,
    theme: &crate::ui::theme::ArtisanTheme,
    assets: crate::ui::media::model::load::ModelAssets,
    capability: Rc<dyn Fn() -> Option<crate::ui::media::model::load::RendererCapability>>,
    effect: Rc<dyn Fn(crate::ui::media::preview::Effect)>,
    invalidate: Rc<dyn Fn()>,
) -> ModelServices {
    use crate::ui::kit::{Media, Space, Spaced, Surface};
    use aqua::style::BackgroundPaint;
    use aqua_ui::{
        element::{Element, ui},
        style::{Length, Style},
    };
    let theme = *theme;
    let reset_id = format!("{id}-reset");
    let frame = Rc::new(
        move |content: Element, width: f32, aspect: f32, reset: Option<Rc<dyn Fn()>>| {
            let mut layers = vec![content];
            if let Some(reset) = reset {
                layers.push(crate::ui::media::preview::frame_button(
                    &theme,
                    &reset_id,
                    editor_assets::AssetId::TABLER_ARROW_BACK_UP,
                    "Reset view",
                    Space::S12,
                    move || reset(),
                ));
            }
            Surface::Media(Media::Frame).build(&theme, layers).style(
                Style::new()
                    .width(Length::Px(width))
                    .height(Length::Px(width / aspect)),
            )
        },
    );
    let placeholder_id = id.to_owned();
    let placeholder = Rc::new(move |problem: Option<&editor_core::Problem>| {
        let content = ui::Container::column()
            .spaced(Space::S4)
            .padded(Space::S12)
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .style(
                Style::new()
                    .align(aqua_ui::AlignItems::CENTER)
                    .justify(aqua_ui::JustifyContent::CENTER)
                    .background_paint(BackgroundPaint::Solid(
                        theme.colors.surface.to_reference_paint(),
                    )),
            );
        match problem {
            Some(problem) => content
                .child(
                    crate::ui::kit::ProblemNotice::new(
                        format!("{placeholder_id}-problem"),
                        theme,
                        problem,
                    )
                    .build(),
                )
                .build(),
            None => content
                .child(
                    ui::Text::new("Loading model…".to_owned())
                        .text_style(TextRole::Label.style(&theme))
                        .hsl_color(theme.colors.text_muted.to_reference_text_color())
                        .wrap(false)
                        .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
                        .build(),
                )
                .build(),
        }
    });
    let copy = Rc::new(move |position, path: &str| {
        effect(crate::ui::media::preview::Effect::ShowCopyMenu(
            crate::ui::rich::actions::ShowCopyMenu {
                position,
                entries: vec![crate::ui::rich::actions::CopyEntry::primary(
                    "Copy Model Path",
                    path.to_owned(),
                )],
            },
        ));
    });
    ModelServices {
        assets,
        capability,
        frame,
        placeholder,
        copy,
        focus_ring: crate::ui::kit::control::focus_ring(&theme),
        invalidate,
    }
}
