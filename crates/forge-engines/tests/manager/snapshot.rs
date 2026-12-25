use super::*;
#[tokio::test]
async fn download_progress_publishes_only_installation_and_reconcile_updates_versions() {
    let folder = tempfile::tempdir().unwrap();
    let engines = Engines::new(folder.path());
    let engine = EngineId::Codex;
    *lock(&engines.slot(engine).versions) = vec![PublishedVersion {
        version: "1.0.0".into(),
        installed: true,
        current: true,
        unsupported: false,
    }]
    .into();
    let before = engines.status(engine);
    let mut events = engines.subscribe();
    engines.apply(
        engine,
        &Event::Start {
            version: "2.0.0".into(),
        },
    );
    engines.apply(
        engine,
        &Event::Progress {
            received: 100,
            total: Some(1000),
        },
    );
    let EngineChange::Full(_) = events.recv().await.unwrap() else {
        panic!("start must publish metadata");
    };
    let EngineChange::Install {
        engine: progress_engine,
        install: progress_install,
    } = events.recv().await.unwrap()
    else {
        panic!("progress must publish only installation");
    };
    assert_eq!(progress_engine, engine);
    assert!(matches!(
        progress_install,
        InstallState::Downloading { received: 100, .. }
    ));
    engines.reconcile_install(engine);
    assert!(before.versions[0].installed);
    assert!(!engines.status(engine).versions[0].installed);
}
