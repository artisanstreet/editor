use super::{Attachments, Source, State};
use artisan_api::{BlobHash, BlobRef, tls::Identity};
use axum::http::StatusCode;
use editor_core::ForgeClient;
use std::time::{Duration, Instant};
use test_support::editor::forge::{HeldRequest, StubForge};

fn noisy_png(edge: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(edge, edge, |x, y| {
        let mix = x
            .wrapping_mul(2_654_435_761)
            .wrapping_add(y.wrapping_mul(40_503));
        let [r, g, b, _] = mix.to_le_bytes();
        image::Rgba([r, g, b, 255])
    });
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("the test image encodes");
    png
}

fn stub_forge() -> (StubForge, Attachments) {
    let forge = editor_core::runtime::runtime().block_on(StubForge::serve(
        test_support::editor::forge::empty_state(),
        axum::Router::new(),
    ));
    let identity = Identity::generate("attachment-test").expect("identity");
    let client = ForgeClient::new(forge.address(), forge.fingerprint(), &identity).expect("client");
    (forge, Attachments::new(client))
}

fn upload_request(
    forge: &StubForge,
    attachments: &mut Attachments,
    assets: &aqua::images::ImageAssets,
) -> Option<HeldRequest> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        attachments.drain(assets);
        if let Some(request) = forge.try_take("PUT", "/blobs") {
            return Some(request);
        }
        if attachments.shake.is_some()
            || attachments
                .items
                .iter()
                .all(|item| matches!(item.state, State::Ready(_) | State::Failed(_)))
        {
            return None;
        }
        assert!(Instant::now() < deadline, "the image reaches Forge in time");
        std::thread::yield_now();
    }
}

fn settle(
    attachments: &mut Attachments,
    assets: &aqua::images::ImageAssets,
    settled: impl Fn(&Attachments) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !settled(attachments) {
        attachments.drain(assets);
        assert!(Instant::now() < deadline, "the attachments settle in time");
        std::thread::yield_now();
    }
}

fn stored(hash: &str) -> BlobRef {
    BlobRef {
        hash: BlobHash(hash.into()),
        bytes: 1,
    }
}

#[test]
fn a_dropped_image_with_pixels_past_128_mib_reaches_the_message() {
    use std::io::{Seek as _, SeekFrom, Write as _};

    let mut bmp = Vec::new();
    image::codecs::bmp::BmpEncoder::new(&mut bmp)
        .encode(
            &[224, 21, 19, 17, 53, 222],
            2,
            1,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    let pixels = u32::from_le_bytes(bmp[10..14].try_into().unwrap()) as usize;
    let offset = 128 * 1024 * 1024_u32;
    let size = offset + u32::try_from(bmp.len() - pixels).unwrap();
    bmp[2..6].copy_from_slice(&size.to_le_bytes());
    bmp[10..14].copy_from_slice(&offset.to_le_bytes());
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bmp[..pixels]).unwrap();
    file.seek(SeekFrom::Start(u64::from(offset))).unwrap();
    file.write_all(&bmp[pixels..]).unwrap();
    let source = Source::Path(file.path().to_owned());
    let webp = source.read().unwrap();
    assert_eq!(
        image::guess_format(&webp).unwrap(),
        image::ImageFormat::WebP
    );
    let decoded = image::load_from_memory(&webp).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (2, 1));

    let (forge, mut attachments) = stub_forge();
    let assets = aqua::images::ImageAssets::default();
    assert!(attachments.add(source, "panorama.bmp".into()));
    upload_request(&forge, &mut attachments, &assets)
        .unwrap()
        .respond(stored("ab"));
    settle(&mut attachments, &assets, |current| {
        current.ready_hashes() == Some(vec![BlobHash("ab".into())])
    });
}

#[test]
fn an_image_uploads_even_when_its_preview_cannot_be_shown() {
    let (forge, mut attachments) = stub_forge();
    assert!(attachments.add(Source::Bytes(noisy_png(1024)), "pasted.png".into()));
    let assets = aqua::images::ImageAssets::default();
    let deadline = Instant::now() + Duration::from_secs(60);
    while attachments.items[0].pending_preview.is_none() {
        attachments.drain(&assets);
        assert!(Instant::now() < deadline, "the image converts in time");
        std::thread::yield_now();
    }
    drop(assets);
    let elsewhere = aqua::images::ImageAssets::default();
    upload_request(&forge, &mut attachments, &elsewhere)
        .unwrap_or_else(|| {
            panic!(
                "the image never reached Forge: {:?}",
                attachments.items[0].state
            )
        })
        .respond(stored("ab"));
    settle(&mut attachments, &elsewhere, |attachments| {
        matches!(attachments.items[0].state, State::Ready(_))
    });
    assert_eq!(
        attachments.ready_hashes(),
        Some(vec![BlobHash("ab".into())]),
        "the image goes out with the message whether or not its preview shows"
    );
}

