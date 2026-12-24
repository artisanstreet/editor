use super::{Error, LIMIT, decode};

#[test]
fn clipboard_stops_at_nul_and_limits_decoded_utf8() {
    let mut text: Vec<_> = "Hello 🌍".encode_utf16().collect();
    assert!(matches!(decode(&text), Err(Error::Unterminated)));
    text.extend([0, 0xd800]);
    assert_eq!(decode(&text).expect("terminated text"), "Hello 🌍");
    let mut multi = vec![0x3042; LIMIT / 3 + 1];
    multi.push(0);
    assert!(matches!(decode(&multi), Err(Error::TooLarge)));
    assert!(matches!(decode(&[0xd800, 0]), Err(Error::Text(_))));
}
