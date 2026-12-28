use super::*;
use artisan_api::{CreateProject, ProjectId};
use forge_store::Store;
use forge_store::memories::MemoryName;

fn project(id: &str, path: &str, removed: bool) -> Project {
    Project {
        id: ProjectId::from(id),
        path: path.to_owned(),
        name: id.to_owned(),
        seq: 0,
        created_at: 0,
        removed,
        web_url: None,
    }
}

#[test]
fn claude_memory_files_parse_in_both_front_matter_layouts() {
    let current = parse(
        MemoryScope::Global,
        "ignored-stem",
        "---\nname: pnpm-only\ndescription: Use pnpm\nmetadata:\n  type: feedback\n---\n\nUse pnpm.\n**Why:** corepack broke.\n",
    )
    .unwrap();
    assert_eq!(current.entry().name.as_str(), "pnpm-only");
    assert_eq!(current.entry().kind, MemoryKind::Feedback);
    assert_eq!(current.entry().description, "Use pnpm");

    let older = parse(
        MemoryScope::Global,
        "no-jump-scares",
        "---\r\ndescription: Dread over shock\r\ntype: user\r\n---\r\nNo jump scares.",
    )
    .unwrap();
    assert_eq!(
        older.entry().name.as_str(),
        "no-jump-scares",
        "a file without a name is named after itself"
    );
    assert_eq!(older.entry().kind, MemoryKind::User);

    assert!(matches!(
        parse(MemoryScope::Global, "plain", "Just text."),
        Err(ParseMemoryError::NoFrontMatter)
    ));
    assert!(matches!(
        parse(MemoryScope::Global, "x", "---\ndescription: d\n---\nbody"),
        Err(ParseMemoryError::NoKind)
    ));
    assert!(matches!(
        parse(
            MemoryScope::Global,
            "x",
            "---\ndescription: d\ntype: todo\n---\nbody"
        ),
        Err(ParseMemoryError::UnknownKind { .. })
    ));
}

#[test]
fn only_a_live_project_with_the_same_folder_keeps_its_memories_scoped() {
    let projects = [
        project("editor", "/home/u/projects/editor", false),
        project("docs", "/home/u/résumé.v2", false),
        project("old", "/home/u/old.app", true),
        project("scratch", "/home/u/.local/share/forge/scratch", false),
    ];
    assert_eq!(
        scope_for("-home-u-projects-editor", &projects),
        MemoryScope::Project(ProjectId::from("editor"))
    );
    assert_eq!(
        scope_for("-home-u-r-sum--v2", &projects),
        MemoryScope::Project(ProjectId::from("docs"))
    );
    assert_eq!(
        scope_for("-home-u-r-sum--v", &projects),
        MemoryScope::Global
    );
    assert_eq!(scope_for("-home-u-old-app", &projects), MemoryScope::Global);
    assert_eq!(
        scope_for(
            "-home-u--local-share-forge-scratch-2026-11-10-plan-a1b2",
            &projects
        ),
        MemoryScope::Global,
        "scratch threads' memories become global"
    );
}

#[tokio::test]
async fn the_import_runs_once_and_never_overwrites_a_memory_artisan_already_has() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("store")).unwrap();
    let editor = ProjectId::from("editor");
    store
        .create_project(CreateProject {
            id: editor.clone(),
            path: "/home/u/editor".into(),
            name: None,
        })
        .await
        .unwrap();
    let hub = Hub::new(
        store.clone(),
        forge_engines::Engines::new(dir.path()),
        dir.path().to_path_buf(),
    );
    let root = hub
        .engines()
        .home(EngineId::Claude)
        .join(".claude/projects");
    let write = |folder: &str, file: &str, text: &str| {
        let memory = root.join(folder).join("memory");
        std::fs::create_dir_all(&memory).unwrap();
        std::fs::write(memory.join(file), text).unwrap();
    };
    let memory = |name: &str, body: &str| {
        format!(
            "---\nname: {name}\ndescription: about {name}\nmetadata:\n  type: project\n---\n{body}\n"
        )
    };
    write("-home-u-editor", "MEMORY.md", "- [index](x.md)");
    write("-home-u-editor", "pnpm.md", &memory("pnpm", "from Claude"));
    write("-home-u-editor", "broken.md", "no front matter");
    write(
        "-tmp-scratch-thread",
        "voice.md",
        &memory("voice", "global now"),
    );
    store
        .remember(
            NewMemory::new(
                MemoryScope::Project(editor.clone()),
                "pnpm",
                MemoryKind::Project,
                "newer",
                "from Artisan",
            )
            .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(
        hub.import_claude_memories().await.unwrap(),
        Imported::Done {
            saved: 1,
            known: 1,
            unreadable: 1
        }
    );
    let bodies = |name: &'static str| {
        let store = store.clone();
        let editor = editor.clone();
        async move {
            store
                .read_memory(&editor, &MemoryName::parse(name).unwrap())
                .await
                .unwrap()
                .into_iter()
                .map(|memory| (memory.entry.scope, memory.body))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        bodies("pnpm").await,
        [(
            MemoryScope::Project(editor.clone()),
            "from Artisan".to_owned()
        )]
    );
    assert_eq!(
        bodies("voice").await,
        [(MemoryScope::Global, "global now".to_owned())]
    );

    write("-home-u-editor", "late.md", &memory("late", "x"));
    assert_eq!(
        hub.import_claude_memories().await.unwrap(),
        Imported::AlreadyDone
    );
    assert_eq!(
        bodies("late").await,
        <[(MemoryScope, String); 0]>::default()
    );
    hub.shutdown();
}