#[test]
fn pasting_an_image_again_after_its_upload_failed_uploads_it_again() {
    let (forge, mut attachments) = stub_forge();
    let assets = aqua::images::ImageAssets::default();
    let png = noisy_png(256);
    assert!(attachments.add(Source::Bytes(png.clone()), "pasted.png".into()));
    let first = upload_request(&forge, &mut attachments, &assets).expect("the first paste uploads");
    let during_upload = attachments.items[0].added + Duration::from_secs(2);
    assert!(
        attachments.items[0].waiting(during_upload),
        "a slow upload shimmers"
    );
    first.fail(StatusCode::SERVICE_UNAVAILABLE, "busy", "Forge is busy");
    settle(&mut attachments, &assets, |attachments| {
        matches!(attachments.items[0].state, State::Failed(_))
    });
    assert!(
        !attachments.items[0].waiting(during_upload),
        "failure stops the shimmer"
    );

    assert!(attachments.add(Source::Bytes(png), "pasted.png".into()));
    let retry = upload_request(&forge, &mut attachments, &assets)
        .expect("pasting the image again tries the upload again");
    let restarted = attachments.items[0].added;
    assert!(
        !attachments.items[0].waiting(restarted),
        "the new paste starts with a fresh delay"
    );
    let during_retry = restarted + Duration::from_secs(2);
    assert!(
        attachments.items[0].waiting(during_retry),
        "a slow retry shimmers"
    );
    retry.respond(stored("cd"));
    settle(&mut attachments, &assets, |attachments| {
        attachments
            .items
            .iter()
            .any(|item| matches!(item.state, State::Ready(_)))
    });
    assert_eq!(
        attachments.ready_hashes(),
        Some(vec![BlobHash("cd".into())]),
        "the retried image replaces the failed one"
    );
    assert!(
        !attachments.items[0].waiting(during_retry),
        "success stops the shimmer"
    );
}

#[test]
fn an_image_still_converting_after_a_second_shows_it_is_waiting() {
    let (_forge, mut attachments) = stub_forge();
    assert!(attachments.add(Source::Bytes(noisy_png(64)), "pasted.png".into()));
    let pasted = attachments.items[0].added;
    let deadline = attachments
        .waiting_deadline(pasted)
        .expect("the composer wakes when the shimmer is due");
    assert!(
        !attachments.items[0].waiting(pasted),
        "a fresh paste does not shimmer"
    );
    assert!(
        attachments.items[0].waiting(deadline),
        "the shimmer starts when the image has waited a second"
    );
    assert!(
        !attachments.items[0].waiting(deadline.checked_sub(Duration::from_millis(1)).unwrap()),
        "the composer wakes no later than the shimmer is due"
    );
    assert_eq!(
        attachments.waiting_deadline(deadline),
        None,
        "the render clock takes over without another composer wakeup"
    );
}

#[test]
fn waiting_for_restored_previews_does_not_block_a_new_paste() {
    let (forge, mut attachments) = stub_forge();
    let assets = aqua::images::ImageAssets::default();
    attachments.restore(BlobHash("first".into()));
    attachments.restore(BlobHash("second".into()));
    let first = forge.take("GET", "/blobs/first");
    let second = forge.take("GET", "/blobs/second");
    assert!(attachments.add(
        Source::Bytes(test_support::editor::forge::png(3)),
        "pasted.png".into()
    ));
    upload_request(&forge, &mut attachments, &assets)
        .expect("the paste can upload before the old previews arrive")
        .respond(stored("new"));
    settle(&mut attachments, &assets, |current| {
        current.ready_hashes().is_some()
    });
    assert_eq!(
        attachments.ready_hashes().unwrap(),
        ["first", "second", "new"].map(|hash| BlobHash(hash.into()))
    );
    first.respond_bytes("image/png", test_support::editor::forge::png(1));
    second.respond_bytes("image/png", test_support::editor::forge::png(2));
    settle(&mut attachments, &assets, |current| {
        current
            .items
            .iter()
            .all(|attachment| attachment.preview.is_some())
    });
}

#[test]
fn restoring_a_large_draft_loads_every_attachment_without_losing_its_order() {
    let (forge, mut attachments) = stub_forge();
    let assets = aqua::images::ImageAssets::default();
    let hashes: Vec<_> = (0..12)
        .map(|index| BlobHash(format!("copy-{index}")))
        .collect();
    for hash in &hashes {
        attachments.restore(hash.clone());
    }
    assert_eq!(attachments.ready_hashes().unwrap(), hashes);
    settle(&mut attachments, &assets, |current| {
        for hash in &hashes {
            if let Some(request) = forge.try_take("GET", &format!("/blobs/{}", hash.0)) {
                request.respond_bytes("image/png", test_support::editor::forge::png(70));
            }
        }
        current
            .items
            .iter()
            .all(|attachment| attachment.preview.is_some())
    });
    assert_eq!(attachments.ready_hashes().unwrap(), hashes);
}

#[test]
fn pasting_an_animated_file_does_not_flatten_it_to_the_clipboard_preview() {
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for shade in [0, 255, 127] {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    3,
                    2,
                    image::Rgba([shade, 20, 10, 255]),
                )))
                .unwrap();
        }
    }
    let paste = crate::encode::clipboard(&gif).unwrap();
    let (forge, mut attachments) = stub_forge();
    let assets = aqua::images::ImageAssets::default();
    assert!(attachments.add(Source::Clipboard(paste), "pasted.gif".into()));
    upload_request(&forge, &mut attachments, &assets)
        .unwrap()
        .respond(stored("animated"));
    settle(&mut attachments, &assets, |current| {
        current.items[0]
            .preview
            .as_ref()
            .is_some_and(aqua::images::ImageHandle::is_animated)
    });
}
