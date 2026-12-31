use super::{Encoder, Shape, software, yuv::Planes};
use crate::{
    frame::{Size, Surface},
    shared::platform::{Image, Video as _},
};
use artisan_api::desktop::shared::VideoCodec;
use openh264::{decoder::Decoder, formats::YUVSource as _};
use std::sync::Arc;

fn image(width: u32, height: u32, shade: u8) -> Image {
    let size = Size::new(width, height).expect("a valid video size");
    let pixels = [shade, shade, shade, 0].repeat((width * height) as usize);
    Image(Arc::new(
        Surface::new(size, pixels).expect("pixels fill the frame"),
    ))
}

fn brightness(decoder: &mut Decoder, bytes: &[u8]) -> (usize, usize, u8) {
    let picture = decoder
        .decode(bytes)
        .expect("decode a video frame")
        .expect("one picture per frame");
    let (width, height) = picture.dimensions();
    (width, height, picture.y()[0])
}

#[test]
fn pictures_survive_encoding_with_a_change_of_size_between_them() {
    let mut encoder = Encoder::default();
    let mut decoder = Decoder::new().unwrap();
    let mut show = |image: &Image, key| {
        let bytes = encoder
            .encode(VideoCodec::H264, image, key, Some(4))
            .unwrap();
        brightness(&mut decoder, &bytes)
    };
    let (width, height, white) = show(&image(320, 200, 255), true);
    assert_eq!((width, height), (320, 200));
    assert!(white.abs_diff(235) < 4, "{white} is not white");
    let (.., black) = show(&image(320, 200, 0), false);
    assert!(black.abs_diff(16) < 4, "{black} is not black");
    let (width, height, _) = show(&image(101, 67, 0), true);
    assert_eq!((width, height), (102, 68));
}

#[test]
fn a_display_too_large_for_the_processor_is_refused_not_cropped() {
    let shape = Shape::new((7680, 4320), None);
    assert!(matches!(
        software::Encoder::open(shape),
        Err(software::SoftwareError::TooLarge { .. })
    ));
}

#[test]
fn small_changes_of_speed_keep_the_running_encoder() {
    let shape = |mbps| Shape::new((1920, 1080), Some(mbps));
    assert!(shape(10).serves(shape(11)));
    assert!(!shape(10).serves(shape(20)));
}

#[test]
fn a_key_picture_can_be_asked_for_at_any_time() {
    let mut planes = Planes::default();
    let shape = Shape::new((64, 64), None);
    planes.fill((64, 64), &[9; 64 * 64 * 4]);
    let mut encoder = software::Encoder::open(shape).unwrap();
    let kinds = |bytes: &[u8]| -> Vec<u8> {
        bytes
            .windows(4)
            .filter(|window| window[..3] == [0, 0, 1])
            .map(|window| window[3] & 31)
            .collect()
    };
    encoder.encode(&planes, true).unwrap();
    assert!(!kinds(&encoder.encode(&planes, false).unwrap()).contains(&5));
    assert!(kinds(&encoder.encode(&planes, true).unwrap()).contains(&5));
}
