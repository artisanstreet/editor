#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageSurface {
    Opaque,
    Unframed,
}

impl ImageSurface {
    #[must_use]
    pub fn can_inspect_pixels(bytes: &[u8]) -> bool {
        if let Some(chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") {
            return matches!(chunks.get(17), Some(4 | 6)) && png_is_static_without_key(chunks);
        }
        bytes.starts_with(b"RIFF")
            && bytes.get(8..12) == Some(b"WEBP")
            && (bytes.get(12..16) == Some(b"VP8L")
                || (bytes.get(12..16) == Some(b"VP8X")
                    && bytes.get(20).is_some_and(|flags| flags & 2 == 0)))
    }

    #[must_use]
    pub fn from_encoded(bytes: &[u8]) -> Self {
        let opaque = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            true
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            match bytes.get(12..16) {
                Some(b"VP8 ") => true,
                Some(b"VP8X") => bytes.get(20).is_some_and(|flags| flags & 0x10 == 0),
                Some(b"VP8L") => bytes.get(24).is_some_and(|flags| flags & 0x10 == 0),
                Some(_) | None => false,
            }
        } else if let Some(chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") {
            matches!(chunks.get(17), Some(0 | 2 | 3)) && png_is_static_without_key(chunks)
        } else {
            false
        };
        if opaque { Self::Opaque } else { Self::Unframed }
    }
}

fn png_is_static_without_key(mut chunks: &[u8]) -> bool {
    while let Some((header, tail)) = chunks.split_first_chunk::<8>() {
        match &header[4..] {
            b"IDAT" => return true,
            b"tRNS" | b"acTL" => return false,
            _ => {
                let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
                let Some(next) = tail.get((length as usize).saturating_add(4)..) else {
                    return false;
                };
                chunks = next;
            }
        }
    }
    false
}
