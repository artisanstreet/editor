use aqua::ImageHandle;
use aqua_core::{BackgroundPaint, CursorIcon, Insets, Role, Transform2D, image::ImageFit};
use aqua_ui::{
    element::{Button, Canvas, Container, Element, Key, Media},
    style::{Length, Style},
    tree::ActionEvent,
};
use editor_core::host::ImageSurface;
use std::rc::Rc;

use super::{
    kit::{Media as MediaKind, Surface, concentric},
    theme::ArtisanTheme,
};

const FRAME: Surface = Surface::Media(MediaKind::Frame);
const THUMB: Surface = Surface::Media(MediaKind::Thumb);
const EDGE: f32 = 1.0;

enum FrameSize {
    Aspect { aspect: f32, width: f32 },
    Attachment,
    SentAttachment { width: f32 },
    Transcript { aspect: f32, width: f32 },
    Message { aspect: f32 },
}

const MESSAGE_WIDTH: f32 = 240.0;
const PAIR_TILT: f32 = 3.5;

fn turned(degrees: f32, edge: f32) -> Transform2D {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let center = 0.5 * edge;
    Transform2D::translate(-center, -center)
        .then(Transform2D {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            tx: 0.0,
            ty: 0.0,
        })
        .then(Transform2D::translate(center, center))
}
const PHOTO_RADIUS: f32 = 8.0;

type Activate = dyn Fn(ActionEvent);
pub struct MediaFrame {
    theme: ArtisanTheme,
    size: FrameSize,
    content: Element,
    surface: ImageSurface,
    id: Option<Key>,
    selector: Option<String>,
    activation: Option<(String, Box<Activate>)>,
    error: bool,
    visible: Option<Rc<dyn Fn()>>,
}

impl std::fmt::Debug for MediaFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaFrame").finish_non_exhaustive()
    }
}

