use crate::ui::kit::{IconSize, Radius};
use crate::ui::theme::{Oklch, ThemeMode};
use aqua::images::ImageHandle;
use aqua_core::{Hsla, ImageRef, image::ImageFit};
use aqua_ui::element::{Container, Element, Media};
use aqua_ui::style::Style;
use artisan_api::{ProjectId, ProjectRepository};
use editor_assets::AssetId;
use editor_core::HostData;
use std::sync::Arc;

mod gradient;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Forge {
    #[default]
    Folder,
    Repository {
        asset: AssetId,
        mode: ThemeMode,
    },
}

impl Forge {
    #[must_use]
    pub fn of(repository: Option<&ProjectRepository>, mode: ThemeMode) -> Self {
        repository.map_or(Self::Folder, |repository| Self::Repository {
            mode,
            asset: match repository.host.as_deref() {
                Some("github") => AssetId::SVGL_GITHUB,
                Some("gitlab") => AssetId::SVGL_GITLAB,
                Some("azure") => AssetId::SVGL_MICROSOFT_AZURE,
                Some("bitbucket") => AssetId::SIMPLE_ICONS_BITBUCKET,
                Some("codeberg") => AssetId::SIMPLE_ICONS_CODEBERG,
                Some("gitea") => AssetId::SIMPLE_ICONS_GITEA,
                Some("sourcehut") => AssetId::SIMPLE_ICONS_SOURCEHUT,
                Some(_) | None => AssetId::SVGL_GIT,
            },
        })
    }
}

pub fn icon(host: &HostData, project: &ProjectId, mode: ThemeMode) -> Option<Arc<ImageHandle>> {
    host.project_icon_with(project, mode.is_dark(), |bytes| {
        gradient::paint(bytes, mode)
    })
}

pub fn project_mark(
    image: Option<Arc<ImageHandle>>,
    forge: &Forge,
    size: IconSize,
    tint: Hsla,
) -> Element {
    if let Some(image) = image {
        return Media::new(ImageRef::with_lease(image.id(), image))
            .width(size.px())
            .height(size.px())
            .style(Radius::Row.style())
            .fit(ImageFit::Contain)
            .build();
    }
    match forge {
        Forge::Folder => size.glyph(AssetId::TABLER_FOLDER, tint),
        Forge::Repository { asset, mode } => {
            crate::ui::asset::svg_glyph(gradient::repository(*asset, *mode), size.px(), None)
        }
    }
}

const ICON: IconSize = IconSize::Md;

#[derive(Debug, Default)]
pub struct Mark {
    icon: Option<Arc<ImageHandle>>,
    forge: Forge,
}

impl Mark {
    #[must_use]
    pub fn of(host: &HostData, project: &ProjectId, mode: ThemeMode) -> Self {
        Self {
            icon: icon(host, project, mode),
            forge: Forge::of(host.repository(project), mode),
        }
    }

    pub fn view(&self, tint: Oklch) -> Element {
        self.sized(tint, ICON)
    }

    pub fn sized(&self, tint: Oklch, size: IconSize) -> Element {
        Container::new()
            .width(size.px())
            .height(size.px())
            .style(Style::new().flex_shrink(0.0))
            .child(project_mark(
                self.icon.clone(),
                &self.forge,
                size,
                tint.to_reference_paint(),
            ))
            .build()
    }
}

#[cfg(test)]
#[path = "../../tests/ui/project_mark.rs"]
mod tests;
