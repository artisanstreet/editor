use super::viewport::Layout;
use crate::core::Problem;
use crate::measure::exact;
use aqua::images::{DecodedImage, ImageAssets, ImageHandle, VideoSurface};
use aqua_core::{Point, Rect, image::ImageFit};
use aqua_ui::{
    element::{Container, Element, Media},
    style::Style,
};
use artisan_api::desktop::shared::{DisplayId, Extent, Hotspot, ShapeId};
use editor_core::desktop::{Film, Patch, Shape};
use std::collections::BTreeMap;

const SHAPES: usize = 512;

struct Tile {
    extent: Extent,
    image: ImageHandle,
}

enum Surface {
    Painted(BTreeMap<(u32, u32), Tile>),
    Filmed(VideoSurface),
}

pub(super) struct Picture {
    pub(super) display: DisplayId,
    pub(super) extent: Extent,
    surface: Surface,
}

fn decoded(extent: Extent, rgba: Vec<u8>) -> Result<DecodedImage, Problem> {
    DecodedImage::from_rgba(extent.width, extent.height, rgba)
        .map_err(|error| Problem::caused_by("Couldn’t read the picture of the screen.", &error))
}

fn placed(bounds: Rect, image: ImageHandle) -> Element {
    Container::new()
        .width(bounds.w)
        .height(bounds.h)
        .style(Style::new().absolute_at(Some(bounds.x), Some(bounds.y), None, None))
        .child(
            Media::new(image)
                .width(bounds.w)
                .height(bounds.h)
                .fit(ImageFit::Fill)
                .build(),
        )
        .build()
}

fn shows(picture: Option<&Picture>, display: DisplayId, extent: Extent) -> bool {
    picture.is_some_and(|picture| (picture.display, picture.extent) == (display, extent))
}

pub(super) fn paint(
    picture: &mut Option<Picture>,
    assets: &ImageAssets,
    display: DisplayId,
    extent: Extent,
    patches: BTreeMap<(u32, u32), Patch>,
) -> Result<(), Problem> {
    let mut tiles = match picture.take_if(|picture| {
        (picture.display, picture.extent) == (display, extent)
            && matches!(picture.surface, Surface::Painted(_))
    }) {
        Some(Picture {
            surface: Surface::Painted(tiles),
            ..
        }) => tiles,
        Some(_) | None => BTreeMap::new(),
    };
    for (origin, patch) in patches {
        let extent = patch.extent;
        let image = assets
            .insert(decoded(extent, patch.rgba)?)
            .map_err(|error| {
                Problem::caused_by("Couldn’t show the picture of the screen.", &error)
            })?;
        tiles.insert(origin, Tile { extent, image });
    }
    *picture = Some(Picture {
        display,
        extent,
        surface: Surface::Painted(tiles),
    });
    Ok(())
}

pub(super) fn film(
    picture: &mut Option<Picture>,
    assets: &ImageAssets,
    film: Film,
) -> Result<bool, Problem> {
    let Film {
        display,
        extent,
        rgba,
    } = film;
    let frame = decoded(extent, rgba)?;
    if shows(picture.as_ref(), display, extent)
        && let Some(Picture {
            surface: Surface::Filmed(surface),
            ..
        }) = picture
    {
        surface
            .replace(frame)
            .map_err(|error| Problem::caused_by("Couldn’t show the screen’s video.", &error))?;
        return Ok(false);
    }
    let surface = assets
        .video_surface(frame)
        .map_err(|error| Problem::caused_by("Couldn’t show the screen’s video.", &error))?;
    *picture = Some(Picture {
        display,
        extent,
        surface: Surface::Filmed(surface),
    });
    Ok(true)
}

impl Picture {
    pub(super) fn elements(&self, layout: &Layout) -> Vec<Element> {
        match &self.surface {
            Surface::Painted(tiles) => tiles
                .iter()
                .map(|(origin, tile)| placed(layout.tile(*origin, tile.extent), tile.image.clone()))
                .collect(),
            Surface::Filmed(surface) => {
                vec![placed(layout.tile((0, 0), self.extent), surface.image())]
            }
        }
    }
}

struct Drawn {
    extent: Extent,
    hotspot: Hotspot,
    image: ImageHandle,
}

#[derive(Default)]
pub(super) struct Shapes(BTreeMap<ShapeId, Drawn>);

impl Shapes {
    pub(super) fn learn(&mut self, assets: &ImageAssets, shape: Shape) -> Result<(), Problem> {
        let image = assets
            .insert(decoded(shape.extent, shape.rgba)?)
            .map_err(|error| Problem::caused_by("Couldn’t show the pointer.", &error))?;
        if self.0.len() >= SHAPES {
            self.0.pop_first();
        }
        self.0.insert(
            shape.id,
            Drawn {
                extent: shape.extent,
                hotspot: shape.hotspot,
                image,
            },
        );
        Ok(())
    }

    pub(super) fn element(&self, id: ShapeId, tip: Point, scale: f32) -> Option<Element> {
        let drawn = self.0.get(&id)?;
        let bounds = Rect {
            x: exact(drawn.hotspot.x).mul_add(-scale, tip.x),
            y: exact(drawn.hotspot.y).mul_add(-scale, tip.y),
            w: exact(drawn.extent.width) * scale,
            h: exact(drawn.extent.height) * scale,
        };
        Some(placed(bounds, drawn.image.clone()).with_key("desktop-pointer"))
    }

    pub(super) fn knows(&self, id: ShapeId) -> bool {
        self.0.contains_key(&id)
    }
}
