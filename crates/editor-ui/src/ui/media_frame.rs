use crate::ui::kit::bare_button;
use aqua::ImageHandle;
use aqua_core::{
    BackgroundPaint, CursorIcon, ImageRef, Insets, Point, Role, Size, Transform2D, image::ImageFit,
    vector::PathCommand,
};
use aqua_ui::{
    element::{Canvas, Container, Element, Key, Media},
    style::{ClipPath, Length, Style},
    tree::ActionEvent,
};
use editor_core::host::ImageSurface;
use std::rc::Rc;

use super::{
    kit::{Finish, IconButton, IconButtonSize, Media as MediaKind, Surface, concentric},
    theme::ArtisanTheme,
};

const FRAME: Surface = Surface::Media(MediaKind::Frame);
const THUMB: Surface = Surface::Media(MediaKind::Thumb);
pub(crate) const EDGE: f32 = 1.0;
const ATTACHMENT_PX: f32 = 72.0;
const PHOTO_RADIUS: f32 = 8.0;

pub(crate) fn rounded_clip(width: f32, height: f32, radius: f32) -> ClipPath {
    use PathCommand::{Arc, Close, Line, Move};
    let radius = radius.min(width.min(height) * 0.5).max(0.0);
    let corner = |x, y| Arc {
        radii: Point::new(radius, radius),
        rotation_radians: 0.0,
        large: false,
        sweep: true,
        to: Point::new(x, y),
    };
    ClipPath {
        size: Size::new(width, height),
        commands: [
            Move(Point::new(radius, 0.0)),
            Line(Point::new(width - radius, 0.0)),
            corner(width, radius),
            Line(Point::new(width, height - radius)),
            corner(width - radius, height),
            Line(Point::new(radius, height)),
            corner(0.0, height - radius),
            Line(Point::new(0.0, radius)),
            corner(radius, 0.0),
            Close,
        ]
        .into(),
    }
}

enum FrameSize {
    Aspect { aspect: f32, width: f32 },
    Attachment,
    SentAttachment { width: f32 },
    Transcript { aspect: f32, width: f32 },
    Message { aspect: f32, width: f32 },
}

