use super::{ClipboardError, text, words};
use crate::shared::clipboard::ClipboardItem;

#[test]
fn text_survives_the_clipboard_with_its_line_breaks() {
    let copied = words("one\ntwo\r\n\u{1f600}");
    let expected: Vec<u16> = "one\r\ntwo\r\n\u{1f600}\0".encode_utf16().collect();
    let found: Vec<u16> = copied
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u16::from_le_bytes(*word))
        .collect();
    assert_eq!(found, expected, "Windows line breaks and an end mark");
    let mut padded = copied;
    padded.extend_from_slice(b"rubbish!");
    match text(&padded) {
        Ok(ClipboardItem::Text(text)) => assert_eq!(text.as_str(), "one\ntwo\n\u{1f600}"),
        other => panic!("expected text, not {other:?}"),
    }
}

#[test]
fn an_empty_text_is_not_an_item() {
    assert!(
        matches!(text(&[0, 0]), Err(ClipboardError::Empty)),
        "there is nothing to paste"
    );
}