impl MediaFrame {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the media frame stores this theme copy and paints from it when built"
    )]
    pub fn new(theme: ArtisanTheme, aspect: f32, measured_width: f32, content: Element) -> Self {
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect.clamp(0.05, 20.0)
        } else {
            16.0 / 9.0
        };
        Self {
            theme,
            size: FrameSize::Aspect {
                aspect,
                width: measured_width,
            },
            content,
            surface: ImageSurface::Unframed,
            id: None,
            selector: None,
            activation: None,
            error: false,
            visible: None,
        }
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the media frame stores this theme copy and paints from it when built"
    )]
    pub fn sent_attachment(theme: ArtisanTheme, content: Element) -> Self {
        Self {
            size: FrameSize::SentAttachment { width: 96.0 },
            ..Self::new(theme, 1.0, 96.0, content)
        }
    }

    #[must_use]
    pub const fn sent_attachment_width(mut self, width: f32) -> Self {
        self.size = FrameSize::SentAttachment { width };
        self
    }

    #[must_use]
    pub const fn sent_attachment_edge(has_text: bool, count: usize) -> f32 {
        match (has_text, count == 1) {
            (false, true) => 104.0,
            (true, true) => 42.0,
            (_, false) => 38.0,
        }
    }

    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "attachment bundles are bounded by message size"
    )]
    pub fn sent_attachment_tilt(index: usize, count: usize, edge: f32) -> Transform2D {
        if count <= 1 {
            return Transform2D::IDENTITY;
        }
        let limit = if count == 2 { PAIR_TILT } else { 4.2_f32 };
        let position = 1.0 - 2.0 * index as f32 / (count - 1) as f32;
        turned(limit * position, edge)
    }

    #[must_use]
    pub(crate) fn column_tilt(index: usize, edge: f32) -> Transform2D {
        let degrees = if index.is_multiple_of(2) {
            PAIR_TILT
        } else {
            -PAIR_TILT
        };
        turned(degrees, edge)
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the media frame stores this theme copy and paints from it when built"
    )]
    pub(crate) fn attachment(id: impl Into<Key>, theme: ArtisanTheme, content: Element) -> Self {
        Self {
            size: FrameSize::Attachment,
            id: Some(id.into()),
            ..Self::new(theme, 1.0, 72.0, content)
        }
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the media frame stores this theme copy and paints from it when built"
    )]
    pub fn transcript_image(
        theme: ArtisanTheme,
        aspect: f32,
        measured_width: f32,
        content: Element,
    ) -> Self {
        Self {
            size: FrameSize::Transcript {
                aspect: if aspect.is_finite() && aspect > 0.0 {
                    aspect
                } else {
                    16.0 / 9.0
                },
                width: measured_width,
            },
            ..Self::new(theme, 1.0, measured_width, content)
        }
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the media frame stores this theme copy and paints from it when built"
    )]
    pub fn message_image(theme: ArtisanTheme, aspect: f32, content: Element) -> Self {
        Self {
            size: FrameSize::Message {
                aspect: if aspect.is_finite() && aspect > 0.0 {
                    aspect
                } else {
                    1.0
                },
            },
            ..Self::new(theme, 1.0, MESSAGE_WIDTH, content)
        }
    }

    #[must_use]
    pub const fn surface(mut self, surface: ImageSurface) -> Self {
        self.surface = surface;
        self
    }

    pub fn image_content(image: ImageHandle) -> Element {
        Media::new(image)
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .fit(ImageFit::Contain)
            .build()
    }

    pub(crate) fn bordered(
        theme: &ArtisanTheme,
        width: f32,
        height: f32,
        layers: impl IntoIterator<Item = Element>,
    ) -> Element {
        use aqua_core::{
            Point, Size,
            vector::PathCommand::{Arc, Close, Line, Move},
        };
        let r = PHOTO_RADIUS.min(width * 0.5).min(height * 0.5);
        let arc = |x, y| Arc {
            radii: Point::new(r, r),
            rotation_radians: 0.0,
            large: false,
            sweep: true,
            to: Point::new(x, y),
        };
        let clip = aqua_ui::style::ClipPath {
            size: Size::new(width, height),
            commands: vec![
                Move(Point::new(r, 0.0)),
                Line(Point::new(width - r, 0.0)),
                arc(width, r),
                Line(Point::new(width, height - r)),
                arc(width - r, height),
                Line(Point::new(r, height)),
                arc(0.0, height - r),
                Line(Point::new(0.0, r)),
                arc(r, 0.0),
                Close,
            ]
            .into(),
        };
        Container::new()
            .width(width)
            .height(height)
            .style(Style::new().clip_path(clip))
            .children(layers)
            .child(
                Container::new()
                    .style(
                        Style::new()
                            .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                            .radius(Length::Px(r))
                            .hsla_border(
                                Insets::uniform(EDGE),
                                theme.colors.line.to_reference_paint(),
                                false,
                            ),
                    )
                    .build()
                    .exclude_from_hit_testing(),
            )
            .build()
    }

    pub(crate) fn picture(
        theme: &ArtisanTheme,
        surface: ImageSurface,
        width: f32,
        height: f32,
        content: Element,
    ) -> Element {
        match surface {
            ImageSurface::Unframed => Container::new()
                .width(width)
                .height(height)
                .child(content)
                .build(),
            ImageSurface::Opaque => Self::bordered(theme, width, height, [content]),
        }
    }

    #[must_use]
    pub fn debug_selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    #[must_use]
    pub fn on_activate(
        mut self,
        id: impl Into<Key>,
        label: impl Into<String>,
        action: impl Fn(ActionEvent) + 'static,
    ) -> Self {
        self.id = Some(id.into());
        self.activation = Some((label.into(), Box::new(action)));
        self
    }

    pub(crate) const fn error(mut self, error: bool) -> Self {
        self.error = error;
        self
    }

    #[must_use]
    pub fn on_visible(mut self, action: impl Fn() + 'static) -> Self {
        self.visible = Some(Rc::new(action));
        self
    }

    pub(crate) fn thumb_radius() -> f32 {
        THUMB.radius_px()
    }

    pub(crate) fn thumb_content_style() -> Style {
        Style::new().radius(Length::Px(concentric(THUMB.radius_px(), EDGE)))
    }

    pub fn sent_attachment_content_style() -> Style {
        Self::thumb_content_style()
    }

    pub fn unavailable(theme: &ArtisanTheme, retry: Option<Element>) -> Element {
        use super::kit::{IconSize, Space, Spaced, TextRole};
        Container::column()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .spaced(Space::S8)
            .style(
                Style::new()
                    .align(aqua_ui::AlignItems::CENTER)
                    .justify(aqua_ui::JustifyContent::CENTER)
                    .background_paint(BackgroundPaint::Solid(
                        theme.colors.surface.to_reference_paint(),
                    )),
            )
            .child(IconSize::Lg.glyph(
                editor_assets::AssetId::TABLER_FILE_OFF,
                theme.colors.text_muted.to_reference_paint(),
            ))
            .child(
                TextRole::Label
                    .text(theme, "Couldn’t load image")
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .build(),
            )
            .children(retry)
            .build()
    }

    pub fn placeholder(theme: &ArtisanTheme) -> Element {
        Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .style(Style::new().background_paint(BackgroundPaint::Solid(
                theme.colors.raised.to_reference_paint(),
            )))
            .build()
    }

    #[must_use]
    pub fn sent_attachment_placeholder(theme: &ArtisanTheme) -> Element {
        let ink = super::chrome::card::hex(theme.colors.line_strong);
        let base = super::chrome::card::hex(theme.colors.background);
        let source: std::sync::Arc<str> = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><defs><radialGradient id="orb" cx=".31" cy=".27" r=".69"><stop stop-color="{ink}"/><stop offset=".44" stop-color="{base}"/><stop offset="1" stop-color="{base}"/></radialGradient></defs><rect width="48" height="48" fill="url(#orb)"/></svg>"#
        ).into();
        Canvas::new()
            .style(
                Style::new()
                    .width(Length::Pct(100.0))
                    .height(Length::Pct(100.0)),
            )
            .on_paint(move |bounds| {
                vec![aqua_core::DisplayItem::SvgMask {
                    bounds,
                    source: std::sync::Arc::clone(&source),
                    tint: None,
                    opacity: 1.0,
                }]
            })
            .build()
            .exclude_from_hit_testing()
    }

    const fn dimensions(&self) -> (f32, f32, Surface, bool) {
        match self.size {
            FrameSize::Aspect { aspect, width } => (width, width / aspect, FRAME, false),
            FrameSize::Attachment => (72.0, 72.0, THUMB, true),
            FrameSize::SentAttachment { width } => (width, width, THUMB, true),
            FrameSize::Transcript { aspect, width } => {
                let width = width.min(576.0).min(480.0 * aspect);
                (width, width / aspect, FRAME, false)
            }
            FrameSize::Message { aspect } => {
                let width = MESSAGE_WIDTH.min(320.0 * aspect);
                (width, width / aspect, FRAME, false)
            }
        }
    }

    pub fn build(self) -> Element {
        let (width, height, surface, outlined) = self.dimensions();
        let mut style = Style::new()
            .width(Length::Px(width))
            .height(Length::Px(height));
        style = match self.size {
            FrameSize::Message { .. } if self.surface == ImageSurface::Opaque => style
                .flex_shrink(0.0)
                .clip_path(super::chat_bubble::message_clip(width, height)),
            FrameSize::Aspect { .. } | FrameSize::Attachment | FrameSize::SentAttachment { .. } => {
                style
                    .radius(Length::Px(surface.radius_px()))
                    .shadows(surface.elevation().shadows(&self.theme))
            }
            FrameSize::Transcript { .. } | FrameSize::Message { .. } => style.flex_shrink(0.0),
        };
        if outlined {
            style = style
                .flex_shrink(0.0)
                .border_of(EDGE, aqua_core::Oklch::TRANSPARENT)
                .background_paint(BackgroundPaint::Solid(
                    self.theme.colors.surface.to_reference_paint(),
                ));
        }
        let mut children = vec![if matches!(self.size, FrameSize::Transcript { .. }) {
            Self::picture(&self.theme, self.surface, width, height, self.content)
        } else {
            self.content
        }];
        if matches!(self.size, FrameSize::Message { .. }) && self.surface == ImageSurface::Opaque {
            children.push(super::chat_bubble::message_rim(&self.theme));
        } else if matches!(self.size, FrameSize::SentAttachment { .. }) {
            let rim = if self.error {
                self.theme.colors.destructive
            } else {
                self.theme.colors.line
            };
            style = style.hsla_border(Insets::uniform(EDGE), rim.to_reference_paint(), false);
        } else if outlined {
            let outline = super::carved::face::Outline::of(&self.theme);
            let outline = if self.error {
                outline.with_rim(self.theme.colors.destructive)
            } else {
                outline
            };
            children.push(outline.layer(surface.radius_px()));
        }
        if let Some(visible) = self.visible {
            children.push(
                Canvas::new()
                    .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
                    .on_observe(move |tree, node| {
                        let Some(bounds) = tree.visual_rect(node) else {
                            return;
                        };
                        if !bounds.intersect(tree.observe_clip(node)).is_empty() {
                            visible();
                        }
                    })
                    .build()
                    .exclude_from_hit_testing(),
            );
        }
        let mut element = if let Some((label, action)) = self.activation {
            let focus = Style::new().hsla_border(
                Insets::uniform(if outlined { EDGE } else { 0.0 }),
                self.theme.colors.ring.to_reference_paint(),
                false,
            );
            Button::builder()
                .style(style)
                .clip(true)
                .children(children)
                .on_activate_event(action)
                .build()
                .role(Role::Button)
                .aria_label(label)
                .focusable(true)
                .cursor(CursorIcon::Pointer)
                .focus_visible_style(focus)
        } else {
            Container::new()
                .style(style)
                .clip(true)
                .children(children)
                .build()
        };
        if let Some(id) = self.id {
            element = element.with_key(id);
        }
        if let Some(selector) = self.selector {
            element = element.debug_selector(selector);
        }
        element
    }
}
