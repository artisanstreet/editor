use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn fetcher() -> MediaFetcher {
    MediaFetcher::new("test", |_| {
        Box::pin(async { Err(MediaLoadError::Fetch(source::MediaFailure::Missing)) })
    })
}

fn image_source() -> MediaSource {
    use base64::Engine as _;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
    )
    .into()
}

#[test]
fn retained_loader_publishes_after_consumer_drops_and_releases_cache_lease() {
    let loader = Images::new();
    let consumer = loader.clone();
    let fetcher = fetcher().owned_by(&[1], 1);
    let source = image_source();
    let assets = ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&wakes);
    let wake: aqua::mailbox::Wake = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    assert!(
        consumer
            .request(
                &fetcher,
                &source,
                "image",
                ImageSize::Original,
                1,
                Arc::clone(&wake)
            )
            .is_none()
    );
    drop(consumer);
    let image =
        test_support::wait::wait_for("the image to decode", test_support::wait::LIVENESS, || {
            loader.drain(&assets);
            loader.request(
                &fetcher,
                &source,
                "image",
                ImageSize::Original,
                2,
                Arc::clone(&wake),
            )
        })
        .unwrap();
    assert!(matches!(
        image.status(),
        ImageStatus::Ready {
            width: 2,
            height: 1
        }
    ));
    assert!(wakes.load(Ordering::SeqCst) > 0);
    drop(image);
    fetcher.retain_resources(&[]);
    assert_eq!(assets.stats().images, 0);
}

#[test]
fn a_drained_loader_wakes_once_per_image_and_stays_quiet_when_rebound() {
    let loader = Images::new();
    let fetcher = fetcher().owned_by(&[1], 1);
    let assets = ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let (signal, signals) = std::sync::mpsc::channel();
    let bind = || {
        let signal = signal.clone();
        loader
            .state
            .borrow()
            .delivery
            .mailbox()
            .set_waker(Arc::new(move || match signal.send(()) {
                Ok(()) | Err(std::sync::mpsc::SendError(())) => {}
            }));
    };
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    bind();
    for (waiter, shade) in [(1, 10), (2, 20)] {
        assert!(
            loader
                .request(
                    &fetcher,
                    &MediaSource::from(test_support::editor::forge::png_data_url(shade)),
                    "image",
                    ImageSize::Original,
                    waiter,
                    Arc::clone(&wake)
                )
                .is_none()
        );
        signals
            .recv_timeout(test_support::wait::LIVENESS)
            .expect("a finished fetch wakes the window");
        assert!(loader.drain(&assets));
        assert_eq!(
            test_support::editor::wake::rebinding_wakes(loader.state.borrow().delivery.mailbox()),
            0,
            "rebinding a drained loader woke the window"
        );
        bind();
    }
}

#[test]
fn same_source_shares_pending_work_and_stops_when_the_last_owner_goes() {
    let loader = Images::new();
    let fetcher = fetcher();
    let first = fetcher.clone().owned_by(&[1], 1);
    let second = fetcher.clone().owned_by(&[2], 1);
    let source = image_source();
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    assert!(
        loader
            .request(
                &first,
                &source,
                "before",
                ImageSize::Original,
                1,
                Arc::clone(&wake)
            )
            .is_none()
    );
    assert!(
        loader
            .request(
                &second,
                &source,
                "after",
                ImageSize::Original,
                2,
                Arc::clone(&wake)
            )
            .is_none()
    );
    assert_eq!(loader.state.borrow().jobs.len(), 1);
    fetcher.retain_resources(&[vec![2]]);
    loader.poll_assets();
    assert_eq!(loader.state.borrow().jobs.len(), 1);
    fetcher.retain_resources(&[]);
    loader.poll_assets();
    assert!(loader.state.borrow().jobs.is_empty());
}

