use base64::{Engine as _, engine::general_purpose::STANDARD};
use editor_settings::management::picture::{Picture, ReadPictureError};
use image::{DynamicImage, GenericImageView as _, ImageFormat, Rgba, RgbaImage};
use std::io::Cursor;

fn saved(picture: &Picture) -> DynamicImage {
    let encoded = picture.encode().expect("prepare the chosen crop");
    let jpeg = encoded
        .strip_prefix("data:image/jpeg;base64,")
        .expect("profile updates carry JPEG data URLs");
    let bytes = STANDARD.decode(jpeg).expect("decode the profile update");
    image::load_from_memory_with_format(&bytes, ImageFormat::Jpeg)
        .expect("the saved picture should open as a JPEG")
}

#[test]
fn a_wide_picture_keeps_the_center_and_both_edges_available_for_the_saved_crop() {
    let source = RgbaImage::from_fn(9600, 180, |x, _| match x {
        0..180 => Rgba([255, 0, 0, 255]),
        9420.. => Rgba([0, 0, 255, 255]),
        4750..4850 => Rgba([0, 255, 0, 255]),
        _ => Rgba([0, 0, 0, 0]),
    });
    let mut bytes = Cursor::new(Vec::new());
    source.write_to(&mut bytes, ImageFormat::Png).unwrap();
    let mut picture = Picture::read(Cursor::new(bytes.into_inner())).unwrap();
    let center = saved(&picture);
    assert_eq!(center.dimensions(), (256, 256));
    let check = |image: &DynamicImage, x, expected: [u8; 3]| {
        let actual = image.get_pixel(x, 128);
        for (channel, target) in actual.0.into_iter().zip(expected) {
            assert!(
                channel.abs_diff(target) < 10,
                "{actual:?} instead of {expected:?}"
            );
        }
    };
    check(&center, 128, [0, 255, 0]);
    check(&center, 6, [255, 255, 255]);
    picture.adjust(0, 0, 40);
    check(&saved(&picture), 6, [0, 255, 0]);
    picture.adjust(-50, 0, 0);
    check(&saved(&picture), 128, [255, 0, 0]);
    picture.adjust(100, 0, 0);
    check(&saved(&picture), 128, [0, 0, 255]);
}

#[test]
fn a_damaged_photo_is_distinct_from_an_unrecognized_file() {
    assert!(matches!(
        Picture::read(Cursor::new(b"not an image")),
        Err(ReadPictureError::Format)
    ));
    assert!(matches!(
        Picture::read(Cursor::new(b"\x89PNG\r\n\x1a\n")),
        Err(ReadPictureError::Dimensions(_))
    ));
}
