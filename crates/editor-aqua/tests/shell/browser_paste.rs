#[path = "../../src/shell/application/browser_paste.rs"]
mod clipboard;

use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

#[test]
fn browser_png_becomes_an_rgba_clipboard_image_with_transparency() {
    let pixels = [30, 40, 50, 255, 200, 60, 20, 100];
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&pixels, 2, 1, ExtendedColorType::Rgba8)
        .unwrap();

    let pasted = clipboard::decode(&png).unwrap();
    assert_eq!((pasted.width(), pasted.height()), (2, 1));
    assert_eq!(pasted.rgba(), pixels);
}

#[test]
fn malformed_browser_image_is_recoverable() {
    assert!(matches!(
        clipboard::decode(b"\x89PNG\r\n\x1a\n"),
        Err(clipboard::DecodeError::Dimensions(_))
    ));
}
