use super::*;
use futures::StreamExt as _;

#[test]
fn updates_keep_nightly_and_custom_feeds_but_release_pins_follow_stable() {
    for (from, expected) in [
        (
            "https://github.com/artisanstreet/editor/releases/download/nightly/release.json",
            "https://github.com/artisanstreet/editor/releases/download/nightly/release.json",
        ),
        (
            "https://example.com/releases/release.json",
            "https://example.com/releases/release.json",
        ),
        (
            "https://github.com/artisanstreet/editor/releases/download/v1.2.3/release.json",
            DEFAULT_FEED,
        ),
    ] {
        let source = Source::new(Some(from), None, false).expect("feed source");
        assert_eq!(source.update_feed(), Some(expected));
    }
    let source = Source::new(Some("."), None, false).expect("local build");
    assert_eq!(source.update_feed(), None);
}

#[test]
fn nightly_timestamps_order_updates_even_when_the_base_version_is_unchanged() {
    assert!(
        newer(
            "0.0.0-nightly.20261111031700+abcdef",
            "0.0.0-nightly.20261110031700+123456"
        ),
        "a later nightly updates an earlier nightly"
    );
    assert!(
        !newer(
            "0.0.0-nightly.20261110031700+123456",
            "0.0.0-nightly.20261111031700+abcdef"
        ),
        "an earlier nightly does not replace a later nightly"
    );
}

#[test]
fn a_nightly_build_updates_from_the_nightly_feed_and_a_release_from_the_latest() {
    assert_eq!(
        feed_for("0.0.0-nightly.20261111220000+abcdef123456"),
        NIGHTLY_FEED
    );
    assert_eq!(feed_for("1.4.0"), DEFAULT_FEED);
    assert_eq!(feed_for("0.5.0-dev+abc1234"), DEFAULT_FEED);
}

#[test]
fn the_file_that_installs_a_platform_is_the_editor_on_windows_and_ae_elsewhere() {
    assert_eq!(carrier("windows"), App::Editor);
    assert_eq!(carrier("linux"), App::Ae);
    assert_eq!(carrier("macos"), App::Ae);
}

#[test]
fn a_version_pin_installs_from_its_immutable_tag_and_updates_from_its_channel() {
    for (version, manifest, channel) in [
        (
            "1.2.3",
            "https://github.com/artisanstreet/editor/releases/download/v1.2.3/release.json",
            DEFAULT_FEED,
        ),
        (
            "0.0.0-nightly.20261111220000+abcdef123456",
            "https://github.com/artisanstreet/editor/releases/download/v0.0.0-nightly.20261111220000/release.json",
            NIGHTLY_FEED,
        ),
    ] {
        let source = Source::new(None, Some(version), false).expect("pinned source");
        assert_eq!(source.argument(), manifest);
        assert_eq!(source.update_feed(), Some(channel));
    }
    Source::new(None, Some("../latest"), false).unwrap_err();
}

#[test]
fn a_pinned_version_accepts_only_that_release() {
    let stable = semver::Version::parse("1.2.3").expect("version");
    assert!(pins(&stable, "1.2.3"));
    assert!(!pins(&stable, "1.2.4"));
    assert!(!pins(&stable, "1.2.3-nightly.1"));
    let nightly = semver::Version::parse("0.0.0-nightly.20261111220000").expect("version");
    assert!(pins(&nightly, "0.0.0-nightly.20261111220000+abcdef123456"));
    assert!(!pins(&nightly, "0.0.0-nightly.20261112220000+abcdef123456"));
    let exact =
        semver::Version::parse("0.0.0-nightly.20261111220000+abcdef123456").expect("version");
    assert!(pins(&exact, "0.0.0-nightly.20261111220000+abcdef123456"));
    assert!(!pins(&exact, "0.0.0-nightly.20261111220000+000000000000"));
}

