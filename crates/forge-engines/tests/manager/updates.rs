use super::*;
use artisan_api::InstallState;
use sha2::Digest as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use test_support::http::StubServer;
#[cfg(unix)]
use test_support::wait::LIVENESS;
use test_support::wait::within;

const ENGINE: EngineId = EngineId::Codex;

fn artifact() -> Artifact {
    host_spec(ENGINE).artifact.unwrap()
}

fn installed() -> (tempfile::TempDir, Engines) {
    let root = tempfile::tempdir().unwrap();
    let layout = Layout::new(root.path());
    std::fs::create_dir_all(layout.home(ENGINE)).unwrap();
    let binary = layout.version_dir(ENGINE, "1.0.0").join(artifact().entry);
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, "original").unwrap();
    install::switch(&layout, ENGINE, "1.0.0").unwrap();
    let engines = Engines::new(root.path());
    (root, engines)
}

struct Vendor {
    latest: &'static str,
    source: Option<install::Resolved>,
    checks: AtomicUsize,
}

impl Vendor {
    fn reporting(latest: &'static str) -> Self {
        Self {
            latest,
            source: None,
            checks: AtomicUsize::new(0),
        }
    }

    async fn serving(program: &[u8]) -> (Self, StubServer) {
        let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_size(program.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        archive
            .append_data(
                &mut header,
                format!("package/{}", artifact().entry),
                program,
            )
            .unwrap();
        let content = archive.into_inner().unwrap().finish().unwrap();
        let digest = install::Expected::Sha512(sha2::Sha512::digest(&content).to_vec());
        let server = StubServer::serve(
            axum::Router::new().route("/", axum::routing::get(move || async move { content })),
        )
        .await;
        let source = install::Resolved {
            version: "1.1.0".into(),
            url: server.url().to_owned(),
            digest,
        };
        (
            Self {
                source: Some(source),
                ..Self::reporting("1.1.0")
            },
            server,
        )
    }
}

impl Releases for Vendor {
    fn latest(
        &self,
        _feed: Feed,
    ) -> impl Future<Output = Result<String, install::LatestVersionError>> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(self.latest.to_owned()))
    }

    fn resolve(
        &self,
        _feed: Feed,
        version: &str,
    ) -> impl Future<Output = Result<install::Resolved, install::ResolveError>> {
        assert_eq!(version, self.latest);
        std::future::ready(Ok(self.source.clone().expect("unexpected download")))
    }
}

#[tokio::test]
async fn updates_ignore_missing_engines_downgrades_prereleases_and_build_metadata() {
    let empty = tempfile::tempdir().unwrap();
    let absent = Engines::new(empty.path());
    let vendor = Vendor::reporting("1.1.0");
    absent
        .update_when_idle(ENGINE, artifact(), &vendor)
        .await
        .unwrap();
    assert_eq!(vendor.checks.load(Ordering::SeqCst), 0);
    assert!(absent.binary(ENGINE).is_none());
    let (_root, engines) = installed();
    for latest in ["0.99.9", "1.0.0+different", "1.1.0-beta.2"] {
        engines
            .update_when_idle(ENGINE, artifact(), &Vendor::reporting(latest))
            .await
            .unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(engines.binary(ENGINE).unwrap()).unwrap(),
        "original"
    );
}

#[tokio::test]
async fn corrupt_background_download_keeps_the_working_engine_and_its_status() {
    let (_root, engines) = installed();
    let (mut vendor, _server) = Vendor::serving(b"bad").await;
    vendor.source.as_mut().unwrap().digest = install::Expected::Sha512(vec![0; 64]);
    assert!(matches!(
        engines.update_when_idle(ENGINE, artifact(), &vendor).await,
        Err(UpdateError::Install(InstallError::Fetch(
            install::FetchError::Verify { .. }
        )))
    ));
    assert_eq!(
        std::fs::read_to_string(engines.binary(ENGINE).unwrap()).unwrap(),
        "original"
    );
    assert!(
        matches!(engines.install_state(ENGINE),InstallState::Installed {version,..} if version=="1.0.0")
    );
}

#[cfg(unix)]
const PROGRAM: &[u8] = br#"#!/bin/sh
case "$*" in
 "--version") echo "codex-cli 1.1.0" ;;
 "app-server --stdio")
 read -r _; echo '{"id":1,"result":{}}'
 read -r _; read -r _
 echo '{"id":2,"result":{"data":[{"id":"added-model","isDefault":true}]}}' ;;
 *) exit 1 ;;
esac
"#;

