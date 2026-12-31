use super::to_webp;
use std::time::{Duration, Instant};

fn screenshot(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let cell = (x / 7).wrapping_mul(2_654_435_761) ^ (y / 11).wrapping_mul(40_503);
        let inked = cell % 5 == 0 && (x % 7 + y % 11) % 3 != 0;
        let [red, green, blue, _] = cell.to_le_bytes();
        if inked {
            image::Rgba([red / 2, green / 2, blue / 2, 255])
        } else if y < 64 {
            image::Rgba([32, 34, 40, 255])
        } else {
            image::Rgba([250, 250, 248, 255])
        }
    });
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("the test screenshot encodes");
    png
}

fn fastest_of_three(mut run: impl FnMut()) -> Duration {
    (0..3)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed()
        })
        .min()
        .expect("three runs happened")
}

#[test]
fn a_pasted_high_resolution_screenshot_converts_in_a_few_decodes_time() {
    let png = screenshot(3066, 1918);
    let mut attempts = Vec::new();
    while attempts.len() < 10 {
        let decode = fastest_of_three(|| {
            image::load_from_memory(&png).expect("the screenshot decodes");
        });
        let convert = fastest_of_three(|| {
            let webp = to_webp(&png).expect("the screenshot converts");
            let decoded = image::load_from_memory(&webp).expect("the WebP decodes");
            assert_eq!(
                (decoded.width(), decoded.height()),
                (2576, 1611),
                "the screenshot is sent at the display size"
            );
        });
        if convert < decode * 45 {
            return;
        }
        attempts.push(convert.as_secs_f64() / decode.as_secs_f64());
    }
    panic!(
        "converting a pasted screenshot always took over 45 times decoding it: {attempts:.1?}; the paste waits on it"
    );
}

fn changing_gif(count: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Finite(3))
            .unwrap();
        for index in 0..count {
            let pixels = image::RgbaImage::from_fn(17, 11, |x, y| {
                let changed = (x, y) == (1 + (index * 3) % 16, (index * 5) % 11);
                if changed {
                    image::Rgba([255, 0, 0, 255])
                } else if (x + y) % 4 == 0 {
                    image::Rgba([0, 0, 0, 0])
                } else {
                    image::Rgba([0, 45, 92, 255])
                }
            });
            encoder
                .encode_frame(image::Frame::from_parts(
                    pixels,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30 + (index % 4) * 10, 1),
                ))
                .unwrap();
        }
    }
    bytes
}

#[test]
fn long_attachments_preserve_every_frame_including_offsets_alpha_and_delays() {
    use image::AnimationDecoder as _;
    let gif = changing_gif(521);
    let bytes = to_webp(&gif).unwrap();
    let streamed = super::large_file(&mut std::io::Cursor::new(&gif))
        .unwrap()
        .unwrap();
    assert_eq!(streamed, bytes);
    let before = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&gif)).unwrap();
    let after = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
    let loops = |count| match count {
        image::metadata::LoopCount::Infinite => None,
        image::metadata::LoopCount::Finite(times) => Some(times.get()),
    };
    assert_eq!(
        loops(before.loop_count()).map(|repeats| repeats + 1),
        loops(after.loop_count())
    );
    let mut frames = after.into_frames();
    for before in before.into_frames() {
        let before = before.unwrap();
        let after = frames.next().unwrap().unwrap();
        assert_eq!(before.delay(), after.delay());
        assert_eq!(before.buffer(), after.buffer());
    }
    assert!(frames.next().is_none());
    assert_eq!(to_webp(&bytes).unwrap(), bytes);
}

#[test]
fn conversion_scales_the_whole_animation_when_its_encoded_transfer_would_be_too_large() {
    use image::{AnimationDecoder as _, ImageDecoder as _};
    let gif = changing_gif(36);
    let complete = to_webp(&gif).unwrap();
    let limit = complete.len() - 1;
    let webp = super::animation::encode(&gif, 17, limit).unwrap();
    let streamed = super::animation::encode_reader(
        &mut std::io::Cursor::new(&gif),
        aqua_media::decode::animation::AnimationFormat::Gif,
        17,
        limit,
    )
    .unwrap();
    assert_eq!(streamed, webp);
    assert!(webp.len() <= limit);
    let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(webp)).unwrap();
    assert!(decoder.dimensions().0 < 17);
    let frames = decoder.into_frames().collect_frames().unwrap();
    assert_eq!(frames.len(), 36);
    assert_eq!(
        frames.last().unwrap().delay(),
        image::Delay::from_numer_denom_ms(60, 1)
    );
}

#[test]
fn a_large_clipboard_image_is_previewed_small_and_sent_from_the_original() {
    let mut png = Vec::new();
    image::GrayImage::from_pixel(6096, 3072, image::Luma([200]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let paste = super::clipboard(&png).unwrap();
    assert!(paste.width() < 300);
    let webp = to_webp(paste.encoded().unwrap()).unwrap();
    let image = image::load_from_memory(&webp).unwrap();
    assert_eq!((image.width(), image.height()), (2576, 1298));
}
