#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaLink<'a> {
    pub kind: MediaKind,
    pub source: &'a str,
}

impl<'a> MediaLink<'a> {
    #[must_use]
    pub fn parse(destination: &'a str) -> Option<Self> {
        Self::from_destination(destination, None)
    }

    #[must_use]
    pub fn image(destination: &'a str) -> Option<Self> {
        Self::from_destination(destination, Some(MediaKind::Image))
    }

    fn from_destination(destination: &'a str, fallback: Option<MediaKind>) -> Option<Self> {
        let destination = destination.trim();
        let path = destination.split(['?', '#']).next()?;
        if path.is_empty() || path.starts_with("//") || path.starts_with(r"\\") {
            return None;
        }
        let mut source = path;
        let mut local = path;
        if let Some((scheme, rest)) = path.split_once(':')
            && !scheme.contains(['/', '\\'])
        {
            if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") {
                let (host, tail) = rest.strip_prefix("//")?.split_once('/')?;
                if host.is_empty() {
                    return None;
                }
                local = tail;
                source = destination;
            } else if !(scheme.eq_ignore_ascii_case("file")
                || scheme.len() == 1 && rest.starts_with(['/', '\\']))
            {
                return None;
            }
        }
        let extension = local
            .rsplit_once('.')
            .map_or("", |(_, extension)| extension);
        let kind = match extension.to_ascii_lowercase().as_str() {
            "png" | "apng" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tiff" | "tif" | "ico"
            | "avif" | "avis" | "heic" | "svg" => MediaKind::Image,
            "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "aiff" | "opus" => {
                MediaKind::Audio
            }
            "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "ogv" => MediaKind::Video,
            _ => fallback?,
        };
        Some(Self { kind, source })
    }
}
