use aqua::images::ImageAssets;
use artisan_api::{BlobHash, Edge};
use editor_core::BlobImage;
use std::cell::RefCell;
use std::time::Duration;
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::{empty_state, png};

#[test]
fn transcript_copies_ask_for_their_edge_and_the_viewer_alone_holds_the_original() {
    let mut forge = StubbedHost::start(empty_state(), axum::Router::new());
    forge.core.set_image_assets(ImageAssets::default());
    let hash = BlobHash("photo".into());
    let shown = Edge::fit(700);
    forge.host_mut().load_image(hash.clone(), shown, false);
    let copy = forge.take("GET", "/blobs/photo");
    assert_eq!(copy.query(), Some("edge=768"));
    copy.respond_bytes("image/png", png(10));
    forge.settle("the display copy decodes", |core, host| {
        matches!(
            core.host(host).and_then(|data| data.image(&hash, shown)),
            Some(BlobImage::Ready(_))
        )
    });

    let images = forge.host().blob_images();
    forge.host_mut().load_original(hash.clone());
    assert!(matches!(
        images.take_original(&hash),
        Some(BlobImage::Loading)
    ));
    let original = forge.take("GET", "/blobs/photo");
    assert_eq!(
        original.query(),
        None,
        "the viewer asked for a resized copy"
    );
    original.respond_bytes("image/png", png(20));
    let taken = RefCell::new(None);
    forge.settle("the original decodes", |_, _| {
        match images.take_original(&hash) {
            Some(BlobImage::Loading) => false,
            other => {
                *taken.borrow_mut() = other;
                true
            }
        }
    });
    let Some(BlobImage::Ready(original)) = taken.into_inner() else {
        panic!("the original did not decode");
    };
    assert!(images.take_original(&hash).is_none());
    assert!(matches!(
        forge.host().image(&hash, shown),
        Some(BlobImage::Ready(copy)) if copy.id() != original.id()
    ));
    let kept = original.downgrade();
    drop(original);
    assert!(
        kept.upgrade().is_none(),
        "the full-size image outlived the viewer"
    );
}

const SOONER_THAN_THE_BLOB_TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn closing_the_viewer_stops_fetching_its_original() {
    let mut forge = StubbedHost::start(empty_state(), axum::Router::new());
    forge.core.set_image_assets(ImageAssets::default());
    let hash = BlobHash("photo".into());
    let images = forge.host().blob_images();
    forge.host_mut().load_original(hash.clone());
    let original = forge.take("GET", "/blobs/photo");
    images.release_original(&hash);
    assert!(images.take_original(&hash).is_none());
    original.wait_abandoned(
        "the closed viewer's original download to stop",
        SOONER_THAN_THE_BLOB_TIMEOUT,
    );
}
