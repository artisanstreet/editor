use artisan_api::ProjectId;
use forge_store::Store;
use forge_store::memories::{
    InvalidMemory, MAX_MEMORIES_PER_SCOPE, MemoryKind, MemoryName, MemoryScope, NewMemory,
    RememberFailure, Remembered,
};

fn memory(scope: &MemoryScope, name: &str, body: &str) -> NewMemory {
    NewMemory::new(
        scope.clone(),
        name,
        MemoryKind::Feedback,
        &format!("about {name}"),
        body,
    )
    .expect("invariant: the test memory is valid")
}

#[tokio::test]
async fn remembering_a_name_again_replaces_it_and_only_its_scope_sees_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let app = ProjectId::from("app");
    let other = ProjectId::from("other");
    let here = MemoryScope::Project(app.clone());

    assert_eq!(
        store
            .remember(memory(&here, "tabs", "use tabs"))
            .await
            .unwrap(),
        Remembered::Saved
    );
    assert_eq!(
        store
            .remember(memory(&here, "tabs", "use spaces"))
            .await
            .unwrap(),
        Remembered::Replaced
    );
    store
        .remember(memory(&MemoryScope::Global, "tabs", "global tabs"))
        .await
        .unwrap();
    store
        .remember(memory(
            &MemoryScope::Project(other.clone()),
            "elsewhere",
            "x",
        ))
        .await
        .unwrap();

    let index = store.memory_index(&app).await.unwrap();
    let seen: Vec<_> = index
        .iter()
        .map(|entry| (entry.scope.clone(), entry.name.as_str()))
        .collect();
    assert_eq!(
        seen,
        [(MemoryScope::Global, "tabs"), (here.clone(), "tabs")],
        "a project sees global memories first, then its own, and never another project's"
    );

    let name = MemoryName::parse("tabs").unwrap();
    let bodies: Vec<_> = store
        .read_memory(&app, &name)
        .await
        .unwrap()
        .into_iter()
        .map(|memory| memory.body)
        .collect();
    assert_eq!(bodies, ["global tabs", "use spaces"]);

    assert!(store.forget(&here, &name).await.unwrap());
    assert!(!store.forget(&here, &name).await.unwrap());
    assert_eq!(store.memory_index(&app).await.unwrap().len(), 1);
}

#[tokio::test]
async fn edits_and_imports_keep_same_named_memories_separate() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let global = MemoryScope::Global;
    let project = MemoryScope::Project(ProjectId::new());
    let other = MemoryScope::Project(ProjectId::new());
    let name = MemoryName::parse("style").unwrap();

    for (scope, body) in [
        (&project, "Tabs"),
        (&global, "Spaces"),
        (&other, "Two spaces"),
    ] {
        assert!(
            store
                .remember_unless_known(memory(scope, "style", body))
                .await
                .unwrap()
        );
    }
    let edit = forge_store::memories::MemoryRevision::new("Formatting", "Four spaces").unwrap();
    store
        .revise_memory(&global, &name, edit)
        .await
        .unwrap()
        .unwrap();
    assert!(store.forget(&project, &name).await.unwrap());
    assert!(store.memory(&project, &name).await.unwrap().is_none());
    for (scope, expected) in [(&global, "Four spaces"), (&other, "Two spaces")] {
        assert_eq!(
            store.memory(scope, &name).await.unwrap().unwrap().body,
            expected
        );
    }
}

#[tokio::test]
async fn a_batch_matches_individual_scope_lookups_in_one_read() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = ProjectId::from("app");
    let here = MemoryScope::Project(project.clone());
    let elsewhere = MemoryScope::Project(ProjectId::from("game"));
    for (scope, name, body) in [
        (&here, "tabs", "spaces"),
        (&MemoryScope::Global, "tabs", "tabs"),
        (&elsewhere, "tabs", "other project"),
        (&elsewhere, "hidden", "private"),
        (&MemoryScope::Global, "style", "short"),
        (&here, "accent", "indigo"),
    ] {
        store.remember(memory(scope, name, body)).await.unwrap();
    }
    let names: Vec<_> = ["tabs", "missing", "style", "hidden", "accent"]
        .into_iter()
        .cycle()
        .take(20)
        .map(|name| MemoryName::parse(name).unwrap())
        .collect();
    let mut expected = Vec::new();
    for name in &names {
        expected.push(store.read_memory(&project, name).await.unwrap());
    }
    let before = store.read_count();
    let found = store.read_memories(&project, &names).await.unwrap();
    assert_eq!(found, expected);
    assert_eq!(store.read_count() - before, 1, "one read for all names");
}

