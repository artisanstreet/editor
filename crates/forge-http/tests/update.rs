use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use tower::ServiceExt as _;

#[derive(Clone, Default)]
struct Recorder {
    launches: Arc<Mutex<Vec<Vec<String>>>>,
    finished: Arc<AtomicBool>,
    refuse: Arc<AtomicBool>,
}

struct Fake {
    finished: Arc<AtomicBool>,
}

impl Update for Fake {
    fn id(&self) -> UpdateId {
        UpdateId::Process(7)
    }

    fn finished(&mut self) -> Result<bool, WatchError> {
        Ok(self.finished.load(Ordering::SeqCst))
    }
}

impl Launcher for Recorder {
    fn launch(&self, args: &[&str]) -> Result<Box<dyn Update>, LaunchError> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(LaunchError::AeMissing {
                path: PathBuf::from("/nowhere/ae"),
            });
        }
        self.launches
            .lock()
            .unwrap()
            .push(args.iter().map(|arg| (*arg).to_owned()).collect());
        self.finished.store(false, Ordering::SeqCst);
        Ok(Box::new(Fake {
            finished: Arc::clone(&self.finished),
        }))
    }
}

fn router(launcher: Recorder) -> axum::Router {
    let dir = tempfile::tempdir().unwrap();
    let dir = Box::leak(Box::new(dir)).path().to_owned();
    let store = forge_store::Store::open(&dir).unwrap();
    let engines = forge_engines::Engines::new(&dir);
    let hub = forge_runs::Hub::new(store, engines, dir);
    let browsers =
        forge_browser::Broker::new(hub.clone(), "127.0.0.1:0".parse().unwrap(), "test".into());
    crate::routes::router(App {
        hub,
        forge_version: "test".into(),
        shutdown: tokio_util::sync::CancellationToken::new(),
        tasks: tokio_util::task::TaskTracker::new(),
        repositories: Arc::new(crate::repository::Repositories::new().unwrap()),
        icons: Arc::default(),
        pair_limiter: Arc::default(),
        folders: Arc::default(),
        browsers,
        updates: Arc::new(Updates::new(launcher)),
        settled: Arc::default(),
        desktop: Arc::new(crate::desktop::place::Desktop::InWsl(Arc::new(
            crate::desktop::place::WindowsComputer::named("Office"),
        ))),
        computers: crate::desktop::computer::tests::office(),
    })
}

async fn post_update(router: &axum::Router) -> (StatusCode, serde_json::Value) {
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri(artisan_api::UPDATE_PATH)
        .body(axum::body::Body::empty())
        .unwrap();
    request.extensions_mut().insert(crate::routes::TunnelAuth {
        account: "acct_00000000000000000000000000".into(),
    });
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, body)
}

#[tokio::test]
async fn an_editor_starts_one_update_at_a_time_and_another_once_it_ends() {
    let launcher = Recorder::default();
    let router = router(launcher.clone());

    assert_eq!(
        post_update(&router).await,
        (StatusCode::ACCEPTED, serde_json::Value::Null)
    );
    assert_eq!(
        *launcher.launches.lock().unwrap(),
        [vec!["update".to_owned(), "--yes".to_owned()]]
    );

    let (status, body) = post_update(&router).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "conflict", "{body}");
    assert_eq!(launcher.launches.lock().unwrap().len(), 1);

    launcher.finished.store(true, Ordering::SeqCst);
    assert_eq!(post_update(&router).await.0, StatusCode::ACCEPTED);
    assert_eq!(launcher.launches.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_forge_without_ae_refuses_the_update_with_the_reason() {
    let launcher = Recorder::default();
    launcher.refuse.store(true, Ordering::SeqCst);
    let router = router(launcher.clone());

    let (status, body) = post_update(&router).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "internal", "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("ae isn't installed at /nowhere/ae"),
        "{body}"
    );

    launcher.refuse.store(false, Ordering::SeqCst);
    assert_eq!(
        post_update(&router).await.0,
        StatusCode::ACCEPTED,
        "a refused launch leaves no update running"
    );
}