#[test]
fn channel_feeds_read_the_signature_and_files_from_the_release_they_point_at() {
    for (channel, version, expected) in [
        (
            NIGHTLY_FEED,
            "0.0.0-nightly.20261111220000+abcdef123456",
            "https://github.com/artisanstreet/editor/releases/download/v0.0.0-nightly.20261111220000/ae-linux-x86_64",
        ),
        (
            DEFAULT_FEED,
            "1.2.3",
            "https://github.com/artisanstreet/editor/releases/download/v1.2.3/ae-linux-x86_64",
        ),
        (
            "https://example.com/releases/release.json",
            "1.2.3",
            "https://example.com/releases/ae-linux-x86_64",
        ),
    ] {
        let assets = Source::Url(channel.to_owned())
            .immutable(version)
            .expect("asset source");
        assert_eq!(assets.file("ae-linux-x86_64"), expected);
    }
    Source::Url(NIGHTLY_FEED.to_owned())
        .immutable("../../evil")
        .unwrap_err();
}

struct SignedRelease {
    folder: tempfile::TempDir,
    key: ed25519_dalek::SigningKey,
}

impl SignedRelease {
    fn new() -> Self {
        let release = Self {
            folder: tempfile::tempdir().expect("release folder"),
            key: ed25519_dalek::SigningKey::from_bytes(&[7; 32]),
        };
        release.write(
            br#"{"version":"1.2.3","commit":"a","artifacts":[]}"#,
            &release.key,
        );
        release
    }

    fn write(&self, manifest: &[u8], key: &ed25519_dalek::SigningKey) {
        use ed25519_dalek::Signer as _;
        let signature =
            base64::engine::general_purpose::STANDARD.encode(key.sign(manifest).to_bytes());
        std::fs::write(self.folder.path().join(MANIFEST), manifest).expect("write manifest");
        std::fs::write(self.folder.path().join("release.json.sig"), signature)
            .expect("write signature");
    }

    fn resolve(&self) -> Result<String, ResolveError> {
        let source = Source::Dir(self.folder.path().to_owned());
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        match runtime.block_on(resolve_signed(
            &source,
            Carried::default(),
            &self.key.verifying_key(),
            LIMITS,
        ))? {
            Release::Feed(feed) => Ok(feed.version().to_owned()),
            Release::Local { .. } | Release::Bundled(_) => panic!("not a signed release"),
        }
    }
}

#[test]
fn a_signed_release_resolves_to_its_manifest() {
    assert_eq!(
        SignedRelease::new().resolve().expect("signed release"),
        "1.2.3"
    );
}

#[test]
fn a_manifest_changed_after_signing_is_rejected() {
    let release = SignedRelease::new();
    std::fs::write(
        release.folder.path().join(MANIFEST),
        br#"{"version":"1.2.4","commit":"a","artifacts":[]}"#,
    )
    .expect("tamper");
    let error = release.resolve().expect_err("tampered manifest");
    assert!(
        matches!(
            error,
            ResolveError::Signature {
                source: SignatureError::Unsigned(_),
                ..
            }
        ),
        "{}",
        diagnostics::chain(&error)
    );
}

#[test]
fn altered_or_foreign_signatures_are_rejected() {
    let release = SignedRelease::new();
    let path = release.folder.path().join("release.json.sig");
    let mut signature = base64::engine::general_purpose::STANDARD
        .decode(std::fs::read(&path).expect("signature"))
        .expect("base64");
    signature[0] ^= 1;
    std::fs::write(
        &path,
        base64::engine::general_purpose::STANDARD.encode(&signature),
    )
    .expect("alter signature");
    release.resolve().unwrap_err();
    release.write(
        br#"{"version":"1.2.3","commit":"a","artifacts":[]}"#,
        &ed25519_dalek::SigningKey::from_bytes(&[8; 32]),
    );
    let error = release.resolve().expect_err("foreign signature");
    assert!(
        matches!(
            error,
            ResolveError::Signature {
                source: SignatureError::Unsigned(_),
                ..
            }
        ),
        "{}",
        diagnostics::chain(&error)
    );
}

fn limits(deadline: Duration, bytes: u64) -> Limits {
    Limits {
        connect: Duration::from_secs(5),
        idle: Duration::from_secs(30),
        metadata: deadline,
        metadata_bytes: bytes,
        artifact: deadline,
        artifact_bytes: bytes,
    }
}

async fn feed_serving(
    body: impl Fn() -> axum::body::Body + Clone + Send + Sync + 'static,
) -> test_support::http::StubServer {
    test_support::http::StubServer::serve(axum::Router::new().route(
        "/release.json",
        axum::routing::get(move || {
            let body = body.clone();
            async move { body() }
        }),
    ))
    .await
}

