use super::{ThemeMode, gradient};
use editor_assets::AssetId;
use image::{ImageFormat, Rgba, RgbaImage};

fn encode(image: &RgbaImage) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).unwrap();
    png.into_inner()
}

#[test]
fn a_white_mark_is_centered_and_shaded_without_filling_its_cutouts() {
    let mut mark = RgbaImage::new(12, 8);
    for y in 0..8 {
        for x in [1, 2, 4] {
            let alpha = if x == 1 { 120 } else { 255 };
            mark.put_pixel(x, y, Rgba([255, 255, 255, alpha]));
        }
    }
    let bytes = encode(&mark);
    let light = gradient::paint(&bytes, ThemeMode::Light).unwrap();
    let dark = gradient::paint(&bytes, ThemeMode::Dark).unwrap();
    for image in [&light, &dark] {
        let [r, g, b, a] = image.pixel_at(5, 0).unwrap();
        assert_eq!([r, g, b, a], [g, g, g, 255]);
        assert!(
            image.pixel_at(5, 7).unwrap()[1] > g,
            "the light comes from below"
        );
        assert_eq!(
            image.pixel_at(6, 3).unwrap()[3],
            0,
            "the cutout is transparent"
        );
        assert_eq!(
            image.pixel_at(4, 3).unwrap()[3],
            120,
            "the edge stays antialiased"
        );
    }
    assert!(
        dark.pixel_at(5, 0).unwrap()[1] > light.pixel_at(5, 0).unwrap()[1],
        "dark surfaces get a brighter mark"
    );
}

#[test]
fn hairlines_survive_thumbnail_reduction_without_filling_wide_gaps() {
    let mut mark = RgbaImage::new(128, 128);
    for x in [24, 63, 103] {
        for y in 0..128 {
            mark.put_pixel(x, y, Rgba([255; 4]));
        }
    }
    let rendered = gradient::paint(&encode(&mark), ThemeMode::Light).unwrap();
    let result = RgbaImage::from_raw(128, 128, rendered.pixels().to_vec()).unwrap();
    let small = |image: &RgbaImage| {
        image::imageops::resize(image, 16, 16, image::imageops::FilterType::Triangle)
    };
    let original = small(&mark);
    let tinted = small(&result);
    assert!(
        tinted.get_pixel(7, 8)[3] > original.get_pixel(7, 8)[3],
        "thin strokes stay visible at the size of the project picker"
    );
    assert_eq!(tinted.get_pixel(5, 8)[3], 0, "the gap stays open");
}

#[test]
fn a_flat_background_does_not_erase_an_opaque_logos_detail() {
    let mut mark = RgbaImage::from_pixel(8, 8, Rgba([255, 255, 255, 255]));
    for y in 0..8 {
        for x in 0..4 {
            mark.put_pixel(x, y, Rgba([15, 38, 180, 255]));
        }
    }
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let image = gradient::paint(&encode(&mark), mode).unwrap();
        let ink = image.pixel_at(2, 4).unwrap();
        let paper = image.pixel_at(5, 4).unwrap();
        assert!(
            ink[1] < paper[1],
            "the silhouette survives on its opaque background"
        );
        assert!(
            image
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|&[r, g, b, _]| r == g && g == b),
            "colored artwork becomes grayscale throughout"
        );
    }
}

#[test]
fn repository_fallbacks_render_as_grayscale_shapes_with_transparent_surroundings() {
    for asset in [
        AssetId::SVGL_GIT,
        AssetId::SVGL_GITHUB,
        AssetId::SVGL_GITLAB,
        AssetId::SVGL_MICROSOFT_AZURE,
        AssetId::SIMPLE_ICONS_BITBUCKET,
        AssetId::SIMPLE_ICONS_GITEA,
        AssetId::SIMPLE_ICONS_CODEBERG,
        AssetId::SIMPLE_ICONS_SOURCEHUT,
    ] {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let svg = gradient::repository(asset, mode);
            let image = aqua_media::decode::decode_svg(svg.as_bytes(), 1024 * 1024).unwrap();
            let pixels = image.pixels().as_chunks::<4>().0;
            assert!(pixels.iter().any(|p| p[3] == 255), "{asset} is visible");
            assert!(
                pixels
                    .iter()
                    .all(|&[r, g, b, a]| a == 0 || (r == g && g == b)),
                "{asset} has a color cast in {mode:?}"
            );
            assert!(
                pixels.iter().any(|p| p[3] == 0),
                "{asset} keeps its silhouette"
            );
        }
    }
}
