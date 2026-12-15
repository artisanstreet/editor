use aqua::images::ImageAssets;
use artisan_api::{BlobHash, Edge};
use editor_core::BlobImage;
use std::cell::RefCell;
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

#[test]
fn mounted_transcript_images_survive_a_busy_queue_and_cache_turnover() {
    let mut forge = StubbedHost::start(empty_state(), axum::Router::new());
    forge.core.set_image_assets(ImageAssets::default());
    let shown = Edge::fit(700);
    let images = forge.host().blob_images();
    let mut views = Vec::new();
    for i in 0..24 {
        let hash = BlobHash(format!("photo-{i}"));
        let view = images.observe(&hash, shown);
        forge.host_mut().load_image(hash.clone(), shown, false);
        forge.host_mut().load_image(hash, shown, false);
        assert!(matches!(view.current(), Some(BlobImage::Loading)));
        if i != 7 {
            views.push((i, view));
        }
    }
    for (i, _) in &views {
        forge
            .take("GET", &format!("/blobs/photo-{i}"))
            .respond_bytes("image/png", png(*i));
    }
    forge.settle("every mounted copy is delivered", |_, _| {
        views
            .iter()
            .all(|(_, view)| matches!(view.current(), Some(BlobImage::Ready(_))))
    });
    assert!(forge.forge.try_take("GET", "/blobs/photo-7").is_none());
    assert!(
        images
            .lookup(&BlobHash("photo-7".to_owned()), shown)
            .is_none()
    );
    let first = BlobHash("photo-0".to_owned());
    let Some(BlobImage::Ready(image)) = images.lookup(&first, shown) else {
        panic!("the view lost its image during cache turnover");
    };
    let weak = image.downgrade();
    drop(image);
    drop(views);
    assert!(weak.upgrade().is_none());
}
