use super::{CaptureError, Encoder, Size, Surface};
use artisan_api::desktop::{Quality, Tile};
use image::{ImageFormat, RgbImage};
use std::sync::Arc;

fn surface(width: u32, height: u32, offset: u32) -> Arc<Surface> {
    let size = Size::new(width, height).expect("test resolution fits");
    let mut data = Vec::with_capacity(size.bytes());
    for y in offset..offset + height {
        for x in 0..width {
            data.extend_from_slice(&[
                x.to_le_bytes()[0],
                y.to_le_bytes()[0],
                y.to_le_bytes()[1],
                0,
            ]);
        }
    }
    Arc::new(Surface::new(size, data).expect("packed capture"))
}

fn image(tile: &Tile) -> RgbImage {
    image::load_from_memory(&tile.decode().expect("valid base64"))
        .expect("viewer can decode the tile")
        .into_rgb8()
}

#[test]
fn lossless_updates_crop_edges_and_refresh_every_pixel_on_resize() {
    let mut encoder = Encoder::default();
    let initial = surface(271, 287, 15);
    let first = encoder
        .frame(Arc::clone(&initial), Quality::Native, None, None)
        .expect("first frame");
    assert_eq!(first.tiles.len(), 4);
    let corner = first
        .tiles
        .iter()
        .find(|t| t.x == 256 && t.y == 256)
        .expect("bottom right edge");
    let image = image(corner);
    assert_eq!(image.dimensions(), (15, 31));
    assert_eq!(image.get_pixel(14, 30).0, [1, 45, 14]);
    let idle = encoder
        .frame(initial, Quality::Native, None, Some("copy".into()))
        .expect("still");
    assert!(idle.tiles.is_empty() && idle.copies.is_empty());
    assert_eq!(idle.clipboard.as_deref(), Some("copy"));
    let next = encoder
        .frame(surface(272, 286, 15), Quality::Native, None, None)
        .expect("new resolution");
    assert_eq!(next.tiles.len(), 4);
    assert!(next.copies.is_empty());
    assert!(matches!(
        Size::new(8192, 8192),
        Err(CaptureError::Resolution { .. })
    ));
    assert!(matches!(
        Surface::new(Size::new(12, 1).expect("valid dimensions"), vec![0; 47]),
        Err(CaptureError::Length { .. })
    ));
}

#[test]
fn scrolling_can_reuse_rows_from_the_last_lossless_image() {
    let mut encoder = Encoder::default();
    encoder
        .frame(surface(120, 512, 0), Quality::Clarity, None, None)
        .expect("initial");
    let scrolled = encoder
        .frame(surface(120, 512, 37), Quality::Clarity, None, None)
        .expect("scroll");
    assert_eq!(scrolled.copies.len(), 1);
    assert_eq!((scrolled.copies[0].source, scrolled.copies[0].y), (37, 0));
    assert_eq!(scrolled.tiles.len(), 1);
    assert_eq!(scrolled.tiles[0].y, 256);
}

#[test]
fn capped_motion_reaches_the_last_column_and_still_tiles_converge_to_lossless() {
    let mut encoder = Encoder::default();
    let mut seen = Vec::new();
    let mut png = Vec::new();
    for offset in [0, 1, 2, 2, 2, 2, 2, 2, 2] {
        let next = encoder
            .encode(surface(520, 19, offset), Quality::Competitive, 1)
            .expect("deferred frame");
        assert!(next.tiles.len() <= 1);
        for tile in next.tiles {
            let format = image::guess_format(&tile.bytes).expect("encoding");
            if format == ImageFormat::Png {
                let pixels = image::load_from_memory(&tile.bytes)
                    .expect("viewer can decode the tile")
                    .into_rgb8();
                assert_eq!(pixels.get_pixel(0, 0).0, [0, 2, 0]);
                png.push(tile.x);
            } else {
                assert_eq!(format, ImageFormat::Jpeg);
                seen.push(tile.x);
            }
        }
    }
    assert_eq!(seen[..3], [0, 256, 512]);
    png.sort_unstable();
    assert_eq!(png, [0, 256, 512]);
    let still = encoder
        .encode(surface(520, 19, 2), Quality::Competitive, 1)
        .expect("idle");
    assert!(still.tiles.is_empty() && still.copies.is_empty());
}