#[test]
fn discarded_generation_cannot_replace_new_cached_result() {
    let fetcher = fetcher().owned_by(&[1], 1);
    let source = image_source();
    let key = cache_key(&fetcher, &source, "image", ImageSize::Original);
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    let Load::Start(old) =
        fetcher
            .resources()
            .load::<ImageLoader>(fetcher.owner(), &key, 1, Arc::clone(&wake))
    else {
        panic!("first ticket")
    };
    fetcher.retain_resources(&[]);
    let Load::Start(new) =
        fetcher
            .resources()
            .load::<ImageLoader>(fetcher.owner(), &key, 2, Arc::clone(&wake))
    else {
        panic!("new ticket")
    };
    assert!(!old.publish(Err(ImageError::Cancelled), drop));
    assert!(new.publish(Err(ImageError::Load(MediaLoadError::Invalid)), drop));
    assert!(matches!(
        fetcher
            .resources()
            .load::<ImageLoader>(fetcher.owner(), &key, 3, wake),
        Load::Ready(Err(ImageError::Load(MediaLoadError::Invalid)))
    ));
}

#[test]
fn dropping_last_loader_cancels_its_pending_entry() {
    let fetcher = fetcher().owned_by(&[1], 1);
    let source = image_source();
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    let loader = Images::new();
    assert!(
        loader
            .request(
                &fetcher,
                &source,
                "image",
                ImageSize::Original,
                1,
                Arc::clone(&wake)
            )
            .is_none()
    );
    drop(loader);
    let key = cache_key(&fetcher, &source, "image", ImageSize::Original);
    assert!(matches!(
        fetcher
            .resources()
            .load::<ImageLoader>(fetcher.owner(), &key, 2, wake),
        Load::Start(_)
    ));
}

#[test]
fn stale_job_cleanup_does_not_cancel_replacement_generation() {
    let fetcher = fetcher().owned_by(&[1], 1);
    let source = image_source();
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    let old = Images::new();
    let replacement = Images::new();
    assert!(
        old.request(
            &fetcher,
            &source,
            "image",
            ImageSize::Original,
            1,
            Arc::clone(&wake)
        )
        .is_none()
    );
    fetcher.retain_resources(&[]);
    assert!(
        replacement
            .request(
                &fetcher,
                &source,
                "image",
                ImageSize::Original,
                2,
                Arc::clone(&wake)
            )
            .is_none()
    );
    old.clear();
    let key = cache_key(&fetcher, &source, "image", ImageSize::Original);
    assert!(matches!(
        fetcher
            .resources()
            .load::<ImageLoader>(fetcher.owner(), &key, 3, wake),
        Load::Pending
    ));
    assert_eq!(replacement.state.borrow().jobs.len(), 1);
}

#[test]
fn url_cache_entries_are_scoped_to_item_revision() {
    let base = fetcher();
    let first = base.clone().owned_by(&[42], 1);
    let second = base.clone().owned_by(&[42], 2);
    let source: MediaSource = "https://example.invalid/image.png".to_owned().into();
    let first_key = cache_key(&first, &source, "image", ImageSize::Original);
    let second_key = cache_key(&second, &source, "image", ImageSize::Original);
    let wake: aqua::mailbox::Wake = Arc::new(|| {});
    let Load::Start(first_ticket) =
        base.resources()
            .load::<ImageLoader>(first.owner(), &first_key, 1, Arc::clone(&wake))
    else {
        panic!("first revision")
    };
    assert!(first_ticket.publish(Err(ImageError::Load(MediaLoadError::Invalid)), drop));
    let Load::Start(second_ticket) =
        base.resources()
            .load::<ImageLoader>(second.owner(), &second_key, 2, Arc::clone(&wake))
    else {
        panic!("second revision must load")
    };
    assert!(second_ticket.publish(Err(ImageError::Cancelled), drop));
    assert!(matches!(
        base.resources()
            .load::<ImageLoader>(first.owner(), &first_key, 3, Arc::clone(&wake)),
        Load::Ready(Err(ImageError::Load(MediaLoadError::Invalid)))
    ));
    assert!(matches!(
        base.resources()
            .load::<ImageLoader>(second.owner(), &second_key, 4, wake),
        Load::Ready(Err(ImageError::Cancelled))
    ));
}

