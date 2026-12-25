use super::{check, from_bitmap, to_bitmap};
use image::{ImageEncoder as _, codecs::png::PngEncoder};

const PIXELS: [u8; 24] = [
    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 128, 1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 0,
];

fn png() -> Vec<u8> {
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&PIXELS, 3, 2, image::ExtendedColorType::Rgba8)
        .expect("a picture can be stored");
    png
}

#[test]
fn a_picture_survives_the_bitmap_format_with_its_transparency() {
    let bitmap = to_bitmap(&png()).expect("a picture becomes a bitmap");
    let repeated = [&bitmap[..124], &bitmap[40..52], &bitmap[124..]].concat();
    for bitmap in [bitmap, repeated] {
        let back = from_bitmap(&bitmap).expect("a bitmap becomes a picture");
        let pixels = image::load_from_memory(&back)
            .expect("the picture opens")
            .into_rgba8();
        assert_eq!(pixels.dimensions(), (3, 2));
        assert_eq!(pixels.as_raw().as_slice(), PIXELS);
    }
}

#[test]
fn a_bitmap_whose_unused_byte_is_zero_is_not_invisible() {
    let mut bitmap: Vec<u8> = [40_u32, 1, 1, 1 | 32 << 16, 0, 4, 0, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    bitmap.extend_from_slice(&[30, 20, 10, 0]);
    let picture = from_bitmap(&bitmap).expect("a plain bitmap opens");
    let pixels = image::load_from_memory(&picture)
        .expect("the picture opens")
        .into_rgba8();
    assert_eq!(pixels.as_raw().as_slice(), [10, 20, 30, 255]);
}

#[test]
fn rubbish_is_refused() {
    assert!(check(b"not a picture").is_err(), "a false picture");
    assert!(from_bitmap(&[0; 64]).is_err(), "a false bitmap");
}
