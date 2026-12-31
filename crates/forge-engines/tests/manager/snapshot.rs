use super::*;

#[test]
fn command_snapshots_follow_overrides_and_discovery_without_rebuilding_on_read() {
    let folder = tempfile::tempdir().unwrap();
    let engines = Engines::new(folder.path());
    let engine = EngineId::Codex;
    let original = engines.commands(engine);
    let command = |name: &str| SlashCommand {
        name: name.into(),
        description: "From the engine".into(),
        hint: None,
    };
    engines.set_commands(engine, vec![command("/review"), command("/compact")]);
    let overridden = engines.commands(engine);
    assert_eq!(
        overridden.as_ref(),
        &[command("review"), command("compact")]
    );
    let revision = engines.revision();
    engines.set_commands(engine, vec![command("review"), command("compact")]);
    assert_eq!(engines.revision(), revision);
    assert!(Arc::ptr_eq(&overridden, &engines.status(engine).commands));

    let slot = engines.slot(engine);
    let generation = lock(&slot.models).generation;
    let listing = Listing {
        commands: Some(vec![command("/explain")]),
        ..Listing::default()
    };
    commit_model_refresh(slot, engine, true, generation, Ok(listing)).unwrap();
    let discovered = engines.commands(engine);
    assert_eq!(
        discovered.as_ref(),
        &[command("explain"), original[0].clone()]
    );
    assert!(Arc::ptr_eq(&discovered, &engines.status(engine).commands));
    assert_eq!(overridden[1], command("compact"));
    engines.set_commands(engine, Vec::new());
    assert_eq!(engines.commands(engine), original);
}

#[test]
fn download_progress_shares_catalog_allocations_and_preserves_prior_snapshots() {
    let folder = tempfile::tempdir().unwrap();
    let engines = Engines::new(folder.path());
    let engine = EngineId::Codex;
    lock(&engines.slot(engine).models).listing = Some(CachedListing::from(Listing {
        models: vec![Model {
            id: "fixture-model1".into(),
            ..Model::default()
        }],
        default: Some("fixture-model1".into()),
        ..Listing::default()
    }));
    *lock(&engines.slot(engine).versions) = vec![PublishedVersion {
        version: "1.0.0".into(),
        installed: true,
        current: true,
        unsupported: false,
    }]
    .into();
    let before = engines.status(engine);
    let listing = engines.cached_listing(engine);
    assert!(Arc::ptr_eq(&before.models, &listing.models));
    assert_eq!(listing.default, before.default_model);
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
    let EngineChange::Full(started) = events.try_recv().unwrap() else {
        panic!("start must publish metadata");
    };
    let EngineChange::Install {
        engine: progress_engine,
        install: progress_install,
    } = events.try_recv().unwrap()
    else {
        panic!("progress must publish only installation");
    };
    assert_eq!(started.engine, engine);
    assert_eq!(progress_engine, engine);
    let progress = engines.status(engine);
    assert!(Arc::ptr_eq(&before.models, &started.models));
    assert!(Arc::ptr_eq(&before.models, &progress.models));
    assert!(Arc::ptr_eq(&before.versions, &progress.versions));
    assert!(matches!(
        progress_install,
        InstallState::Downloading { received: 100, .. }
    ));
    engines.reconcile_install(engine);
    assert!(before.versions[0].installed);
    assert!(!engines.status(engine).versions[0].installed);
}
