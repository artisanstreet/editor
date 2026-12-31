use crate::core::desktop::decoder::Decoder;
use artisan_api::desktop::shared::Extent;

const PLAIN: [&[u8]; 2] = [include_bytes!("key.h264"), include_bytes!("delta.h264")];
const MAC: [&[u8]; 2] = [
    include_bytes!("mac-key.h264"),
    include_bytes!("mac-delta.h264"),
];

pub(super) async fn decodes_a_keyframe_and_the_change_after_it() {
    let small = Extent {
        width: 65,
        height: 33,
    };
    let double = Extent {
        width: 130,
        height: 66,
    };
    shows_each_frame(PLAIN, small).await;
    shows_each_frame(MAC, double).await;
}

async fn shows_each_frame([key, delta]: [&[u8]; 2], extent: Extent) {
    let mut decoder = Decoder::start(extent).expect("the decoder starts");
    for (unit, wanted) in [(key, [0xc0, 0x20, 0x40]), (delta, [0x20, 0xa0, 0xe0])] {
        let frame = decoder
            .decode(unit)
            .await
            .expect("the frame decodes")
            .expect("each frame is shown without waiting for the next");
        assert_eq!(frame.len(), (extent.width * extent.height * 4) as usize);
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
