use super::{Encoder, Machine, Planes, Shape, hardware};
use crate::{
    frame::{Size, Surface},
    shared::platform::{Image, Video as _},
};
use artisan_api::desktop::shared::VideoCodec;
use openh264::{decoder::Decoder, formats::YUVSource as _};
use std::sync::Arc;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

fn picture(shade: u8) -> Vec<u8> {
    (0..WIDTH * HEIGHT)
        .flat_map(|index| {
            if index % WIDTH < WIDTH / 2 {
                [shade; 4]
            } else {
                [255 - shade; 4]
            }
        })
        .collect()
}

fn check(mut encode: impl FnMut(u8, bool) -> Vec<u8>) {
    let mut decoder = Decoder::new().expect("the decoder starts");
    for (index, shade) in [40, 90, 200].into_iter().enumerate() {
        let stream = encode(shade, index == 0);
        let shown = decoder
            .decode(&stream)
            .expect("the stream is H.264")
            .expect("every picture is shown at once");
        assert_eq!(shown.dimensions(), (1280, 720), "the size stays");
        let expected = 16 + i32::from(shade) * 219 / 255;
        let found = i32::from(shown.y()[360 * shown.strides().0 + 320]);
        assert!(
            (found - expected).abs() <= 6,
            "picture {index} is {found} bright, not {expected}"
        );
    }
}

#[test]
fn pictures_come_back_from_video_one_by_one() {
    let mut encoder = Encoder::default();
    check(|shade, key| {
        let size = Size::new(WIDTH, HEIGHT).expect("a normal size");
        let surface = Surface::new(size, picture(shade)).expect("a whole picture");
        encoder
            .encode(VideoCodec::H264, &Image(Arc::new(surface)), key, Some(8))
            .expect("a picture is encoded")
    });
}

#[test]
#[ignore = "needs a graphics card that encodes H.264"]
fn the_graphics_card_encodes_pictures_one_by_one() {
    let shape = Shape::new((WIDTH, HEIGHT), Some(8));
    let encoder = hardware::Encoder::open(shape).expect("the graphics card encodes H.264");
    let mut machine = Machine::Hardware(Box::new(encoder));
    let mut planes = Planes::default();
    check(|shade, key| {
        planes.fill((WIDTH, HEIGHT), &picture(shade));
        machine.encode(&planes, key).expect("a picture is encoded")
    });
}
