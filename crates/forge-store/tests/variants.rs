use artisan_api::Edge;
use forge_store::{ImageVariant, Store};
use std::path::{Path, PathBuf};

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        width,
        height,
        image::Rgb([30, 60, 90]),
    ))
    .write_to(&mut bytes, image::ImageFormat::Png)
    .expect("the PNG encodes");
    bytes.into_inner()
}

fn copies(dir: &Path) -> Vec<PathBuf> {
    let variants = dir.join("variants");
    let Ok(shards) = std::fs::read_dir(&variants) else {
        return Vec::new();
    };
    shards
        .flat_map(|shard| std::fs::read_dir(shard.expect("a shard").path()).expect("a shard lists"))
        .map(|copy| copy.expect("a copy").path())
        .collect()
}

fn webp_size(bytes: &[u8]) -> (u32, u32) {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP)
        .expect("the copy is a WebP");
    (image.width(), image.height())
}

#[tokio::test]
async fn a_large_image_comes_back_as_a_webp_fitted_to_the_bucket_and_is_made_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let source = png(3000, 1500);
    let ImageVariant::Webp(first) = store
        .image_variant(source.clone(), Edge::fit(1000))
        .await
        .unwrap()
    else {
        panic!("a 3000px image asked for at 1000px was served whole");
    };
    assert_eq!(webp_size(&first), (1024, 512));
    let kept = copies(dir.path());
    assert_eq!(kept.len(), 1, "one copy per image and edge: {kept:?}");
    let marker = webp::Encoder::from_rgb(&[1, 2, 3], 1, 1)
        .encode_lossless()
        .to_vec();
    std::fs::write(&kept[0], &marker).unwrap();
    assert_eq!(
        store.image_variant(source, Edge::fit(1000)).await.unwrap(),
        ImageVariant::Webp(marker),
        "the second request made the copy again instead of reading it from disk"
    );
}

#[tokio::test]
async fn portrait_images_fit_their_long_edge() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let ImageVariant::Webp(copy) = store
        .image_variant(png(600, 2400), Edge::fit(512))
        .await
        .unwrap()
    else {
        panic!("a 2400px tall image asked for at 512px was served whole");
    };
    assert_eq!(webp_size(&copy), (128, 512));
}

#[tokio::test]
async fn small_animated_and_unknown_files_are_served_unchanged_and_never_copied() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut animated_png = png(4000, 100);
    let header = 8 + 25;
    let actl = [
        &8u32.to_be_bytes()[..],
        b"acTL",
        &2u32.to_be_bytes(),
        &0u32.to_be_bytes(),
        &[0, 0, 0, 0],
    ]
    .concat();
    animated_png.splice(header..header, actl);
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&[0x10, 0x27, 0x10, 0x27, 0, 0, 0]);
    let mut animated_webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
    animated_webp.extend_from_slice(&[10, 0, 0, 0, 0x02, 0, 0, 0]);
    for (name, source) in [
        ("small PNG", png(300, 200)),
        ("PNG exactly at the edge", png(512, 100)),
        ("animated PNG", animated_png),
        ("GIF", gif),
        ("animated WebP", animated_webp),
        ("text", b"not an image at all".to_vec()),
    ] {
        assert_eq!(
            store
                .image_variant(source.clone(), Edge::fit(512))
                .await
                .unwrap(),
            ImageVariant::Original(source),
            "{name}"
        );
    }
    assert_eq!(copies(dir.path()), <[PathBuf; 0]>::default());
}

#[tokio::test]
async fn blob_copies_come_from_the_stored_blob() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let blob = store
        .put_blob(
            webp::Encoder::from_rgb(&vec![200; 2000 * 1000 * 3], 2000, 1000)
                .encode_lossless()
                .to_vec(),
        )
        .await
        .unwrap();
    let Some(ImageVariant::Webp(copy)) = store
        .blob_variant(&blob.hash, Edge::fit(256))
        .await
        .unwrap()
    else {
        panic!("the 2000px blob was not resized");
    };
    assert_eq!(webp_size(&copy), (256, 128));
    let missing = artisan_api::BlobHash("ab".repeat(32));
    assert_eq!(
        store.blob_variant(&missing, Edge::fit(256)).await.unwrap(),
        None
    );
}
