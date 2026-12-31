use super::Dispatch;
use crate::conversation::adapter::Action;
use aqua_text::overflow::OverflowMode;
use aqua_ui::AlignItems;
use aqua_ui::collection::List;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{BlobHash, Edge, OutlineEntry, Seq};
use editor_core::host::{BlobImage, BlobImages, BlobView};
use editor_ui::kit::surface::drawer;
use editor_ui::kit::{Inset, Row, RowItem, Space, Spaced, Surface, TextRole};
use editor_ui::media_frame::visibility_probe;
use editor_ui::text::illustrated::illustrated;
use editor_ui::theme::ArtisanTheme;
use std::rc::Rc;

const PANEL: Surface = Surface::Menu;
const PANEL_ROW: Row = Row::MenuItem;
pub const PANEL_WIDTH: f32 = 320.0;
const DIGIT_WIDTH: f32 = 7.5;

fn number_width(count: usize) -> f32 {
    let digits = count.max(1).ilog10() + 1;
    #[expect(clippy::cast_precision_loss, reason = "a usize has at most 20 digits")]
    let digits = digits as f32;
    (digits + 1.0) * DIGIT_WIDTH
}

#[derive(Clone)]
pub struct Pictures {
    pub images: BlobImages,
    pub scale: f32,
    pub load: Rc<dyn Fn(BlobHash, Edge)>,
}

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pictures").finish_non_exhaustive()
    }
}

impl Pictures {
    fn observe(&self, theme: &ArtisanTheme, marker: &OutlineEntry) -> Vec<Observed> {
        let edge = Edge::covering(TextRole::Label.line_px(theme), self.scale);
        marker
            .images
            .iter()
            .map(|hash| Observed {
                hash: hash.clone(),
                edge,
                view: self.images.observe(hash, edge),
            })
            .collect()
    }
}

struct Observed {
    hash: BlobHash,
    edge: Edge,
    view: BlobView,
}

impl Observed {
    fn ready(&self) -> Option<aqua_core::ImageRef> {
        match self.view.current() {
            Some(BlobImage::Ready(image)) => Some((*image).clone().into()),
            Some(BlobImage::Loading | BlobImage::Failed(_)) | None => None,
        }
    }
}

#[derive(Clone)]
pub struct Services {
    pub dispatch: Dispatch,
    pub pictures: Pictures,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services").finish_non_exhaustive()
    }
}

fn entry(
    theme: &ArtisanTheme,
    number: usize,
    marker: &OutlineEntry,
    current: bool,
    width: f32,
    pictures: &Pictures,
) -> Element {
    let observed = pictures.observe(theme, marker);
    let images: Vec<_> = observed.iter().map(Observed::ready).collect();
    let role = if current {
        TextRole::LabelStrong
    } else {
        TextRole::Label
    };
    let number = Container::new()
        .width(width)
        .style(Style::new().flex_shrink(0.0))
        .child(
            TextRole::Label
                .text(theme, format!("{number}."))
                .hsl_color(theme.colors.text_muted.to_reference_text_color())
                .wrap(false)
                .build(),
        )
        .build();
    let label = illustrated(role, theme, &marker.label, &images)
        .overflow(OverflowMode::EndEllipsis)
        .wrap(false)
        .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
        .build();
    Container::row()
        .spaced(Space::S4)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(number)
        .child(label)
        .children((!observed.is_empty()).then(|| {
            let load = Rc::clone(&pictures.load);
            visibility_probe(move |shown| {
                if shown {
                    for image in &observed {
                        if image.view.current().is_none() {
                            load(image.hash.clone(), image.edge);
                        }
                    }
                }
            })
        }))
        .build()
}

pub fn panel(
    markers: &[OutlineEntry],
    active: Option<Seq>,
    cursor: Option<usize>,
    theme: &ArtisanTheme,
    panel_width: f32,
    progress: f32,
    services: Services,
) -> Element {
    let theme = *theme;
    let pitch = PANEL_ROW.height(&theme);
    let width = number_width(markers.len());
    let list = List::new()
        .items(markers.iter().cloned().enumerate())
        .key(|(_, marker): &(usize, OutlineEntry)| format!("navigator-row-{}", marker.id))
        .row(move |(index, marker): &(usize, OutlineEntry)| {
            let current = active == Some(marker.position);
            let position = marker.position;
            let callback = Rc::clone(&services.dispatch);
            RowItem::new(
                format!("navigator-row-hit-{}", marker.id),
                theme,
                PANEL_ROW,
                PANEL,
                marker.label.clone(),
            )
            .body(entry(
                &theme,
                index + 1,
                marker,
                current,
                width,
                &services.pictures,
            ))
            .selected(cursor == Some(*index))
            .on_activate(move || callback(Action::Jump(position)))
            .build()
        })
        .virtualize()
        .estimated_row_height(Length::Px(pitch))
        .style(
            Style::new()
                .flex_grow(1.0)
                .min_height(Length::Pct(0.0))
                .width(Length::Pct(100.0)),
        )
        .build()
        .with_key("turn-navigator-list");
    drawer::build(&theme, panel_width, progress, vec![list])
}

#[must_use]
pub fn panel_height(theme: &ArtisanTheme, available: f32) -> f32 {
    let inset = PANEL.padding_px().mul_add(2.0, Inset::Edge.px());
    let pitch = PANEL_ROW.height(theme);
    let rows = ((available - inset) / pitch).floor().max(1.0);
    pitch.mul_add(rows, inset).min(available)
}

#[must_use]
pub fn panel_keep_offset(
    theme: &ArtisanTheme,
    index: usize,
    offset: f32,
    viewport_height: f32,
) -> f32 {
    let pitch = PANEL_ROW.height(theme);
    #[expect(
        clippy::cast_precision_loss,
        reason = "navigator entries are user messages in one thread, far below 2^23"
    )]
    let top = index as f32 * pitch;
    let bottom = top + pitch;
    match (top < offset, bottom > offset + viewport_height) {
        (true, _) => top,
        (false, true) => bottom - viewport_height,
        (false, false) => offset,
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "navigator entries are user messages in one thread, far below 2^23"
)]
pub fn panel_scroll_offset(
    theme: &ArtisanTheme,
    active: usize,
    count: usize,
    viewport_height: f32,
) -> f32 {
    let pitch = PANEL_ROW.height(theme);
    let full = count as f32 * pitch;
    let midway = (viewport_height / pitch / 2.0).floor();
    ((active as f32 - midway) * pitch).clamp(0.0, (full - viewport_height).max(0.0))
}
