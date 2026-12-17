use crate::ui::kit::bare_button;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use aqua::gpu::{FragmentShader, ReferenceShader};
use aqua_core::{DisplayItem, Role, Transform2D};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Canvas, Container, Element, Key},
    style::{Length, Style},
};
use editor_assets::AssetId;

use super::{
    kit::{
        Finish, IconButton, IconButtonSize, IconSize, Space, Spaced, TextRole,
        control::icon_button::CORNER_INSET,
    },
    media_frame::MediaFrame,
    motion::smooth_out,
    theme::ArtisanTheme,
};

const PREPARING_BLUR: f32 = 10.0;
const SHAKE: Duration = Duration::from_millis(280);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Readiness {
    #[default]
    Ready,
    Preparing,
    Waiting,
}

pub struct AttachmentTile {
    id: Key,
    theme: ArtisanTheme,
    label: String,
    image: Option<aqua::ImageHandle>,
    glyph: Option<AssetId>,
    error: Option<editor_core::Problem>,
    reveal_elapsed: Option<Duration>,
    readiness: Readiness,
    shake_elapsed: Option<Duration>,
    reduced_motion: bool,
    removable: bool,
    remove: Option<Rc<dyn Fn()>>,
    retry: Option<Rc<dyn Fn()>>,
    activate: Option<Rc<dyn Fn()>>,
}

impl std::fmt::Debug for AttachmentTile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentTile").finish_non_exhaustive()
    }
}

impl AttachmentTile {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the attachment tile stores this theme copy and paints from it when built"
    )]
    pub fn new(id: impl Into<Key>, theme: ArtisanTheme, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            theme,
            label: label.into(),
            image: None,
            glyph: None,
            error: None,
            reveal_elapsed: None,
            readiness: Readiness::Ready,
            shake_elapsed: None,
            reduced_motion: false,
            removable: true,
            remove: None,
            retry: None,
            activate: None,
        }
    }
    #[must_use]
    pub fn preview(mut self, image: Option<aqua::ImageHandle>, elapsed: Option<Duration>) -> Self {
        self.image = image;
        self.reveal_elapsed = elapsed;
        self
    }
    #[must_use]
    pub const fn file(mut self, glyph: AssetId) -> Self {
        self.glyph = Some(glyph);
        self
    }
    #[must_use]
    pub const fn readiness(mut self, readiness: Readiness) -> Self {
        self.readiness = readiness;
        self
    }
    #[must_use]
    pub fn error(mut self, error: Option<editor_core::Problem>) -> Self {
        self.error = error;
        self
    }
    #[must_use]
    pub const fn shaking(mut self, elapsed: Option<Duration>) -> Self {
        self.shake_elapsed = elapsed;
        self
    }
    #[must_use]
    pub const fn reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }
    #[must_use]
    pub const fn removable(mut self, removable: bool) -> Self {
        self.removable = removable;
        self
    }
    #[must_use]
    pub fn on_remove(mut self, action: impl Fn() + 'static) -> Self {
        self.remove = Some(Rc::new(action));
        self
    }
    #[must_use]
    pub fn on_retry(mut self, action: impl Fn() + 'static) -> Self {
        self.retry = Some(Rc::new(action));
        self
    }
    #[must_use]
    pub fn on_activate(mut self, action: impl Fn() + 'static) -> Self {
        self.activate = Some(Rc::new(action));
        self
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one attachment tile build with its thumbnail, label and controls"
    )]
    pub fn build(self) -> Element {
        let theme = self.theme;
        let failed = self.error.is_some();
        let caption = |words: String, color: crate::ui::theme::Oklch| {
            TextRole::Caption
                .text(&theme, words)
                .hsl_color(color.to_reference_text_color())
        };
        let content = if let Some(error) = self.error {
            let mut description = error.headline().to_owned();
            if let Some(detail) = error.detail() {
                description.push('\n');
                description.push_str(detail);
            }
            let message = Container::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER),
                )
                .child(
                    caption("Failed".to_owned(), theme.colors.destructive_text)
                        .build()
                        .aria_label(description.clone()),
                )
                .build();
            super::kit::problem::with_details(&theme, message, description)
        } else if let Some(image) = self.image.clone() {
            let blur = if self.readiness != Readiness::Ready {
                PREPARING_BLUR
            } else if !self.reduced_motion {
                self.reveal_elapsed.map_or(0.0, |elapsed| {
                    PREPARING_BLUR * (1.0 - smooth_out((elapsed.as_secs_f32() / 0.35).min(1.0)))
                })
            } else {
                0.0
            };
            let mut image = MediaFrame::thumbnail(image);
            if blur > 0.0 {
                image = image.style(Style::new().content_blur(blur));
            }
            image
        } else if let Some(glyph) = self.glyph {
            Container::column()
                .spaced(Space::S4)
                .padded(Space::S6)
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .style(
                    Style::new()
                        .align(AlignItems::CENTER)
                        .justify(JustifyContent::CENTER),
                )
                .child(IconSize::Lg.glyph(glyph, theme.colors.text_muted.to_reference_paint()))
                .child(
                    caption(self.label.clone(), theme.colors.text)
                        .style(Style::new().text_wrap(false))
                        .build(),
                )
                .build()
        } else {
            MediaFrame::placeholder(&theme)
        };
        let mut layers = Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0));
        if let Some(action) = self.activate.filter(|_| self.image.is_some()) {
            let button = bare_button()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .on_activate(move || action())
                .child(content)
                .build()
                .aria_label(format!("Open {} preview", self.label));
            layers = layers.child(button);
        } else {
            layers = layers.child(content);
        }
        if self.readiness == Readiness::Waiting && !failed {
            layers = layers.child(waiting_shimmer(&self.label, self.reduced_motion));
        }
        let radius = MediaFrame::thumb_inner_radius();
        if let Some(action) = self.retry {
            let retry = IconButton::new(
                "retry",
                theme,
                AssetId::TABLER_REFRESH,
                "Load the image preview again",
                IconButtonSize::Sm,
                Finish::Plain,
            )
            .nested(radius, CORNER_INSET)
            .on_activate(move |_| action())
            .build()
            .style(Style::new().absolute_at(
                Some(CORNER_INSET),
                None,
                None,
                Some(CORNER_INSET),
            ));
            layers = layers.child(retry);
        }
        if let Some(action) = self.remove {
            let label = if self.glyph.is_some() {
                "Remove file"
            } else {
                "Remove image"
            };
            let remove = IconButton::corner_close("remove", theme, label, radius)
                .disabled(!self.removable)
                .on_activate(move |_| action())
                .build()
                .style(Style::new().absolute_at(
                    None,
                    Some(CORNER_INSET),
                    Some(CORNER_INSET),
                    None,
                ));
            layers = layers.child(remove);
        }
        let mut element = MediaFrame::attachment(self.id, theme, layers.build())
            .error(failed)
            .build();
        if !self.reduced_motion
            && let Some(elapsed) = self.shake_elapsed.filter(|elapsed| *elapsed < SHAKE)
        {
            element = element
                .style(Style::new().transform(Transform2D::translate(shake_offset(elapsed), 0.0)));
        }
        element
    }
}

