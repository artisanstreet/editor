mod layout;
mod view;
pub(crate) use view::{Action, ImageState};

use crate::ui::media::source::MediaSource;
#[derive(Debug)]
struct Picture {
    src: MediaSource,
    alt: String,
}
#[derive(Debug)]
pub(crate) struct ImageBlock {
    images: Vec<Picture>,
}
impl ImageBlock {
    pub(crate) fn linked(images: impl Iterator<Item = (MediaSource, String)>) -> Self {
        Self {
            images: images.map(|(src, alt)| Picture { src, alt }).collect(),
        }
    }

    pub(crate) fn same_pictures(&self, other: &Self) -> bool {
        self.images
            .iter()
            .map(|picture| picture.src.raw())
            .eq(other.images.iter().map(|picture| picture.src.raw()))
    }
}