fn stalled() -> axum::body::Body {
    axum::body::Body::from_stream(
        futures::stream::iter([Ok::<_, std::io::Error>(vec![b'{'])])
            .chain(futures::stream::pending()),
    )
}

fn endless() -> axum::body::Body {
    axum::body::Body::from_stream(futures::stream::repeat_with(|| {
        Ok::<_, std::io::Error>(vec![b' '; 1024])
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_feed_that_stops_sending_gives_up_at_its_deadline() {
    let server = feed_serving(stalled).await;
    let limits = limits(Duration::from_millis(300), 1024 * 1024);
    let http = http_client(&limits).unwrap();

    let fetched = test_support::wait::within(
        "the stalled download to give up",
        Duration::from_secs(10),
        fetch_metadata(&http, &format!("{}/release.json", server.url()), &limits),
    )
    .await;

    assert!(
        matches!(fetched, Err(DownloadError::TimedOut { .. })),
        "{fetched:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endless_manifest_is_cut_off_at_its_size_limit() {
    let server = feed_serving(endless).await;
    let limits = limits(Duration::from_secs(30), 64 * 1024);
    let http = http_client(&limits).unwrap();

    let fetched = test_support::wait::within(
        "the endless download to be cut off",
        Duration::from_secs(10),
        fetch_metadata(&http, &format!("{}/release.json", server.url()), &limits),
    )
    .await;

    assert!(
        matches!(fetched, Err(DownloadError::TooLarge { .. })),
        "{fetched:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_artifact_leaves_no_file_behind() {
    let server = feed_serving(|| axum::body::Body::from(vec![b'x'; 8 * 1024])).await;
    let limits = limits(Duration::from_secs(30), 4 * 1024);
    let http = http_client(&limits).unwrap();
    let folder = tempfile::tempdir().unwrap();

    let fetched = fetch_artifact(
        &http,
        &format!("{}/release.json", server.url()),
        &limits,
        folder.path(),
        None,
    )
    .await;

    assert!(matches!(fetched, Err(DownloadError::TooLarge { .. })));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

async fn tag_serving(
    served: &'static [u8],
    key: &ed25519_dalek::SigningKey,
) -> test_support::http::StubServer {
    use ed25519_dalek::Signer as _;
    let signature = base64::engine::general_purpose::STANDARD.encode(key.sign(served).to_bytes());
    test_support::http::StubServer::serve(
        axum::Router::new()
            .route(
                "/download/v1.2.3/release.json",
                axum::routing::get(move || async move { served }),
            )
            .route(
                "/download/v1.2.3/release.json.sig",
                axum::routing::get(move || async move { signature }),
            ),
    )
    .await
}

async fn resolve_pinned(served: &'static [u8]) -> Result<Release, ResolveError> {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let tag = tag_serving(served, &key).await;
    let pin = Source::Pinned(Pin {
        manifest: format!("{}/download/v1.2.3/release.json", tag.url()),
        version: semver::Version::parse("1.2.3").expect("version"),
    });
    resolve_signed(&pin, Carried::default(), &key.verifying_key(), LIMITS).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pinned_install_takes_the_release_its_tag_serves() {
    let resolved = resolve_pinned(br#"{"version":"1.2.3","commit":"a","artifacts":[]}"#)
        .await
        .expect("the pinned release");
    match resolved {
        Release::Feed(feed) => assert_eq!(feed.version(), "1.2.3"),
        Release::Local { .. } | Release::Bundled(_) => panic!("not a signed release"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pinned_install_refuses_another_validly_signed_release() {
    let Err(error) = resolve_pinned(br#"{"version":"1.2.4","commit":"a","artifacts":[]}"#).await
    else {
        panic!("a signed 1.2.4 served for the 1.2.3 pin was accepted");
    };
    assert!(
        matches!(
            &error,
            ResolveError::WrongPin { found, pin, .. } if found == "1.2.4" && pin.to_string() == "1.2.3"
        ),
        "{}",
        diagnostics::chain(&error)
    );
}

#[test]
fn an_unreadable_local_version_is_reported_instead_of_invented() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("linux/VERSION")).unwrap();
    let release = Release::Local {
        dir: dir.path().to_owned(),
    };

    release.version("linux").unwrap_err();
    assert_eq!(
        Release::Local {
            dir: dir.path().join("elsewhere"),
        }
        .version("linux")
        .unwrap(),
        "0.0.0-local"
    );
}

fn mac_app(files: &[(&Path, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (path, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, path, *bytes)
            .expect("add to the app archive");
    }
    tar.into_inner()
        .and_then(flate2::write::GzEncoder::finish)
        .expect("finish the app archive")
}

impl SignedRelease {
    fn shipping_mac_editor(archive: &[u8], listed_sha256: Option<&str>) -> Self {
        let release = Self::new();
        let file = format!("Artisan-Editor-macos-{}.tar.gz", std::env::consts::ARCH);
        std::fs::write(release.folder.path().join(&file), archive).expect("write the app");
        let sha256 =
            listed_sha256.map_or_else(|| hex::encode(Sha256::digest(archive)), str::to_owned);
        let manifest = serde_json::json!({
            "version": "1.2.3",
            "artifacts": [
                {"app": "ae", "os": "macos", "arch": std::env::consts::ARCH, "file": "ae-macos", "sha256": "0"},
                {"app": "editor", "os": "macos", "arch": std::env::consts::ARCH, "file": file, "sha256": sha256},
            ],
        });
        release.write(manifest.to_string().as_bytes(), &release.key);
        release
    }

    fn feed(&self) -> Box<Feed> {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        match runtime.block_on(resolve_signed(
            &Source::Dir(self.folder.path().to_owned()),
            Carried::default(),
            &self.key.verifying_key(),
            LIMITS,
        )) {
            Ok(Release::Feed(feed)) => feed,
            Ok(Release::Local { .. } | Release::Bundled(_)) => panic!("not a signed release"),
            Err(error) => panic!("{}", diagnostics::chain(&error)),
        }
    }

    fn fetch_editor(&self, folder: &Path) -> Result<PathBuf, FetchEditorError> {
        let feed = self.feed();
        tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(feed.fetch_editor("macos", folder))
    }
}

#[test]
fn the_mac_editor_comes_apart_from_ae_and_installs_the_program_inside_its_app() {
    let program = mac_app_program();
    let plist = Path::new(MAC_APP).join("Contents/Info.plist");
    let archive = mac_app(&[(&plist, b"<plist/>"), (&program, b"the mac editor")]);
    let release = SignedRelease::shipping_mac_editor(&archive, None);
    let feed = release.feed();
    assert!(feed.ships_editor_apart("macos"));
    assert!(!feed.ships_editor_apart("linux"));
    assert!(Release::Feed(release.feed()).has(App::Editor, "macos"));
    assert!(!Release::Feed(release.feed()).has(App::Editor, "windows"));
    let folder = tempfile::tempdir().expect("staging");

    let unpacked = release
        .fetch_editor(folder.path())
        .expect("fetch the Editor");

    assert_eq!(unpacked, folder.path().join("artisan-editor"));
    assert_eq!(
        std::fs::read(&unpacked).expect("read the Editor"),
        b"the mac editor"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&unpacked)
            .expect("stat")
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "the Editor is runnable");
    }
}

#[test]
fn a_mac_app_without_the_editor_or_with_another_checksum_installs_nothing() {
    let plist = Path::new(MAC_APP).join("Contents/Info.plist");
    let stray = Path::new(MAC_APP).join("Contents/Resources/artisan-editor");
    let hollow = mac_app(&[(&plist, b"<plist/>"), (&stray, b"not the program")]);
    let folder = tempfile::tempdir().expect("staging");
    let error = SignedRelease::shipping_mac_editor(&hollow, None)
        .fetch_editor(folder.path())
        .expect_err("an app without the Editor");
    assert!(
        matches!(
            error,
            FetchEditorError::Unpack(UnpackAppError::NoProgram { .. })
        ),
        "{}",
        diagnostics::chain(&error)
    );
    assert!(!folder.path().join("artisan-editor").exists());

    let whole = mac_app(&[(&mac_app_program(), b"the mac editor")]);
    let error = SignedRelease::shipping_mac_editor(&whole, Some(&"0".repeat(64)))
        .fetch_editor(folder.path())
        .expect_err("an app that isn't the one signed for");
    assert!(
        matches!(
            error,
            FetchEditorError::Fetch(FetchCarrierError::Corrupt { .. })
        ),
        "{}",
        diagnostics::chain(&error)
    );
    assert!(!folder.path().join("artisan-editor").exists());
}
