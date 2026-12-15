use super::{display_name, fallback, icon};
use artisan_api::BrowserIcon;
use image::ImageEncoder as _;

#[test]
fn executable_product_and_computer_make_a_version_free_browser_name() {
    assert_eq!(
        display_name(" Helium\r\n", "DESKTOP-71328"),
        "Helium Browser on DESKTOP-71328"
    );
    assert_eq!(
        display_name("Brave Browser", "Studio\tPC"),
        "Brave Browser on Studio PC"
    );
    assert_eq!(display_name("Google Chrome", "   "), "Google Chrome");
    assert_eq!(fallback("Chrome/159.0.0.0"), fallback("Chrome"));
    assert_eq!(fallback("My personal desktop"), fallback(""));
}

#[test]
fn the_stored_icon_keeps_its_pixels_and_rejects_incomplete_or_oversized_images() {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[64, 128, 255, 192], 1, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    let artwork = icon(&png).unwrap();
    let saved = serde_json::to_string(&artwork).unwrap();
    let loaded = serde_json::from_str::<BrowserIcon>(&saved).unwrap();
    assert_eq!(loaded.rgba().get(..4), Some([64, 128, 255, 192].as_slice()));
    serde_json::from_str::<BrowserIcon>(r#""YQ==""#).unwrap_err();
    let mut too_wide = Vec::new();
    image::codecs::png::PngEncoder::new(&mut too_wide)
        .write_image(&[0; 4100], 1025, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    icon(&too_wide).unwrap_err();
}
