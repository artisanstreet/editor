use std::rc::Rc;
use std::time::Duration;

use aqua_core::{BackgroundPaint, Transform2D, scene::QuadPulse};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Button as UiButton, Container, Element, Key},
    style::{Length, Style},
};
use editor_assets::AssetId;

use super::{
    kit::{
        Finish, IconButton, IconButtonSize, IconSize, Space, Spaced, TextRole,
        control::icon_button::CORNER_INSET,
    },
    media_frame::MediaFrame,
    motion::{pulsing, smooth_out},
    theme::ArtisanTheme,
};

const PREPARING_BLUR: f32 = 10.0;
const SHAKE: Duration = Duration::from_millis(280);
const WAITING_DOT: f32 = 5.0;
const WAITING_PERIOD_MS: u32 = 1_200;
const WAITING_STAGGER_MS: u32 = 200;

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
            Container::new().build()
        };
        let mut layers = Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0));
        if let Some(action) = self.activate.filter(|_| self.image.is_some()) {
            let button = UiButton::builder()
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
            layers = layers.child(waiting_dots(&theme, self.reduced_motion));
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

fn waiting_dots(theme: &ArtisanTheme, reduced_motion: bool) -> Element {
    let dot = |index: u32| {
        let dot = Container::new()
            .width(Length::Px(WAITING_DOT))
            .height(Length::Px(WAITING_DOT))
            .style(
                Style::new()
                    .radius(Length::Px(WAITING_DOT / 2.0))
                    .background_paint(BackgroundPaint::Solid(
                        theme.colors.white.to_reference_paint(),
                    )),
            )
            .build();
        pulsing(
            dot,
            QuadPulse {
                start_ms: index * WAITING_STAGGER_MS,
                period_ms: WAITING_PERIOD_MS,
                min_opacity: 0.3,
            },
            reduced_motion,
        )
    };
    let pill = Container::new()
        .spaced(Space::S4)
        .padded(Space::S6)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .radius(Length::Px(WAITING_DOT + 6.0))
                .background_paint(BackgroundPaint::Solid(
                    theme.colors.scrim.to_reference_paint(),
                )),
        )
        .child(dot(0))
        .child(dot(1))
        .child(dot(2))
        .build();
    Container::new()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(pill)
        .build()
        .exclude_from_hit_testing()
        .debug_selector("attachment-waiting")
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