fn waiting_shimmer(label: &str, reduced_motion: bool) -> Element {
    static SHIMMER: LazyLock<Arc<FragmentShader>> = LazyLock::new(|| {
        Arc::new(FragmentShader::precompiled(
            "attachment_shimmer",
            aqua::include_shader!("attachment_shimmer"),
            Some(ReferenceShader(shimmer_pixel)),
        ))
    });
    let start = if reduced_motion { 0.5 } else { -0.2 };
    let sweep = Arc::from([start, 1.75, 2.0, 0.18]);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_paint(move |bounds| {
            vec![DisplayItem::Shader {
                bounds,
                program: Arc::clone(&SHIMMER),
                parameters: Arc::clone(&sweep),
                animated: !reduced_motion,
            }]
        })
        .build()
        .role(Role::ProgressIndicator)
        .aria_label(format!("Preparing {label}"))
        .exclude_from_hit_testing()
        .debug_selector("attachment-waiting")
}

fn shimmer_pixel(parameters: &[f32], [x, y]: [f32; 2]) -> [f32; 4] {
    let [_, _, time, _, start, travel, period, radius] = *parameters else {
        unreachable!("attachment shimmer needs the frame and sweep parameters");
    };
    let center = travel.mul_add((time / period).fract(), start);
    let position = (x + 1.0 - y) * 0.5;
    let t = (1.0 - (position - center).abs() / radius).max(0.0);
    let light = t * t * 2.0_f32.mul_add(-t, 3.0);
    let white = 0.24 * light;
    [white, white, white, light.mul_add(0.15, 0.09)]
}

fn shake_offset(elapsed: Duration) -> f32 {
    let stops: [(f32, f32); 5] = [
        (0.0, 0.0),
        (80.0 / 280.0, 6.0),
        (160.0 / 280.0, -6.0),
        (220.0 / 280.0, 4.0),
        (1.0, 0.0),
    ];
    let progress = (elapsed.as_secs_f32() / SHAKE.as_secs_f32()).clamp(0.0, 1.0);
    stops
        .windows(2)
        .find(|leg| progress <= leg[1].0)
        .map_or(0.0, |leg| {
            let ((start, from), (end, to)) = (leg[0], leg[1]);
            (to - from).mul_add(smooth_out((progress - start) / (end - start)), from)
        })
}