#[cfg(unix)]
#[tokio::test]
async fn silent_update_waits_for_other_processes_then_refreshes_models_and_preserves_rollback() {
    let (root, engines) = installed();
    let other = Engines::new(root.path());
    let active = other.lease(ENGINE).unwrap();
    let (vendor, _server) = Vendor::serving(PROGRAM).await;
    let replacement = engines
        .prepare_update(ENGINE, artifact(), &vendor)
        .await
        .unwrap()
        .unwrap();
    let layout = Layout::new(root.path());
    assert!(matches!(
        replacement.activate(&layout, ENGINE).unwrap(),
        Activation::Busy
    ));
    assert_eq!(engines.binary(ENGINE).unwrap(), active.path());
    assert_eq!(std::fs::read_to_string(active.path()).unwrap(), "original");
    let mut changes = engines.subscribe();
    let replacement = Arc::new(replacement);
    let activation =
        engines.activate_when_idle(ENGINE, artifact().feed, &vendor, Arc::clone(&replacement));
    tokio::pin!(activation);
    tokio::time::pause();
    assert!(
        tokio::time::timeout(2 * CHECK_IDLE, &mut activation)
            .await
            .is_err(),
        "an update cannot finish while another process leases the executable"
    );
    assert_eq!(
        layout
            .current(ENGINE)
            .expect("read the live version")
            .as_deref(),
        Some("1.0.0")
    );
    drop(active);
    tokio::time::advance(CHECK_IDLE).await;
    tokio::time::resume();
    within("the staged update to activate", LIVENESS, activation)
        .await
        .expect("activate after the last lease is released");
    within("refreshed model list", LIVENESS, async {
        while engines.status(ENGINE).default_model.as_deref() != Some("added-model") {
            changes.recv().await.unwrap();
        }
    })
    .await;
    assert_eq!(layout.current(ENGINE).unwrap().as_deref(), Some("1.1.0"));
    assert_eq!(engines.rollback(ENGINE).await.unwrap(), "1.0.0");
    let restarted = Engines::new(root.path());
    assert!(matches!(
        replacement.activate(&layout, ENGINE).unwrap(),
        Activation::Superseded
    ));
    let newer = Vendor::reporting("1.2.0");
    restarted
        .update_when_idle(ENGINE, artifact(), &newer)
        .await
        .unwrap();
    assert_eq!(newer.checks.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read_to_string(restarted.binary(ENGINE).unwrap()).unwrap(),
        "original"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_manual_selection_during_download_wins_even_for_the_same_version() {
    let (root, engines) = installed();
    let (vendor, _server) = Vendor::serving(PROGRAM).await;
    let replacement = engines
        .prepare_update(ENGINE, artifact(), &vendor)
        .await
        .unwrap()
        .unwrap();
    Engines::new(root.path())
        .use_version(ENGINE, "1.0.0")
        .await
        .unwrap();
    assert!(matches!(
        replacement
            .activate(&Layout::new(root.path()), ENGINE)
            .unwrap(),
        Activation::Superseded
    ));
    assert_eq!(
        std::fs::read_to_string(engines.binary(ENGINE).unwrap()).unwrap(),
        "original"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_verified_but_unusable_release_cannot_displace_the_current_engine() {
    let (_root, engines) = installed();
    for script in ["#!/bin/sh\nexit 1\n", "#!/bin/sh\necho 1.1.01\n"] {
        let (vendor, _server) = Vendor::serving(script.as_bytes()).await;
        assert!(matches!(
            engines.update_when_idle(ENGINE, artifact(), &vendor).await,
            Err(UpdateError::UnexpectedVersion { .. })
        ));
    }
    assert_eq!(
        std::fs::read_to_string(engines.binary(ENGINE).unwrap()).unwrap(),
        "original"
    );
}

#[tokio::test(start_paused = true)]
async fn checks_at_startup_backs_off_then_resumes_hourly_after_recovery() {
    struct Offline(tokio::sync::mpsc::UnboundedSender<Instant>, AtomicUsize);
    impl Releases for Offline {
        fn latest(
            &self,
            _feed: Feed,
        ) -> impl Future<Output = Result<String, install::LatestVersionError>> {
            self.0.send(Instant::now()).unwrap();
            std::future::ready(match self.1.fetch_add(1, Ordering::SeqCst) {
                0 | 1 | 3 => Err(install::LatestVersionError::NoVersion {
                    url: "offline".into(),
                }),
                _ => Ok("1.0.0".to_owned()),
            })
        }

        fn resolve(
            &self,
            _feed: Feed,
            version: &str,
        ) -> impl Future<Output = Result<install::Resolved, install::ResolveError>> {
            std::future::ready(Err(install::ResolveError::NoBuild {
                version: version.to_owned(),
                platform: "offline",
            }))
        }
    }
    let (_root, engines) = installed();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let started = Instant::now();
    let task = tokio::spawn(async move {
        engines
            .follow(ENGINE, artifact(), &Offline(tx, AtomicUsize::new(0)))
            .await;
    });
    for minute in [0, 1, 3, 63, 64] {
        let checked = within("scheduled update check", Duration::from_mins(61), rx.recv())
            .await
            .unwrap();
        assert_eq!(checked.duration_since(started), Duration::from_mins(minute));
    }
    task.abort();
}
