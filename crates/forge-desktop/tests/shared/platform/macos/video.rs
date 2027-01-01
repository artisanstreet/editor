use super::*;
use crate::frame::{Size, Surface};

fn units(stream: &[u8]) -> Vec<u8> {
    stream
        .windows(5)
        .filter(|window| window[..4] == START)
        .map(|window| window[4] & 0x1f)
        .collect()
}

fn picture(width: u32, height: u32, shade: u8) -> Image {
    let size = Size::new(width, height).unwrap();
    let mut bytes = vec![0; size.bytes()];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::try_from(index / 4 % 251).unwrap() ^ shade;
    }
    Image(Arc::new(Surface::new(size, bytes).unwrap()))
}

#[test]
fn length_prefixed_units_become_a_start_code_stream() {
    let stream = annex_b(&[vec![7]], &[0, 0, 0, 2, 5, 6, 0, 0, 0, 1, 9], 4);
    assert_eq!(
        stream,
        Some(vec![0, 0, 0, 1, 7, 0, 0, 0, 1, 5, 6, 0, 0, 0, 1, 9])
    );
    assert_eq!(annex_b(&[], &[0, 0, 0, 9, 1], 4), None, "a cut unit");
}

#[test]
fn a_key_picture_can_be_decoded_alone_and_the_next_one_refers_to_it() {
    let mut video = MacVideo::default();
    let key = video
        .encode(VideoCodec::H264, &picture(642, 362, 0), true, Some(20))
        .unwrap();
    let delta = video
        .encode(VideoCodec::H264, &picture(642, 362, 3), false, Some(20))
        .unwrap();
    let (key, delta) = (units(&key), units(&delta));
    assert_eq!(key[..2], [7, 8], "the parameters come first");
    assert!(key.contains(&5), "a key picture is complete");
    assert!(delta.contains(&1), "a later picture refers back");
    assert!(!delta.contains(&5), "a later picture is not a key picture");
}

#[test]
fn a_whole_picture_is_sent_only_when_it_is_asked_for() {
    let mut video = MacVideo::default();
    let whole = (0..300_u32)
        .filter(|index| {
            let shade = u8::try_from(index % 200).unwrap();
            let stream = video
                .encode(
                    VideoCodec::H264,
                    &picture(320, 200, shade),
                    *index == 0,
                    None,
                )
                .unwrap();
            units(&stream).contains(&5)
        })
        .collect::<Vec<_>>();
    assert_eq!(whole, [0], "unasked whole pictures make the video stutter");
}

#[test]
fn a_large_display_and_a_new_size_can_be_encoded() {
    let mut video = MacVideo::default();
    for (width, height) in [(3840, 2160), (5120, 2880), (6016, 3384)] {
        let stream = video
            .encode(VideoCodec::H264, &picture(width, height, 0), true, None)
            .unwrap();
        assert!(units(&stream).contains(&5), "{width}x{height}");
    }
}

#[test]
fn the_encoder_stays_inside_the_viewers_bandwidth() {
    let four_k = (3840, 2160);
    assert!(bits_per_second(four_k, Some(10)) <= 10 * MEGABIT);
    assert!(bits_per_second(four_k, None) > bits_per_second(four_k, Some(10)));
}