impl FrameSize {
    fn focus_style(self, theme: &ArtisanTheme) -> Style {
        match self {
            Self::SentAttachment { .. } => Style::new().clear_focus_ring().hsla_border(
                Insets::uniform(EDGE),
                theme.colors.ring.to_reference_paint(),
                false,
            ),
            Self::Aspect { .. }
            | Self::Attachment
            | Self::Transcript { .. }
            | Self::Message { .. } => Style::new(),
        }
    }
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
    pub fn message_image(theme: ArtisanTheme, aspect: f32, width: f32, content: Element) -> Self {
        Self {
            size: FrameSize::Message {
                width: width.clamp(1.0, MESSAGE_WIDTH),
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

    pub fn thumbnail(image: impl Into<ImageRef>) -> Element {
        Media::new(image)
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .fit(ImageFit::Cover)
            .build()
    }

    fn frame_style(width: f32, height: f32) -> Style {
        Style::new()
            .width(Length::Px(width))
            .height(Length::Px(height))
            .radius(Length::Px(FRAME.radius_px()))
            .clip_path(rounded_clip(width, height, FRAME.radius_px()))
    }

    pub(crate) fn bordered(
        theme: &ArtisanTheme,
        width: f32,
        height: f32,
        layers: impl IntoIterator<Item = Element>,
    ) -> Element {
        let radius = PHOTO_RADIUS.min(width.min(height) * 0.5).max(0.0);
        Container::new()
            .width(width)
            .height(height)
            .style(Style::new().clip_path(rounded_clip(width, height, radius)))
            .children(layers)
            .child(
                Container::new()
                    .style(
                        Style::new()
                            .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                            .radius(Length::Px(radius))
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

    #[must_use]
    pub const fn error(mut self, error: bool) -> Self {
        self.error = error;
        self
    }

    #[must_use]
    pub fn on_visible(mut self, action: impl Fn() + 'static) -> Self {
        self.visible = Some(Rc::new(action));
        self
    }

    pub(crate) fn thumb_roundness() -> f32 {
        THUMB.radius_px() / ATTACHMENT_PX
    }

    pub(crate) fn thumb_inner_radius() -> f32 {
        concentric(THUMB.radius_px(), EDGE)
    }

    fn draft_outline(theme: &ArtisanTheme, failed: bool) -> Element {
        let outline = super::carved::face::Outline::of(theme);
        let outline = if failed {
            outline.with_rim(theme.colors.destructive)
        } else {
            outline
        };
        outline.layer(THUMB.radius_px())
    }

    fn thumb_content(width: f32, content: Element) -> Element {
        let inner = 2.0_f32.mul_add(-EDGE, width);
        Container::new()
            .width(Length::Pct(100.0))
            .height(Length::Pct(100.0))
            .style(Style::new().clip_path(rounded_clip(inner, inner, Self::thumb_inner_radius())))
            .child(content)
            .build()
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

    pub fn sent_attachment_retry(
        theme: &ArtisanTheme,
        id: impl Into<Key>,
        width: f32,
        retry: impl Fn(ActionEvent) + 'static,
    ) -> Element {
        let size = IconButtonSize::Lg;
        IconButton::new(
            id,
            *theme,
            editor_assets::AssetId::TABLER_REFRESH,
            "Try again",
            size,
            Finish::Plain,
        )
        .nested(THUMB.radius_px(), (width - size.edge()) * 0.5)
        .on_activate(retry)
        .build()
        .aria_description("Couldn't load this image.")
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

    const fn dimensions(&self) -> (f32, f32) {
        match self.size {
            FrameSize::Aspect { aspect, width } => (width, width / aspect),
            FrameSize::Attachment => (ATTACHMENT_PX, ATTACHMENT_PX),
            FrameSize::SentAttachment { width } => (width, width),
            FrameSize::Transcript { aspect, width } => {
                let width = width.min(576.0).min(480.0 * aspect);
                (width, width / aspect)
            }
            FrameSize::Message { aspect, width } => {
                let width = width.min(320.0 * aspect);
                (width, width / aspect)
            }
        }
    }

    pub fn build(self) -> Element {
        let (width, height) = self.dimensions();
        let fixed = Style::new()
            .width(Length::Px(width))
            .height(Length::Px(height))
            .flex_shrink(0.0);
        let thumb = |style: Style| {
            style
                .radius(Length::Px(THUMB.radius_px()))
                .background_paint(BackgroundPaint::Solid(
                    self.theme.colors.surface.to_reference_paint(),
                ))
        };
        let (style, mut children) = match self.size {
            FrameSize::Aspect { .. } => (
                Self::frame_style(width, height).shadows(FRAME.elevation().shadows(&self.theme)),
                vec![self.content],
            ),
            FrameSize::Attachment => (
                thumb(fixed).padding(Length::Px(EDGE)),
                vec![
                    Self::thumb_content(width, self.content),
                    Self::draft_outline(&self.theme, self.error),
                ],
            ),
            FrameSize::SentAttachment { .. } => (
                thumb(fixed).hsla_border(
                    Insets::uniform(EDGE),
                    if self.error {
                        self.theme.colors.destructive
                    } else {
                        self.theme.colors.line
                    }
                    .to_reference_paint(),
                    false,
                ),
                vec![Self::thumb_content(width, self.content)],
            ),
            FrameSize::Message { .. }
                if self.surface == ImageSurface::Opaque
                    && let Some(clip) = super::chat_bubble::message_clip(width, height) =>
            {
                (
                    fixed.clip_path(clip),
                    vec![self.content, super::chat_bubble::message_rim(&self.theme)],
                )
            }
            FrameSize::Transcript { .. } | FrameSize::Message { .. } => (
                fixed,
                vec![Self::picture(
                    &self.theme,
                    self.surface,
                    width,
                    height,
                    self.content,
                )],
            ),
        };
        if let Some(visible) = self.visible {
            children.push(visibility_probe(move |shown| {
                if shown {
                    visible();
                }
            }));
        }
        let clipped = !matches!(self.size, FrameSize::Attachment);
        let mut element = if let Some((label, action)) = self.activation {
            let focus = self.size.focus_style(&self.theme);
            bare_button()
                .style(style)
                .clip(clipped)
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
                .clip(clipped)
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

pub(crate) fn preview_probe(observe: impl Fn(bool) + 'static) -> Element {
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_observe(move |tree, node| {
            let mut viewport = node;
            while tree.scroll_offset(viewport).is_none()
                && let Some(parent) = tree.get(viewport).and_then(|record| record.parent)
            {
                viewport = parent;
            }
            let mut clip = tree.observe_clip(viewport);
            clip.y = clip.h.mul_add(-0.5, clip.y);
            clip.h *= 2.0;
            observe(
                tree.visual_rect(node)
                    .is_some_and(|bounds| !bounds.intersect(clip).is_empty()),
            );
        })
        .build()
        .exclude_from_hit_testing()
}

fn visibility_probe(observe: impl Fn(bool) + 'static) -> Element {
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_observe(move |tree, node| {
            observe(
                tree.visual_rect(node)
                    .is_some_and(|bounds| !bounds.intersect(tree.observe_clip(node)).is_empty()),
            );
        })
        .build()
        .exclude_from_hit_testing()
}

#[cfg(test)]
#[path = "../../tests/ui/media_frame.rs"]
mod tests;
