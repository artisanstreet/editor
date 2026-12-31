use super::{RawPart, raw_answer, read_raw_answer};
use crate::{Reassembly, tunnel::CHUNK_RAW_BYTES};

#[test]
fn a_picture_larger_than_one_part_arrives_whole_when_its_parts_overtake() {
    let picture: Vec<u8> = (0..CHUNK_RAW_BYTES * 2 + 7)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    let answer = raw_answer("e12", &picture);
    let mut parts: Vec<Vec<u8>> = RawPart::split(5, &answer)
        .map(|part| part.encode())
        .collect();
    assert_eq!(parts.len(), 3);
    parts.swap(0, 2);
    let mut reassembly = Reassembly::new();
    let whole = parts
        .iter()
        .find_map(|part| {
            let part = RawPart::read(part).expect("a part is readable");
            reassembly.feed_raw("7", &part).expect("the parts fit")
        })
        .expect("every part arrived");
    assert_eq!(read_raw_answer(&whole), Some(("e12", picture.as_slice())));
}

#[test]
fn cut_off_or_foreign_bytes_are_not_raw_answers() {
    for bytes in [&b""[..], b"\x02", b"\x02\x05ab", b"{\"id\":\"e1\"}"] {
        assert_eq!(read_raw_answer(bytes), None, "{bytes:?}");
        assert_eq!(RawPart::read(bytes), None, "{bytes:?}");
    }
    assert_eq!(RawPart::read(b"\x03\x01\x02"), None);
}