#[test]
fn remote_images_start_loading_in_each_message_without_a_click() {
    let loader = Images::new();
    let fetcher = fetcher();
    let source = MediaSource::from("https://192.0.2.1/switch.gif".to_owned());
    for id in [1, 2] {
        let message = fetcher
            .clone()
            .owned_by(&[id], 1)
            .showing(&format!("item-{id}"));
        assert!(
            loader
                .request(
                    &message,
                    &source,
                    "image",
                    ImageSize::Original,
                    id,
                    Arc::new(|| {})
                )
                .is_none()
        );
        let audio = MediaSource::from("https://192.0.2.1/audio.mp3".to_owned());
        assert!(message.waits_for_consent(&audio));
    }
    assert_eq!(loader.state.borrow().jobs.len(), 2);
    loader.clear();
}

fn forge_error(failure: editor_core::client::CallFailure) -> editor_core::client::CallError {
    editor_core::client::CallError {
        forge: editor_core::client::ForgeName::Unnamed,
        method: reqwest::Method::GET,
        path: "/threads/thread/resource".into(),
        failure: Box::new(failure),
    }
}

#[test]
fn an_image_too_large_to_carry_says_so_and_offers_no_try_again() {
    use artisan_api::{ApiError, Failure, Limited, ResourceFailure};
    use editor_core::client::{CallFailure, ReadBodyError, ResponseError};

    let refused = Failure::Resource(ResourceFailure::TooLarge {
        subject: Limited::File,
        actual: Some(60 * 1024 * 1024),
        limit: artisan_api::TUNNEL_BODY_MAX_BYTES as u64,
    });
    let message = refused.to_string();
    for error in [
        forge_error(CallFailure::Read(ReadBodyError::TooLarge {
            limit: artisan_api::TUNNEL_BODY_MAX_BYTES,
        })),
        forge_error(CallFailure::Answer(ResponseError::Refused {
            status: reqwest::StatusCode::BAD_REQUEST,
            error: ApiError::new(refused, message),
        })),
    ] {
        let shown = ImageError::Load(MediaLoadError::from(error));
        assert_eq!(shown.summary(), "Too large to preview");
        assert!(
            !shown.retryable(),
            "trying a too-large image again can never work"
        );
    }
}

