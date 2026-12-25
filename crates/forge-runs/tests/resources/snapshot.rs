use super::*;
use crate::resources::{ResourceError, Written, without_verbatim_prefix};
use std::path::Path;

async fn kept(fixture: &Fixture, item: &ItemId, written: &Written) -> Vec<u8> {
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let snapshot = fixture.hub.store().resource_snapshot_target(
        &fixture.thread_id,
        item,
        &written.path,
        written.from_home,
    );
    assert!(
        snapshot.is_some_and(|path| path.is_file()),
        "the reply's image was kept before the reply was saved"
    );
    fixture
        .hub
        .read_resource(&thread, Some(item), written)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_a_reply_shows_outlives_its_file_and_later_versions() {
    let fixture = fixture(Arc::new(|turn, io| {
        Box::pin(async move {
            let key = format!("reply-{}", turn.input.text);
            let text = "[Latest](shots/latest.png)";
            io.emit(reply(&key, text)).await;
            Outcome::done()
        })
    }))
    .await;
    let shots = fixture.dir.path().join("shots");
    std::fs::create_dir_all(&shots).unwrap();
    let written = Written {
        path: "shots/latest.png".to_owned(),
        from_home: false,
    };

    std::fs::write(shots.join("latest.png"), b"first render").unwrap();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("one"))
        .await
        .unwrap();
    fixture.settled().await;
    let first = fixture.by_native("reply-one").await.id;
    assert_eq!(kept(&fixture, &first, &written).await, b"first render");

    std::fs::write(shots.join("latest.png"), b"second render").unwrap();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("two"))
        .await
        .unwrap();
    fixture.settled().await;
    let second = fixture.by_native("reply-two").await.id;
    assert_eq!(kept(&fixture, &second, &written).await, b"second render");

    std::fs::remove_dir_all(&shots).unwrap();
    assert_eq!(kept(&fixture, &first, &written).await, b"first render");
    assert_eq!(kept(&fixture, &second, &written).await, b"second render");
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        fixture.hub.read_resource(&thread, None, &written).await,
        Err(ResourceError::Missing)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_linked_with_an_escaped_space_is_shown_and_kept() {
    let fixture = fixture(Arc::new(|turn, io| {
        Box::pin(async move {
            let key = format!("reply-{}", turn.input.text);
            let text = "![Cut stone](renders/Cut%20stone.png) ![Literal](renders/Raw%20stone.png)";
            io.emit(reply(&key, text)).await;
            Outcome::done()
        })
    }))
    .await;
    let renders = fixture.dir.path().join("renders");
    std::fs::create_dir_all(&renders).unwrap();
    std::fs::write(renders.join("Cut stone.png"), b"cut stone").unwrap();
    std::fs::write(renders.join("Raw stone.png"), b"spaced name").unwrap();
    std::fs::write(renders.join("Raw%20stone.png"), b"literal name").unwrap();
    let escaped = Written {
        path: "renders/Cut%20stone.png".to_owned(),
        from_home: false,
    };
    let literal = Written {
        path: "renders/Raw%20stone.png".to_owned(),
        from_home: false,
    };

    fixture
        .hub
        .send_message(&fixture.thread_id, message("one"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply-one").await.id;
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fixture
            .hub
            .read_resource(&thread, None, &escaped)
            .await
            .unwrap(),
        b"cut stone"
    );
    assert_eq!(
        fixture
            .hub
            .read_resource(&thread, None, &literal)
            .await
            .unwrap(),
        b"literal name"
    );

    std::fs::remove_dir_all(&renders).unwrap();
    assert_eq!(kept(&fixture, &item, &escaped).await, b"cut stone");
    assert_eq!(kept(&fixture, &item, &literal).await, b"literal name");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gallery_keeps_late_images_and_large_files_after_the_originals_are_removed() {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let fixture = fixture(Arc::new(|_, io| {
        Box::pin(async move {
            let links = (0..34)
                .map(|i| format!("![frame {i}](shots/{i}.png)"))
                .collect::<Vec<_>>()
                .join("\n");
            io.emit(reply("gallery", &links)).await;
            Outcome::done()
        })
    }))
    .await;
    let shots = fixture.dir.path().join("shots");
    std::fs::create_dir_all(&shots).unwrap();
    for i in 0..33 {
        std::fs::write(shots.join(format!("{i}.png")), format!("image {i}")).unwrap();
    }
    let offset = artisan_api::TUNNEL_BODY_MAX_BYTES as u64;
    {
        let mut large = std::fs::File::create(shots.join("33.png")).unwrap();
        large.seek(SeekFrom::Start(offset)).unwrap();
        large.write_all(b"end of the last image").unwrap();
    }
    fixture
        .hub
        .send_message(&fixture.thread_id, message("show gallery"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("gallery").await.id;
    std::fs::remove_dir_all(&shots).unwrap();
    let frame = |i: usize| Written {
        path: format!("shots/{i}.png"),
        from_home: false,
    };
    assert_eq!(kept(&fixture, &item, &frame(32)).await, b"image 32");
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let page = fixture
        .hub
        .resource_range(&thread, Some(&item), &frame(33), offset)
        .await
        .unwrap();
    assert_eq!(page.bytes, b"end of the last image");
    assert!(matches!(
        fixture
            .hub
            .resource_range(&thread, None, &frame(33), offset)
            .await,
        Err(ResourceError::Missing)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clip_linked_from_the_subfolder_the_agent_worked_in_plays_and_is_kept() {
    let fixture = fixture(Arc::new(|_, io| {
        Box::pin(async move {
            io.emit(reply("reply", "[A](previews/close-a.wav)")).await;
            Outcome::done()
        })
    }))
    .await;
    let previews = fixture.dir.path().join("weapons/aks-74u/audio/previews");
    std::fs::create_dir_all(&previews).unwrap();
    std::fs::write(previews.join("close-a.wav"), b"gunshot").unwrap();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("make sounds"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;
    let written = Written {
        path: "previews/close-a.wav".to_owned(),
        from_home: false,
    };
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fixture
            .hub
            .read_resource(&thread, None, &written)
            .await
            .unwrap(),
        b"gunshot"
    );
    std::fs::remove_dir_all(&previews).unwrap();
    assert_eq!(kept(&fixture, &item, &written).await, b"gunshot");
}

async fn reply_naming_a_missing_plot(fixture: &Fixture) -> (artisan_api::Thread, ItemId, Written) {
    fixture
        .hub
        .send_message(&fixture.thread_id, message("plot"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let written = Written {
        path: "plot.png".to_owned(),
        from_home: false,
    };
    assert!(matches!(
        fixture
            .hub
            .read_resource(&thread, Some(&item), &written)
            .await,
        Err(ResourceError::Missing)
    ));
    (thread, item, written)
}

fn shows_missing_plot() -> Script {
    Arc::new(|_, io| {
        Box::pin(async move {
            io.emit(reply("reply", "![plot](plot.png)")).await;
            Outcome::done()
        })
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_a_reply_named_before_it_existed_is_shown_as_it_is_now() {
    let fixture = fixture(shows_missing_plot()).await;
    let (thread, item, written) = reply_naming_a_missing_plot(&fixture).await;
    let file = fixture.dir.path().join("plot.png");
    for version in [&b"next turn's plot"[..], b"the plot after that"] {
        std::fs::write(&file, version).unwrap();
        assert_eq!(
            fixture
                .hub
                .read_resource(&thread, Some(&item), &written)
                .await
                .unwrap(),
            version,
            "a later version of the file was pinned to the earlier reply"
        );
    }
    std::fs::remove_file(&file).unwrap();
    assert!(matches!(
        fixture
            .hub
            .read_resource(&thread, Some(&item), &written)
            .await,
        Err(ResourceError::Missing)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_from_before_files_were_kept_at_publish_keeps_them_from_first_view() {
    let fixture = fixture(shows_missing_plot()).await;
    let (thread, item, written) = reply_naming_a_missing_plot(&fixture).await;
    rusqlite::Connection::open(fixture.dir.path().join("forge").join("forge.sqlite3"))
        .unwrap()
        .execute_batch(include_str!("before_capture.sql"))
        .unwrap();
    let file = fixture.dir.path().join("plot.png");
    std::fs::write(&file, b"plot").unwrap();
    assert_eq!(
        fixture
            .hub
            .read_resource(&thread, Some(&item), &written)
            .await
            .unwrap(),
        b"plot"
    );
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        fixture
            .hub
            .read_resource(&thread, Some(&item), &written)
            .await
            .unwrap(),
        b"plot"
    );
    assert!(matches!(
        fixture
            .hub
            .read_resource(&thread, Some(&ItemId::new()), &written)
            .await,
        Err(ResourceError::Missing)
    ));
}

fn kept_at(fixture: &Fixture, item: &ItemId, path: &str) -> PathBuf {
    fixture
        .hub
        .store()
        .resource_snapshot_target(&fixture.thread_id, item, path, false)
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_naming_non_images_outside_its_project_or_denied_files_keeps_none_of_them() {
    let outside = tempfile::tempdir().unwrap();
    let key = outside.path().join("id_ed25519");
    std::fs::write(&key, b"private key").unwrap();
    let absolute = key.display().to_string();
    let shown = absolute.clone();
    let fixture = fixture(Arc::new(move |_, io| {
        let text = format!(
            "![key]({shown}) ![linked](linked.png) ![through](keys/id_ed25519) ![env](secrets/env.png) ![ok](ok.png)"
        );
        Box::pin(async move {
            io.emit(reply("reply", &text)).await;
            Outcome::done()
        })
    }))
    .await;
    let project = fixture.dir.path();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&key, project.join("linked.png")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&key, project.join("linked.png")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), project.join("keys")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(outside.path(), project.join("keys")).unwrap();
    std::fs::create_dir_all(project.join("secrets")).unwrap();
    std::fs::write(project.join("secrets/env.png"), b"API_KEY=1").unwrap();
    std::fs::create_dir_all(project.join(".claude")).unwrap();
    std::fs::write(
        project.join(".claude/settings.json"),
        r#"{ "permissions": { "deny": ["Read(./secrets/**)"] } }"#,
    )
    .unwrap();
    std::fs::write(project.join("ok.png"), b"plot").unwrap();

    fixture
        .hub
        .send_message(&fixture.thread_id, message("show"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;

    assert!(kept_at(&fixture, &item, "ok.png").is_file());
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    for path in [
        absolute.as_str(),
        "linked.png",
        "keys/id_ed25519",
        "secrets/env.png",
    ] {
        assert!(!kept_at(&fixture, &item, path).exists(), "{path} was kept");
        let written = Written {
            path: path.to_owned(),
            from_home: false,
        };
        let shown = fixture
            .hub
            .read_resource(&thread, Some(&item), &written)
            .await;
        assert!(
            matches!(
                shown,
                Err(ResourceError::NotAnImage { .. } | ResourceError::Refused { .. })
            ),
            "{path} reached the Editor: {shown:?}"
        );
    }
}

fn absolute_rule(folder: &Path) -> String {
    let folder = folder.display().to_string().replace('\\', "/");
    match folder.split_once(":/") {
        Some((drive, rest)) => format!("//{drive}/{rest}/**"),
        None => format!("/{folder}/**"),
    }
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n a screenshot";

#[tokio::test(flavor = "multi_thread")]
async fn a_screenshot_saved_outside_the_project_is_shown_and_kept_unless_denied() {
    let temporary = tempfile::tempdir().unwrap();
    let outside = without_verbatim_prefix(&std::fs::canonicalize(temporary.path()).unwrap());
    let shot = outside.join("shot.png");
    let denied = outside.join("private").join("shot.png");
    std::fs::write(&shot, PNG).unwrap();
    std::fs::create_dir_all(denied.parent().unwrap()).unwrap();
    std::fs::write(&denied, PNG).unwrap();
    let destination = |path: &Path| path.display().to_string().replace('\\', r"\\");
    let shown_shot = destination(&shot);
    let shown_denied = destination(&denied);
    let fixture = fixture(Arc::new(move |_, io| {
        let text = format!("[Shot](<{shown_shot}>) [Private](<{shown_denied}>)");
        Box::pin(async move {
            io.emit(reply("reply", &text)).await;
            Outcome::done()
        })
    }))
    .await;
    let project = fixture.dir.path();
    std::fs::create_dir_all(project.join(".claude")).unwrap();
    std::fs::write(
        project.join(".claude/settings.json"),
        format!(
            r#"{{ "permissions": {{ "deny": ["Read({})"] }} }}"#,
            absolute_rule(denied.parent().unwrap())
        ),
    )
    .unwrap();

    fixture
        .hub
        .send_message(&fixture.thread_id, message("show"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;
    std::fs::remove_file(&shot).unwrap();

    let written = |path: &Path| Written {
        path: path.display().to_string(),
        from_home: false,
    };
    assert_eq!(kept(&fixture, &item, &written(&shot)).await, PNG);
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let shown = fixture
        .hub
        .read_resource(&thread, Some(&item), &written(&denied))
        .await;
    assert!(
        matches!(shown, Err(ResourceError::Refused { .. })),
        "a denied screenshot reached the Editor: {shown:?}"
    );
}

async fn shown_under(settings: &str) -> (Result<Vec<u8>, ResourceError>, bool) {
    let fixture = fixture(Arc::new(|_, io| {
        Box::pin(async move {
            io.emit(reply("reply", "![plot](plot.png)")).await;
            Outcome::done()
        })
    }))
    .await;
    let project = fixture.dir.path();
    std::fs::write(project.join("plot.png"), b"plot").unwrap();
    std::fs::create_dir_all(project.join(".claude")).unwrap();
    std::fs::write(project.join(".claude/settings.json"), settings).unwrap();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("plot"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;
    let kept = kept_at(&fixture, &item, "plot.png").is_file();
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let written = Written {
        path: "plot.png".to_owned(),
        from_home: false,
    };
    let shown = fixture
        .hub
        .read_resource(&thread, Some(&item), &written)
        .await;
    (shown, kept)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_that_denies_reading_or_has_broken_settings_shows_and_keeps_no_file() {
    for settings in [
        r#"{ "permissions": { "deny": ["Read"] } }"#,
        r#"{ "permissions": { "ask": ["Read"] } }"#,
        r#"{ "permissions": { "deny": "Read" } }"#,
        "{ not json",
    ] {
        let (shown, kept) = shown_under(settings).await;
        assert!(!kept, "kept under {settings}");
        assert!(
            matches!(shown, Err(ResourceError::Refused { .. })),
            "shown under {settings}: {shown:?}"
        );
    }
    let (shown, kept) = shown_under(r#"{ "permissions": { "deny": ["Bash"] } }"#).await;
    assert!(kept);
    assert_eq!(shown.unwrap(), b"plot");
}

#[tokio::test]
async fn a_reply_keeps_the_file_as_it_was_when_the_reply_was_published() {
    let overwritten = Arc::new(Notify::new());
    let resume = Arc::clone(&overwritten);
    let fixture = fixture(Arc::new(move |_, io| {
        let resume = Arc::clone(&resume);
        Box::pin(async move {
            io.emit(reply("reply", "![plot](plot.png)")).await;
            resume.notified().await;
            Outcome::done()
        })
    }))
    .await;
    let file = fixture.dir.path().join("plot.png");
    std::fs::write(&file, b"as replied").unwrap();
    let mut events = fixture.hub.store().subscribe();
    fixture
        .hub
        .send_message(&fixture.thread_id, message("plot"))
        .await
        .unwrap();
    let item = tokio::time::timeout(test_support::wait::LIVENESS, async {
        loop {
            if let Event::Item { item } = &events.recv().await.unwrap().event
                && matches!(item.kind, ItemKind::AssistantMessage { .. })
            {
                return item.id.clone();
            }
        }
    })
    .await
    .expect("the reply is published");
    let kept_when_published = kept_at(&fixture, &item, "plot.png").is_file();
    std::fs::write(&file, b"next turn's plot").unwrap();
    overwritten.notify_one();
    fixture.settled().await;

    assert!(kept_when_published);
    let written = Written {
        path: "plot.png".to_owned(),
        from_home: false,
    };
    assert_eq!(kept(&fixture, &item, &written).await, b"as replied");
}

#[test]
fn svg_detection_requires_an_svg_root_element() {
    use crate::resources::is_svg;
    assert!(is_svg(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"));
    assert!(is_svg(
        b"\xEF\xBB\xBF  <?xml version=\"1.0\"?><!-- icon --><svg/>"
    ));
    assert!(is_svg(b"<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\"><svg></svg>"));
    assert!(!is_svg(b"<html><body><svg></svg></body></html>"));
    assert!(!is_svg(b"<!DOCTYPE html><svg></svg>"));
    assert!(!is_svg(b"<svgfoo></svgfoo>"));
    assert!(!is_svg(b"not an image"));
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_keeps_external_video_but_rejects_text_disguised_as_video() {
    let outside = tempfile::tempdir().unwrap();
    let clip = outside.path().join("clip.mp4");
    let fake = outside.path().join("fake.mp4");
    let bytes = b"\0\0\0\x14ftypisom\0\0\0\0mp41";
    std::fs::write(&clip, bytes).unwrap();
    std::fs::write(&fake, b"private text").unwrap();
    let path = |file: &Path| file.display().to_string().replace('\\', "/");
    let clip = path(&clip);
    let fake = path(&fake);
    let markdown = format!("[clip](<{clip}>) [fake](<{fake}>)");
    let fixture = fixture(Arc::new(move |_, io| {
        let text = markdown.clone();
        Box::pin(async move {
            io.emit(reply("reply", &text)).await;
            Outcome::done()
        })
    }))
    .await;
    fixture
        .hub
        .send_message(&fixture.thread_id, message("show"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;
    outside.close().unwrap();
    assert_eq!(
        kept(
            &fixture,
            &item,
            &Written {
                path: clip,
                from_home: false
            }
        )
        .await,
        bytes
    );
    assert!(!kept_at(&fixture, &item, &fake).exists());
}
