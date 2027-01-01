use super::*;

const PLAIN: &[u8] = include_bytes!("key.h264");
const MAC: &[u8] = include_bytes!("mac-key.h264");

fn sequence(stream: &[u8]) -> Vec<u8> {
    AccessUnit::split(stream)
        .parameters()
        .expect("the stream carries parameters")
        .sequence
}

fn promises_order(sequence: &[u8]) -> bool {
    let bytes = unescaped(&sequence[1..]);
    let mut reader = Reader {
        bytes: &bytes,
        at: 0,
    };
    let layout = layout(&mut reader).expect("the sequence can be read");
    matches!(layout.details, Details::Present { .. })
        && reader.bit() == Some(true)
        && reader.skip(1).is_some()
        && (0..4).all(|_| reader.number().is_some())
        && reader.number() == Some(0)
        && reader.number() == Some(layout.references)
}

#[test]
fn a_mac_picture_stops_asking_the_decoder_to_wait_for_later_ones() {
    assert!(
        !promises_order(&sequence(MAC)),
        "the recording asks to wait"
    );
    for stream in [MAC, PLAIN] {
        let shown = shown_at_once(stream);
        assert!(promises_order(&sequence(&shown)));
        assert_eq!(
            shown_at_once(&shown),
            shown,
            "a second pass changes nothing"
        );
    }
}

#[test]
fn video_that_cannot_be_read_reaches_the_decoder_unchanged() {
    let cut = [
        0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0xac, 0, 0, 0, 1, 0x68, 0xce,
    ];
    assert_eq!(shown_at_once(&cut), cut.as_slice());
    let delta = [0, 0, 0, 1, 0x41, 5, 6, 7];
    assert_eq!(shown_at_once(&delta), delta.as_slice());
}