#[test]
fn animation_larger_than_the_resource_cache_plays_until_its_message_is_released() {
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for shade in [0, 255] {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    1,
                    1,
                    image::Rgba([shade, 0, 0, 255]),
                )))
                .unwrap();
        }
    }
    gif[6..8].copy_from_slice(&2048_u16.to_le_bytes());
    gif[8..10].copy_from_slice(&1024_u16.to_le_bytes());
    let bytes: Arc<[u8]> = gif.into();
    let fetcher = MediaFetcher::new("test", move |_| {
        let bytes = Arc::clone(&bytes);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let loader = Images::new();
    let assets = ImageAssets::new(aqua::images::ImageAssetBudget::editor());
    let source = MediaSource::from("demo.gif".to_owned());
    let image = test_support::wait::wait_for(
        "the animation to load",
        test_support::wait::LIVENESS,
        || {
            loader.drain(&assets);
            loader.request(
                &fetcher,
                &source,
                "image",
                ImageSize::Original,
                1,
                Arc::new(|| {}),
            )
        },
    )
    .unwrap();
    assert!(image.is_animated());
    drop(image);
    fetcher.retain_resources(&[]);
    assert_eq!(assets.stats().decoded_bytes, 0);
}

#[test]
fn scrolling_away_cancels_a_fetch_only_after_the_last_view_leaves() {
    let loader = Images::new();
    let fetcher = fetcher().owned_by(&[1], 1);
    let source = image_source();
    for waiter in [1, 2] {
        assert!(
            loader
                .request(
                    &fetcher,
                    &source,
                    "image",
                    ImageSize::Original,
                    waiter,
                    Arc::new(|| {})
                )
                .is_none()
        );
    }
    loader.release(&fetcher, &source, "image", ImageSize::Original, 1);
    assert_eq!(loader.state.borrow().jobs.len(), 1);
    loader.release(&fetcher, &source, "image", ImageSize::Original, 2);
    assert!(loader.state.borrow().jobs.is_empty());
}

#[test]
fn a_second_visible_still_uses_less_detail_when_the_pair_would_overflow() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(768, 512)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let bytes: Arc<[u8]> = png.into_inner().into();
    let requests = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&requests);
    let fetcher = MediaFetcher::new("test", move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        let bytes = Arc::clone(&bytes);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let budget = aqua::ImageAssetBudget {
        decoded_bytes: 5 * 512 * 1024,
        ..aqua::ImageAssetBudget::editor()
    };
    let assets = ImageAssets::new(budget);
    let loader = Images::new();
    let load = |path: &str, waiter| {
        let source = MediaSource::from(path.to_owned());
        test_support::wait::wait_for("visible image to fit", test_support::wait::LIVENESS, || {
            loader.drain(&assets);
            loader.preview(
                &fetcher,
                &source,
                path,
                ImageSize::Fit(artisan_api::Edge::fit(768)),
                waiter,
                Arc::new(|| {}),
            )
        })
        .unwrap()
    };
    let first = load("before.png", 1);
    let second = load("after.png", 2);
    assert!(matches!(
        first.handle.status(),
        ImageStatus::Ready {
            width: 768,
            height: 512
        }
    ));
    assert!(
        matches!(second.handle.status(), ImageStatus::Ready { width, height } if width < 768 && height < 512)
    );
    assert_eq!(first.dimensions, second.dimensions);
    assert!(assets.stats().decoded_bytes <= budget.decoded_bytes);
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}

#[test]
fn every_visible_animation_survives_cache_pressure_and_releases_with_its_last_view() {
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for i in 0..520 {
            let shade = if i % 2 == 0 { 255 } else { 0 };
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    1,
                    1,
                    image::Rgba([shade, 0, 0, 255]),
                )))
                .unwrap();
        }
    }
    gif[6..8].copy_from_slice(&1048_u16.to_le_bytes());
    gif[8..10].copy_from_slice(&392_u16.to_le_bytes());
    let bytes: Arc<[u8]> = gif.into();
    let count = Arc::new(AtomicUsize::new(0));
    let requests = Arc::clone(&count);
    let fetcher = MediaFetcher::new("test", move |_| {
        requests.fetch_add(1, Ordering::SeqCst);
        let bytes = Arc::clone(&bytes);
        Box::pin(async move { Ok(bytes) })
    })
    .owned_by(&[1], 1);
    let loader = Images::new();
    let assets = ImageAssets::adaptive(aqua::ImageAssetBudget {
        images: 2,
        decoded_bytes: 1024 * 1024,
        pending_bytes: 512,
        ..aqua::ImageAssetBudget::editor()
    });
    let sources: Vec<_> = (0..19)
        .map(|index| MediaSource::from(format!("demo-{index}.gif")))
        .collect();
    let load = |index: usize| {
        test_support::wait::wait_for(
            "the visible animation",
            test_support::wait::LIVENESS,
            || {
                loader.drain(&assets);
                loader.request(
                    &fetcher,
                    &sources[index],
                    "image",
                    ImageSize::Original,
                    index as u64,
                    Arc::new(|| {}),
                )
            },
        )
        .unwrap()
    };
    let ids: Vec<_> = (0..sources.len())
        .map(|index| {
            let image = load(index);
            assert!(image.is_animated());
            image.id()
        })
        .collect();
    for (index, source) in sources.iter().enumerate() {
        assert_eq!(load(index).id(), ids[index]);
        loader.release(&fetcher, source, "image", ImageSize::Original, index as u64);
    }
    assert_eq!(count.load(Ordering::SeqCst), sources.len());
    assert_eq!(assets.stats().decoded_bytes, 0);
}
