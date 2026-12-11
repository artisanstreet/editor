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