#[tokio::test]
async fn memory_search_keeps_stronger_late_matches_and_only_the_latest_revision() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = ProjectId::new();
    let here = MemoryScope::Project(project.clone());
    for name in ["archive", "build", "cache"] {
        store
            .remember(memory(&MemoryScope::Global, name, "Blue"))
            .await
            .unwrap();
    }
    store
        .remember(memory(&here, "obsolete", "Blue"))
        .await
        .unwrap();
    store
        .remember(memory(&here, "obsolete", "Red"))
        .await
        .unwrap();
    store.remember(memory(&here, "blue", "Teal")).await.unwrap();
    store
        .remember(memory(&here, "sky-blue", "Blue"))
        .await
        .unwrap();

    let all = store.search_memories(&project, "BLUE", 20).await.unwrap();
    assert_eq!(all.len(), 5);
    assert_eq!(all[0].memory.entry.name.as_str(), "sky-blue");
    assert_eq!(all[1].memory.entry.name.as_str(), "blue");
    for limit in 0..=all.len() {
        assert_eq!(
            store
                .search_memories(&project, "Blue", limit)
                .await
                .unwrap(),
            all[..limit]
        );
    }
}

#[tokio::test]
async fn a_full_scope_refuses_new_names_but_still_replaces_existing_ones() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let scope = MemoryScope::Global;
    for index in 0..MAX_MEMORIES_PER_SCOPE {
        store
            .remember(memory(&scope, &format!("m{index}"), "x"))
            .await
            .unwrap();
    }
    let error = store
        .remember(memory(&scope, "one-more", "x"))
        .await
        .unwrap_err();
    assert!(
        matches!(*error.cause, RememberFailure::Full { .. }),
        "{error:?}"
    );
    assert_eq!(
        store.remember(memory(&scope, "m0", "y")).await.unwrap(),
        Remembered::Replaced
    );
    let project = MemoryScope::Project(ProjectId::from("app"));
    store
        .remember(memory(&project, "one-more", "x"))
        .await
        .unwrap();
}

#[test]
fn new_memories_are_normalized_or_refused_at_the_boundary() {
    let made = NewMemory::new(
        MemoryScope::Global,
        "  no-jump-scares ",
        MemoryKind::User,
        "Prefers\n  dread   over\tshock",
        "\n body \n",
    )
    .unwrap();
    assert_eq!(made.entry().name.as_str(), "no-jump-scares");
    assert_eq!(made.entry().description, "Prefers dread over shock");

    let refused = |name: &str, description: &str, body: &str| {
        NewMemory::new(
            MemoryScope::Global,
            name,
            MemoryKind::User,
            description,
            body,
        )
        .unwrap_err()
    };
    assert!(matches!(
        refused("No Caps", "d", "b"),
        InvalidMemory::Name { .. }
    ));
    assert!(matches!(
        refused("-edge", "d", "b"),
        InvalidMemory::Name { .. }
    ));
    assert_eq!(refused("ok", " \n ", "b"), InvalidMemory::EmptyDescription);
    assert_eq!(refused("ok", "d", "   "), InvalidMemory::EmptyBody);
    assert!(matches!(
        refused("ok", &"d".repeat(201), "b"),
        InvalidMemory::Description { chars: 201 }
    ));
}

#[tokio::test]
async fn the_daemon_upgrade_preserves_scope_and_starts_correction_history_with_existing_memories() {
    use forge_store::memories::MemoryOrigin;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = MemoryScope::Project(ProjectId::new());
    let global = MemoryScope::Global;
    for (scope, body) in [(&project, "Use spaces"), (&global, "Use tabs")] {
        store.remember(memory(scope, "style", body)).await.unwrap();
    }
    drop(store);
    let database = rusqlite::Connection::open(dir.path().join("forge.sqlite3")).unwrap();
    database
        .execute_batch(include_str!("memories/downgrade_to_v43.sql"))
        .unwrap();
    drop(database);
    let store = Store::open(dir.path()).unwrap();
    let name = MemoryName::parse("style").unwrap();
    let origin = MemoryOrigin::Stated {
        thread: artisan_api::ThreadId::new(),
    };
    store
        .remember_from(memory(&project, "style", "Use four spaces"), origin.clone())
        .await
        .unwrap();
    let versions = store.memory_history(&project, &name).await.unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].origin, origin);
    assert_eq!(versions[0].memory.body, "Use four spaces");
    assert_eq!(versions[1].origin, MemoryOrigin::Existing);
    assert_eq!(versions[1].memory.body, "Use spaces");
    let edit = forge_store::memories::MemoryRevision::new("Formatting", "Use two spaces").unwrap();
    let saved = store
        .revise_memory(&project, &name, edit)
        .await
        .unwrap()
        .unwrap();
    let corrected = store.memory_history(&project, &name).await.unwrap();
    assert_eq!(corrected[0].memory, saved);
    assert_eq!(corrected[1..], versions);

    assert!(store.forget(&project, &name).await.unwrap());
    assert!(
        store
            .memory_history(&project, &name)
            .await
            .unwrap()
            .is_empty()
    );
    let remaining = store.memory_history(&global, &name).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].memory.body, "Use tabs");
    assert_eq!(remaining[0].origin, MemoryOrigin::Existing);
}
