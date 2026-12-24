use super::AccessUnit;

#[test]
fn units_are_found_behind_short_and_long_start_codes() {
    let stream = [
        0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1f, 7, 0, 0, 1, 0x68, 0xce, 0, 0, 1,
        0x65, 1, 0, 0, 3, 2,
    ];
    let unit = AccessUnit::split(&stream);
    let parameters = unit.parameters().expect("the stream carries parameters");
    assert_eq!(parameters.sequence, [0x67, 0x42, 0xc0, 0x1f, 7]);
    assert_eq!(parameters.picture, [0x68, 0xce]);
    assert_eq!(parameters.codec(), "avc1.42c01f");
    assert_eq!(unit.length_prefixed(), [0, 0, 0, 6, 0x65, 1, 0, 0, 3, 2]);
}

#[test]
fn a_frame_between_keyframes_has_no_parameters() {
    let unit = AccessUnit::split(&[0, 0, 0, 1, 0x41, 5, 6, 7]);
    assert_eq!(unit.parameters(), None);
    assert_eq!(unit.length_prefixed(), [0, 0, 0, 4, 0x41, 5, 6, 7]);
}
