use super::illustrated::illustrated;
use crate::ui::kit::TextRole;
use crate::ui::media_frame::visibility_probe;
use crate::ui::theme::ArtisanTheme;
use aqua_core::ImageRef;
use aqua_ui::element::{Element, Text};
use artisan_api::{BlobHash, Edge};
use editor_core::host::{BlobImage, BlobImages, BlobView};
use std::rc::Rc;

#[derive(Clone)]
pub struct Pictures {
    pub images: BlobImages,
    pub edge: Edge,
    pub load: Rc<dyn Fn(BlobHash, Edge)>,
}

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pictures").finish_non_exhaustive()
    }
}

impl Pictures {
    #[must_use]
    pub fn observe(&self, hashes: &[BlobHash]) -> Observed {
        Observed {
            shown: hashes
                .iter()
                .map(|hash| (hash.clone(), self.images.observe(hash, self.edge)))
                .collect(),
            edge: self.edge,
            load: Rc::clone(&self.load),
        }
    }
}

pub struct Observed {
    shown: Vec<(BlobHash, BlobView)>,
    edge: Edge,
    load: Rc<dyn Fn(BlobHash, Edge)>,
}

impl std::fmt::Debug for Observed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Observed").finish_non_exhaustive()
    }
}

impl Observed {
    #[must_use]
    pub fn ready(&self) -> Vec<Option<ImageRef>> {
        self.shown
            .iter()
            .map(|(_, view)| match view.current() {
                Some(BlobImage::Ready(image)) => Some((*image).clone().into()),
                Some(BlobImage::Loading | BlobImage::Failed(_)) | None => None,
            })
            .collect()
    }

    #[must_use]
    pub fn label(&self, role: TextRole, theme: &ArtisanTheme, label: &str) -> Text {
        illustrated(role, theme, label, &self.ready())
    }

    #[must_use]
    pub fn load_when_visible(self) -> Option<Element> {
        (!self.shown.is_empty()).then(|| {
            visibility_probe(move |visible| {
                if visible {
                    for (hash, view) in &self.shown {
                        if view.current().is_none() {
                            (self.load)(hash.clone(), self.edge);
                        }
                    }
                }
            })
        })
    }
}
