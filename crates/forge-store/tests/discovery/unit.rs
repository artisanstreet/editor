use super::{FileActivity, FileCursor};
use crate::{NewItem, READ_SLOTS, Store};
use artisan_api::{
    Collection, CreateProject, CreateThread, EngineConfig, EngineId, FileChange, FileOp, ItemId,
    ItemKind, ProjectId, Status, ThreadId, ToolKind,
};
use std::sync::Arc;

struct Home {
    _dir: tempfile::TempDir,
    store: Store,
    project: ProjectId,
    thread: ThreadId,
}

impl Home {
    async fn open() -> Self {
        let dir = tempfile::tempdir().expect("create the data folder");
        let store = Store::open(dir.path()).expect("open the store");
        let (project, thread) = Self::thread(&store, "/work/app").await;
        Self {
            _dir: dir,
            store,
            project,
            thread,
        }
    }

    async fn thread(store: &Store, path: &str) -> (ProjectId, ThreadId) {
        let project = store
            .create_project(CreateProject {
                id: ProjectId::new(),
                path: path.into(),
                name: None,
            })
            .await
            .expect("create a project")
            .id;
        let thread = store
            .create_thread(CreateThread {
                id: ThreadId::new(),
                project_id: project.clone(),
                config: EngineConfig::new(EngineId::Claude),
                title: Some(path.into()),
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .expect("create a thread")
            .id;
        (project, thread)
    }

    async fn edit(&self, thread: &ThreadId, paths: &[&str]) {
        self.store
            .upsert_item(NewItem {
                id: ItemId::new(),
                thread_id: thread.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::Done,
                kind: ItemKind::Tool {
                    tool: ToolKind::Edit {
                        changes: Collection::Inline(
                            paths
                                .iter()
                                .map(|path| FileChange {
                                    path: (*path).to_owned(),
                                    op: FileOp::Modify,
                                    diff: None,
                                })
                                .collect(),
                        ),
                    },
                    title: None,
                    output: None,
                    exit_code: None,
                    approval: None,
                },
            })
            .await
            .expect("save an edit");
    }

    async fn page(
        &self,
        project: Option<&ProjectId>,
        paths: &[&str],
        contains: bool,
        cursor: Option<FileCursor>,
        limit: u32,
    ) -> (Vec<FileActivity>, Option<FileCursor>) {
        let page = self
            .store
            .discover_file_activity(
                project.cloned(),
                paths.iter().map(ToString::to_string).collect(),
                contains,
                cursor,
                limit,
            )
            .await
            .expect("find the file activity");
        let next = page
            .next_cursor
            .map(|cursor| serde_json::from_str(&cursor).expect("the next cursor reads back"));
        (page.activity, next)
    }

    async fn touched(&self, paths: &[&str], contains: bool) -> Vec<String> {
        let (activity, next) = self.page(None, paths, contains, None, 200).await;
        assert!(next.is_none(), "one page holds every hit");
        activity.into_iter().map(|touch| touch.path).collect()
    }
}

#[tokio::test]
async fn file_activity_answers_while_every_transcript_read_slot_is_taken() {
    let home = Home::open().await;
    home.edit(&home.thread, &["/work/app/src/scene.rs"]).await;
    let _transcripts = Arc::clone(&home.store.inner.read_slots)
        .acquire_many_owned(u32::try_from(READ_SLOTS).expect("a few slots"))
        .await
        .expect("take every read slot");

    let found = tokio::time::timeout(
        test_support::wait::LIVENESS,
        home.touched(&["/work/app/src/scene.rs"], false),
    )
    .await
    .expect("file activity never waits for a transcript read");

    assert_eq!(found, ["/work/app/src/scene.rs"]);
}

#[tokio::test]
async fn a_path_is_found_whatever_separators_and_windows_case_it_was_reported_with() {
    let home = Home::open().await;
    for path in [
        "/work/app/src/scene.rs",
        "C:\\Work\\App\\Src\\Main.rs",
        "\\\\Server\\Share\\Notes.md",
        "/a/b",
        "/work/say \"hi\".txt",
    ] {
        home.edit(&home.thread, &[path]).await;
    }
    let cases: [(&[&str], bool, &[&str]); 11] = [
        (
            &["/work/app/src/scene.rs"],
            false,
            &["/work/app/src/scene.rs"],
        ),
        (&["/work/app/src/Scene.rs"], false, &[]),
        (&["/work/app/src"], false, &[]),
        (
            &["c:/work/app/src/main.rs"],
            false,
            &["C:/Work/App/Src/Main.rs"],
        ),
        (
            &["//server/share/notes.md"],
            false,
            &["//Server/Share/Notes.md"],
        ),
        (&["/a/b"], false, &["/a/b"]),
        (
            &["app/src/"],
            true,
            &["C:/Work/App/Src/Main.rs", "/work/app/src/scene.rs"],
        ),
        (&["ene.r"], true, &["/work/app/src/scene.rs"]),
        (&["a/"], true, &["/a/b"]),
        (&["\"hi\""], true, &["/work/say \"hi\".txt"]),
        (
            &["/a/b", "/work/app/src/scene.rs"],
            false,
            &["/a/b", "/work/app/src/scene.rs"],
        ),
    ];
    for (paths, contains, expected) in cases {
        assert_eq!(home.touched(paths, contains).await, expected, "{paths:?}");
    }
}

#[tokio::test]
async fn file_activity_pages_return_every_touch_once_and_stay_inside_the_project() {
    let edits: [&[&str]; 3] = [
        &["/src/one.rs", "/src/two.rs", "/src/three.rs"],
        &["/src/four.rs", "/docs/notes.md"],
        &["/src/five.rs", "/src/six.rs"],
    ];
    for needle in ["/src/", "/s"] {
        let home = Home::open().await;
        let (_, elsewhere) = Home::thread(&home.store, "/work/other").await;
        for paths in edits {
            home.edit(&home.thread, paths).await;
            home.edit(&elsewhere, paths).await;
        }
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let (activity, next) = home
                .page(Some(&home.project), &[needle], true, cursor, 2)
                .await;
            for touch in activity {
                assert_eq!(touch.thread, home.thread);
                seen.push(touch.path);
            }
            assert!(seen.len() <= 6, "a page repeated: {seen:?}");
            let Some(next) = next else { break };
            cursor = Some(next);
            home.edit(&home.thread, &["/src/later.rs"]).await;
        }
        assert_eq!(
            seen,
            [
                "/src/six.rs",
                "/src/five.rs",
                "/src/four.rs",
                "/src/two.rs",
                "/src/three.rs",
                "/src/one.rs"
            ],
            "newest first, and nothing saved after the first page"
        );
    }
}
