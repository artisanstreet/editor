use crate::core::desktop::decoder::Decoder;
use artisan_api::desktop::shared::Extent;

const KEY: &[u8] = include_bytes!("key.h264");
const DELTA: &[u8] = include_bytes!("delta.h264");

pub(super) async fn decodes_a_keyframe_and_the_change_after_it() {
    let extent = Extent {
        width: 65,
        height: 33,
    };
    let mut decoder = Decoder::start(extent).expect("the decoder starts");
    for (unit, wanted) in [(KEY, [0xc0, 0x20, 0x40]), (DELTA, [0x20, 0xa0, 0xe0])] {
        let frame = decoder
            .decode(unit)
            .await
            .expect("the frame decodes")
            .expect("each frame is shown without waiting for the next");
        assert_eq!(frame.len(), 65 * 33 * 4);
        for pixel in frame.as_chunks::<4>().0 {
            let near = pixel
                .iter()
                .zip(wanted)
                .all(|(got, wanted)| got.abs_diff(wanted) <= 6);
            assert!(near, "decoded {pixel:?} instead of {wanted:?}");
        }
    }
}

#[tokio::test]
async fn the_system_decoder_shows_every_frame_at_once() {
    if Decoder::available().await {
        decodes_a_keyframe_and_the_change_after_it().await;
    }
}
