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
async fn images_the_store_cannot_keep_become_notices_and_the_turn_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let junk = dir.path().join("junk.png");
    let huge = dir.path().join("huge.png");
    let fine = dir.path().join("fine.png");
    std::fs::write(&junk, b"not an image").unwrap();
    std::fs::write(&huge, gray_png(4097)).unwrap();
    std::fs::write(&fine, gray_png(2)).unwrap();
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
    let runs = fixture.settled().await;

    assert_eq!(runs[0].status(), RunStatus::Done, "{:?}", runs[0].error());
    for (index, why) in ["read", "keep", "keep"].into_iter().enumerate() {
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
    let ItemKind::Notice { text, .. } = fixture.by_native("image-2").await.kind else {
        unreachable!("checked above");
    };
    assert!(
        text.inline().unwrap().contains("16 megapixels"),
        "the notice says why: {text:?}"
    );
    assert!(matches!(
        fixture.by_native("image-3").await.kind,
        ItemKind::Image { .. }
    ));
    fixture.hub.shutdown();
}
