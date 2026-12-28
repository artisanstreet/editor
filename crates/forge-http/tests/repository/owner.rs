use super::*;
async fn command(path: &Path, args: &[&str]) {
    let mut command = tokio::process::Command::new("git");
    command.arg("-C").arg(path).args(args);
    let output = forge_engines::process::probe(command, test_support::wait::LIVENESS, 64 * 1024)
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[tokio::test]
async fn native_repository_handles_unborn_detached_and_linked_worktree() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    command(path, &["init", "-b", "main"]).await;
    command(
        path,
        &[
            "remote",
            "add",
            "origin",
            "git@github.com:artisanstreet/editor.git",
        ],
    )
    .await;
    let unborn = read(path).await.unwrap();
    assert_eq!(unborn.branch.as_deref(), Some("main"));
    assert_eq!(
        unborn.web_url.as_deref(),
        Some("https://github.com/artisanstreet/editor")
    );
    command(
        path,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    )
    .await;
    let linked = folder.path().join("linked");
    command(
        path,
        &["worktree", "add", "-b", "side", linked.to_str().unwrap()],
    )
    .await;
    let worktree = read(&linked).await.unwrap();
    assert_eq!(worktree.branch.as_deref(), Some("side"));
    assert_eq!(worktree.worktree.as_deref(), Some("linked"));
    command(path, &["checkout", "--detach"]).await;
    assert_eq!(read(path).await.unwrap().branch, None);
}
#[tokio::test]
async fn concurrent_observations_share_one_cached_snapshot_and_cache_is_finite() {
    let folder = tempfile::tempdir().unwrap();
    let owner = Arc::new(Repositories::new().unwrap());
    command(folder.path(), &["init", "-b", "main"]).await;
    let mut jobs = Vec::new();
    for _ in 0..16 {
        let owner = Arc::clone(&owner);
        let path = folder.path().to_owned();
        jobs.push(tokio::spawn(
            async move { owner.read(&path).await.unwrap() },
        ));
    }
    for job in jobs {
        assert_eq!(job.await.unwrap().branch.as_deref(), Some("main"));
    }
    let entry = Arc::clone(&owner.entries.lock().await[folder.path()]);
    let observed = entry.lock().await.repository.as_ref().unwrap().0;
    owner.read(folder.path()).await;
    assert_eq!(entry.lock().await.repository.as_ref().unwrap().0, observed);
    drop(entry);
    for i in 0..ENTRIES + 8 {
        owner
            .read(&folder.path().join(format!("missing-{i}")))
            .await;
    }
    assert_eq!(owner.entries.lock().await.len(), ENTRIES);
}
#[cfg(unix)]
#[tokio::test]
async fn a_fifo_icon_is_rejected_without_waiting_for_a_writer() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("icon.png");
    let status = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(
        tokio::time::timeout(
            test_support::wait::LIVENESS,
            icon_file(folder.path(), "icon.png"),
        )
        .await
        .unwrap()
        .unwrap()
        .is_none()
    );
}
#[cfg(unix)]
#[tokio::test]
async fn a_symlink_icon_outside_the_project_is_rejected() {
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.png");
    std::fs::write(&secret, b"private image").unwrap();
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join(".artisan")).unwrap();
    std::os::unix::fs::symlink(&secret, project.path().join(".artisan/icon.png")).unwrap();
    assert!(
        icon_file(project.path(), ".artisan/icon.png")
            .await
            .unwrap()
            .is_none()
    );
}
#[tokio::test]
async fn untrusted_gitlab_and_gitea_remotes_do_not_fetch_avatars() {
    let http = Repositories::new().unwrap().http;
    for (host, web_url) in [
        ("gitlab", "https://gitlab.attacker.invalid/org/repo"),
        ("gitea", "https://gitea.attacker.invalid/org/repo"),
    ] {
        let repository = ProjectRepository {
            branch: Some("main".into()),
            host: Some(host.into()),
            web_url: Some(web_url.into()),
            worktree: None,
        };
        assert_eq!(owner_avatar(&http, &repository).await.unwrap(), None);
    }
}
#[tokio::test]
async fn a_slow_avatar_leaves_branch_reads_free_and_stays_with_its_original_repository() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    command(path, &["init", "-b", "main"]).await;
    let repositories = Repositories::new().unwrap();
    let entry = repositories.entry(path).await;
    let original = entry.lock().await.refresh(path).await.unwrap();
    let mut download = original.avatar.lock().await;
    let mut first = std::pin::pin!(repositories.avatar(path));
    let current = tokio::select! {
        biased;
        _ = &mut first => panic!("the first avatar is still downloading"),
        read = tokio::time::timeout(test_support::wait::LIVENESS, repositories.read(path)) => read.unwrap().unwrap(),
    };
    assert_eq!(current.branch.as_deref(), Some("main"));

    command(path, &["symbolic-ref", "HEAD", "refs/heads/topic"]).await;
    entry.lock().await.repository.as_mut().unwrap().0 -= Duration::from_secs(2);
    let next = repositories.read(path).await.unwrap();
    assert_eq!(next.branch.as_deref(), Some("topic"));
    download.remember_avatar(Some(vec![1, 2, 3])).unwrap();
    drop(download);
    assert_eq!(first.await.unwrap().bytes.as_ref(), &[1, 2, 3]);
    assert!(repositories.avatar(path).await.is_none());
}
#[tokio::test]
async fn cached_avatar_bytes_restore_an_evicted_project_icon() {
    let dir = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(&dir.path().join("store")).unwrap();
    let repositories = Repositories::new().unwrap();
    let icons = Icons::default();
    let entry = repositories.entry(dir.path()).await;
    let image = webp::Encoder::from_rgb(&[14, 173, 217], 1, 1).encode_lossless();
    command(dir.path(), &["init", "-b", "main"]).await;
    let repository = entry.lock().await.refresh(dir.path()).await.unwrap();
    let downloaded = repository
        .avatar
        .lock()
        .await
        .remember_avatar(Some(image.to_vec()))
        .unwrap();
    let (source, bytes) = downloaded.into_parts();
    let blob = store.put_image(bytes.into()).await.unwrap();
    icons.insert(source, Icon::Blob(blob.clone()));
    let (source, bytes) = repositories.avatar(dir.path()).await.unwrap().into_parts();
    assert!(matches!(icons.get(&source, &store), Some(Icon::Blob(hit)) if hit == blob));

    std::fs::remove_file(store.blob_path(&blob.hash).unwrap()).unwrap();
    assert!(icons.get(&source, &store).is_none());
    assert_eq!(store.put_image(bytes.into()).await.unwrap(), blob);
}
#[tokio::test]
async fn a_large_local_icon_is_fitted_before_it_is_stored() {
    let folder = tempfile::tempdir().unwrap();
    let store = forge_store::Store::open(&folder.path().join("store")).unwrap();
    let path = folder.path().join("icon.webp");
    let size = forge_store::MAX_BLOB_BYTES as u64 + 1;
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(size).unwrap();
    drop(file);
    let open = || icon_file(folder.path(), "icon.webp");
    let icon = forge_store::ImageTarget::ProjectIcon;
    let invalid = store
        .put_image_file(&path, open().await.unwrap().unwrap(), icon)
        .await
        .unwrap_err();
    assert!(matches!(*invalid.cause, forge_store::BlobFailure::Image(_)));
    let pixels = [14_u8, 173, 217].repeat(512 * 256);
    let webp = webp::Encoder::from_rgb(&pixels, 512, 256).encode_lossless();
    std::fs::write(&path, &*webp).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(size)
        .unwrap();
    let blob = store
        .put_image_file(&path, open().await.unwrap().unwrap(), icon)
        .await
        .unwrap();
    let bytes = std::fs::read(store.blob_path(&blob.hash).unwrap()).unwrap();
    let decoded = webp::Decoder::new(&bytes).decode().unwrap();
    assert_eq!((decoded.width(), decoded.height()), (128, 64));
    assert_eq!(path.metadata().unwrap().len(), size);
}
#[tokio::test]
async fn unknown_length_chunked_avatar_is_rejected_before_buffering_the_tail() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 8192];
        assert_ne!(
            socket.read(&mut request).await.unwrap(),
            0,
            "the client sent its request"
        );
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        let chunk = vec![b'x'; 300 * 1024];
        for _ in 0..3 {
            if socket
                .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                .await
                .is_err()
            {
                break;
            }
            if socket.write_all(&chunk).await.is_err() {
                break;
            }
            if socket.write_all(b"\r\n").await.is_err() {
                break;
            }
        }
        let _client_hung_up = socket.write_all(b"0\r\n\r\n").await;
    });
    let response = reqwest::Client::new()
        .get(format!("http://{address}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.content_length(), None);
    assert!(matches!(
        bounded_response(response, AVATAR_BYTES).await,
        Err(Bounded::TooLarge)
    ));
    server.await.unwrap();
}
#[tokio::test]
async fn dash_prefixed_remote_name_does_not_inject_git_flags() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    command(path, &["init", "-b", "main"]).await;
    command(
        path,
        &[
            "remote",
            "add",
            "--",
            "-odd",
            "https://github.com/artisanstreet/editor.git",
        ],
    )
    .await;
    let repo = read(path).await.unwrap();
    assert_eq!(
        repo.web_url.as_deref(),
        Some("https://github.com/artisanstreet/editor")
    );
}
