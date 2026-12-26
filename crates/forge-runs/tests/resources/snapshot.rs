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
async fn a_reply_keeps_any_file_it_links_wherever_it_is_unless_a_rule_denies_it() {
    let outside = tempfile::tempdir().unwrap();
    let take = outside.path().join("take.mp3");
    std::fs::write(&take, b"ID3 a take").unwrap();
    let absolute = take.display().to_string().replace('\\', "/");
    let shown = absolute.clone();
    let fixture = fixture(Arc::new(move |_, io| {
        let text = format!(
            "[take](<{shown}>) [linked](linked.mp3) [through](takes/take.mp3) [denied](secrets/take.mp3)"
        );
        Box::pin(async move {
            io.emit(reply("reply", &text)).await;
            Outcome::done()
        })
    }))
    .await;
    let project = fixture.dir.path();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&take, project.join("linked.mp3")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&take, project.join("linked.mp3")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), project.join("takes")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(outside.path(), project.join("takes")).unwrap();
    std::fs::create_dir_all(project.join("secrets")).unwrap();
    std::fs::write(project.join("secrets/take.mp3"), b"ID3 unreleased").unwrap();
    std::fs::create_dir_all(project.join(".claude")).unwrap();
    std::fs::write(
        project.join(".claude/settings.json"),
        r#"{ "permissions": { "deny": ["Read(./secrets/**)"] } }"#,
    )
    .unwrap();

    fixture
        .hub
        .send_message(&fixture.thread_id, message("show"))
        .await
        .unwrap();
    fixture.settled().await;
    let item = fixture.by_native("reply").await.id;
    outside.close().unwrap();

    let written = |path: &str| Written {
        path: path.to_owned(),
        from_home: false,
    };
    for path in [absolute.as_str(), "linked.mp3", "takes/take.mp3"] {
        assert_eq!(
            kept(&fixture, &item, &written(path)).await,
            b"ID3 a take",
            "{path}"
        );
    }
    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let denied = fixture
        .hub
        .read_resource(&thread, Some(&item), &written("secrets/take.mp3"))
        .await;
    assert!(!kept_at(&fixture, &item, "secrets/take.mp3").exists());
    let Err(ResourceError::Denied { source, .. }) = denied else {
        panic!("a denied file reached the Editor: {denied:?}");
    };
    assert_eq!(source.rule, "Read(./secrets/**)");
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
        matches!(shown, Err(ResourceError::Denied { .. })),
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
async fn only_a_deny_rule_stops_a_reply_from_showing_and_keeping_its_file() {
    let (shown, kept) = shown_under(r#"{ "permissions": { "deny": ["Read"] } }"#).await;
    assert!(!kept);
    assert!(
        matches!(shown, Err(ResourceError::Denied { .. })),
        "{shown:?}"
    );
    for settings in [
        r#"{ "permissions": { "ask": ["Read"] } }"#,
        r#"{ "permissions": { "deny": ["Bash"] } }"#,
        "{ not json",
    ] {
        let (shown, kept) = shown_under(settings).await;
        assert!(kept, "not kept under {settings}");
        assert_eq!(shown.unwrap(), b"plot", "{settings}");
    }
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
