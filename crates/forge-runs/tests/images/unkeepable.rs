use super::*;
use image::ImageEncoder as _;

fn gray_png(side: u32) -> Vec<u8> {
    let pixels = vec![0u8; usize::try_from(side * side).unwrap()];
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&pixels, side, side, image::ExtendedColorType::L8)
        .unwrap();
    png
}

#[tokio::test]
async fn large_outputs_are_fitted_and_only_missing_or_corrupt_images_become_notices() {
    let dir = tempfile::tempdir().unwrap();
    let junk = dir.path().join("junk.png");
    let huge = dir.path().join("huge.png");
    let fine = dir.path().join("fine.png");
    std::fs::write(&junk, b"not an image").unwrap();
    std::fs::write(&huge, gray_png(4097)).unwrap();
    std::fs::write(&fine, gray_png(2)).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&fine)
        .unwrap()
        .set_len(forge_store::MAX_BLOB_BYTES as u64 + 1)
        .unwrap();
    let paths = [dir.path().join("missing.png"), junk, huge, fine];
    let script_paths = paths.clone();
    let fixture = fixture(Arc::new(move |_, io| {
        let paths = script_paths.clone();
        Box::pin(async move {
            for (index, path) in paths.into_iter().enumerate() {
                io.emit(EngineEvent::Image {
                    key: format!("image-{index}"),
                    parent: None,
                    path,
                    caption: None,
                })
                .await;
            }
            io.emit(reply("answer", "Done.")).await;
            Outcome::done()
        })
    }))
    .await;

    fixture
        .hub
        .send_message(&fixture.thread_id, message("draw"))
        .await
        .unwrap();
    let runs = fixture.settled_runs().await;

    assert_eq!(runs[0].status(), RunStatus::Done, "{:?}", runs[0].error());
    for (index, why) in ["read", "keep"].into_iter().enumerate() {
        let item = fixture.by_native(&format!("image-{index}")).await;
        let ItemKind::Notice { text, .. } = item.kind else {
            panic!("image {index} is shown as a notice: {:?}", item.kind);
        };
        let text = text.inline().unwrap();
        assert!(
            text.contains(why) && text.contains(&paths[index].display().to_string()),
            "{text}"
        );
    }
    for (index, side) in [(2, 4096), (3, 2)] {
        let item = fixture.by_native(&format!("image-{index}")).await;
        let ItemKind::Image { blob, .. } = item.kind else {
            panic!("a valid large image became {:?}", item.kind);
        };
        let path = fixture.hub.store().blob_path(&blob).unwrap();
        assert_eq!(image::image_dimensions(path).unwrap(), (side, side));
    }
    assert_eq!(image::image_dimensions(&paths[2]).unwrap(), (4097, 4097));
    fixture.hub.shutdown();
}
