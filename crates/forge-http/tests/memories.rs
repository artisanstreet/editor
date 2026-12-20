use crate::tests::{forge, paired};
use artisan_api::{
    ApiError, ExtensionFailure, Failure, Memory, MemoryKind, MemoryScope, MemorySummary, ProjectId,
    ReviseMemory,
};
use forge_store::memories::{self as store, NewMemory};
use serde_json::json;

async fn remember(
    store: &forge_store::Store,
    scope: store::MemoryScope,
    name: &str,
    kind: store::MemoryKind,
) {
    let memory = NewMemory::new(
        scope,
        name,
        kind,
        &format!("about {name}"),
        &format!("{name} body"),
    )
    .unwrap();
    store.remember(memory).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[expect(clippy::too_many_lines, reason = "one scenario walked step by step")]
async fn the_editor_lists_reads_revises_and_forgets_memories_in_every_scope() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "memories").await;
    let app = ProjectId::from("app");
    remember(
        &store,
        store::MemoryScope::Global,
        "tone",
        store::MemoryKind::Feedback,
    )
    .await;
    remember(
        &store,
        store::MemoryScope::Project(app.clone()),
        "deploys",
        store::MemoryKind::Project,
    )
    .await;
    remember(
        &store,
        store::MemoryScope::Project(app.clone()),
        "tone",
        store::MemoryKind::Reference,
    )
    .await;
    let project = MemoryScope::Project {
        project: app.clone(),
    };

    let listed: Vec<MemorySummary> = editor
        .http()
        .get(editor.url("/memories"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let index: Vec<_> = listed
        .iter()
        .map(|memory| {
            (
                memory.scope.clone(),
                memory.name.as_str(),
                memory.kind,
                memory.description.as_str(),
            )
        })
        .collect();
    assert_eq!(
        index,
        [
            (
                MemoryScope::Global,
                "tone",
                MemoryKind::Feedback,
                "about tone"
            ),
            (
                project.clone(),
                "deploys",
                MemoryKind::Project,
                "about deploys"
            ),
            (project.clone(), "tone", MemoryKind::Reference, "about tone"),
        ]
    );

    let read: Memory = editor
        .http()
        .get(editor.url(&project.path("tone")))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(read.body, "tone body");
    assert_eq!(read.summary.kind, MemoryKind::Reference);

    let revised = editor
        .http()
        .put(editor.url(&MemoryScope::Global.path("tone")))
        .json(&ReviseMemory {
            description: "  how to\nwrite ".into(),
            body: " plain words \n".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(revised.status(), 200);
    let revised: Memory = revised.json().await.unwrap();
    assert_eq!(
        (
            revised.summary.description.as_str(),
            revised.body.as_str(),
            revised.summary.kind
        ),
        ("how to write", "plain words", MemoryKind::Feedback)
    );
    let stored = store
        .memory(
            &store::MemoryScope::Global,
            &store::MemoryName::parse("tone").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored.entry.description.as_str(), stored.body.as_str()),
        ("how to write", "plain words")
    );
    let untouched = store
        .memory(
            &store::MemoryScope::Project(app.clone()),
            &store::MemoryName::parse("tone").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(untouched.body, "tone body", "a revision stays in its scope");

    let forgotten = editor
        .http()
        .delete(editor.url(&project.path("deploys")))
        .send()
        .await
        .unwrap();
    assert_eq!(forgotten.status(), 204);
    let left: Vec<MemorySummary> = editor
        .http()
        .get(editor.url("/memories"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        left.iter()
            .map(|memory| memory.name.as_str())
            .collect::<Vec<_>>(),
        ["tone", "tone"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_and_invalid_memories_are_refused_without_changing_anything() {
    let (_dir, address, store) = forge().await;
    let editor = paired(&store, address, "memories").await;
    remember(
        &store,
        store::MemoryScope::Global,
        "tone",
        store::MemoryKind::User,
    )
    .await;
    let elsewhere = MemoryScope::Project {
        project: ProjectId::from("elsewhere"),
    };

    for (method, path) in [
        (reqwest::Method::GET, elsewhere.path("tone")),
        (reqwest::Method::DELETE, MemoryScope::Global.path("absent")),
        (reqwest::Method::GET, MemoryScope::Global.path("Not-A-Name")),
        (reqwest::Method::PUT, elsewhere.path("tone")),
    ] {
        let response = editor
            .http()
            .request(method.clone(), editor.url(&path))
            .json(&json!({"description": "fine", "body": "fine"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 404, "{method} {path}");
        assert!(
            matches!(
                response.json::<ApiError>().await.unwrap().failure,
                Failure::Extension(ExtensionFailure::UnknownMemory { .. })
            ),
            "{method} {path} names the missing memory"
        );
    }

    let empty = editor
        .http()
        .put(editor.url(&MemoryScope::Global.path("tone")))
        .json(&ReviseMemory {
            description: "fine".into(),
            body: "  \n".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(empty.status(), 400);
    assert!(matches!(
        empty.json::<ApiError>().await.unwrap().failure,
        Failure::Extension(ExtensionFailure::InvalidMemory { name, .. }) if name == "tone"
    ));
    let kept = store
        .memory(
            &store::MemoryScope::Global,
            &store::MemoryName::parse("tone").unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.body, "tone body");
    assert_eq!(
        store.memory_summaries().await.unwrap().len(),
        1,
        "a revision of an unknown memory doesn't create one"
    );
}
