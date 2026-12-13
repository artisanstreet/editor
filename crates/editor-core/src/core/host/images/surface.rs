#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageSurface {
    Opaque,
    Unframed,
}

impl ImageSurface {
    #[must_use]
    pub fn for_preview(image: Option<&aqua::ImageHandle>) -> Self {
        match image.and_then(aqua::ImageHandle::is_opaque) {
            Some(false) => Self::Unframed,
            Some(true) | None => Self::Opaque,
        }
    }
}
