use artisan_api::{
    Collection, CreateProject, CreateThread, EngineConfig, EngineId, FileChange, FileOp, ItemId,
    ItemKind, Output, Phase, ProjectId, Run, RunId, RunState, Status, ThreadId, ToolKind,
    UpdateThread, Usage, now,
};
use forge_store::{GrepFailure, GrepField, GrepQuery, NewItem, RecallScope, Store};

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).expect("31 bits fit in usize") % sides
    }
}

#[path = "recall/churn.rs"]
mod churn;
#[path = "recall/paging.rs"]
mod paging;

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn thread(store: &Store, engine: EngineId, title: &str) -> ThreadId {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .unwrap();
    store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(engine),
            title: Some(title.into()),
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id
}

fn item(thread: &ThreadId, status: Status, kind: ItemKind) -> NewItem {
    NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status,
        kind,
    }
}

fn said(thread: &ThreadId, text: &str) -> NewItem {
    item(
        thread,
        Status::Done,
        ItemKind::AssistantMessage {
            text: text.into(),
            phase: Phase::Final,
        },
    )
}

#[tokio::test]
async fn an_agent_finds_what_another_thread_said_and_where() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let fixed = thread(&store, EngineId::Claude, "Scene bound fix").await;
    let other = thread(&store, EngineId::Codex, "Sidebar polish").await;
    store
        .upsert_item(said(
            &fixed,
            "The thread froze because the scene bound stops at 512 items.\nRaising it fixed the freeze.",
        ))
        .await
        .unwrap();
    store
        .upsert_item(said(&other, "The sidebar now groups unread threads."))
        .await
        .unwrap();
    store
        .upsert_item(edited(
            &fixed,
            &["crates/editor-conversation/src/scene.rs".to_owned()],
        ))
        .await
        .unwrap();
    store
        .upsert_item(shell(
            &other,
            "cargo test -p editor-sidebar",
            "test result: ok. 41 passed; 0 failed",
        ))
        .await
        .unwrap();

    let found = store
        .recall_search(
            RecallScope::default(),
            "scene bound".into(),
            false,
            10,
            None,
        )
        .await
        .unwrap();
    assert_eq!(found.hits.len(), 1, "{found:?}");
    assert_eq!(found.hits[0].thread_id, fixed);
    assert_eq!(
        found.hits[0].thread_title.as_deref(),
        Some("Scene bound fix")
    );
    assert!(
        found.hits[0].snippet.contains("**sce"),
        "{}",
        found.hits[0].snippet
    );

    let codex_only = RecallScope {
        engine: Some(EngineId::Codex),
        ..RecallScope::default()
    };
    let none = store
        .recall_search(codex_only, "scene bound".into(), false, 10, None)
        .await
        .unwrap();
    assert_eq!(none.hits, <[forge_store::SearchHit; 0]>::default());

    let quiet = store
        .recall_search(RecallScope::default(), "41 passed".into(), false, 10, None)
        .await
        .unwrap();
    assert_eq!(quiet.hits, <[forge_store::SearchHit; 0]>::default());
    let loud = store
        .recall_search(RecallScope::default(), "41 passed".into(), true, 10, None)
        .await
        .unwrap();
    assert_eq!(loud.hits[0].thread_id, other);

    let grep = store
        .recall_grep(
            RecallScope::default(),
            GrepQuery {
                pattern: r"scene bound stops at \d+".into(),
                ignore_case: false,
                output: false,
                context: 1,
                max_matches: None,
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(grep.matches.len(), 1);
    assert_eq!(grep.matches[0].line, 1);
    assert_eq!(grep.matches[0].after, vec!["Raising it fixed the freeze."]);
    assert_eq!(grep.next, None);

    let touched = store
        .recall_touching(RecallScope::default(), "scene.rs".into(), 10)
        .await
        .unwrap();
    assert_eq!(touched.len(), 1);
    assert_eq!(touched[0].thread_id, fixed);
    assert_eq!(touched[0].op, "edit");
}

#[tokio::test]
async fn an_edited_item_is_found_by_its_new_text_only() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store, EngineId::Claude, "Drafts").await;
    let mut draft = said(&thread, "first wording about pelicans");
    store.upsert_item(draft.clone()).await.unwrap();
    draft.kind = ItemKind::AssistantMessage {
        text: "second wording about flamingos".into(),
        phase: Phase::Final,
    };
    store.upsert_item(draft).await.unwrap();
    let search =
        |query: &str| store.recall_search(RecallScope::default(), query.into(), false, 10, None);
    assert_eq!(
        search("pelicans").await.unwrap().hits,
        <[forge_store::SearchHit; 0]>::default()
    );
    assert_eq!(search("flamingos").await.unwrap().hits.len(), 1);
}

#[tokio::test]
async fn a_pattern_that_does_not_compile_says_so() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let error = store
        .recall_grep(
            RecallScope::default(),
            GrepQuery {
                pattern: "(unclosed".into(),
                ignore_case: false,
                output: false,
                context: 0,
                max_matches: None,
                cursor: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(*error.cause, GrepFailure::Pattern(_)), "{error:#}");
}

fn grep(pattern: &str, output: bool, max: u32) -> GrepQuery {
    GrepQuery {
        pattern: pattern.into(),
        ignore_case: false,
        output,
        context: 0,
        max_matches: Some(max),
        cursor: None,
    }
}

fn shell(thread: &ThreadId, command: &str, output: &str) -> NewItem {
    item(
        thread,
        Status::Done,
        ItemKind::Tool {
            tool: ToolKind::Shell {
                command: command.into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: Some(Output::from_text(output)),
            exit_code: Some(0),
            approval: None,
        },
    )
}

#[tokio::test]
async fn grep_across_unarchived_threads_keeps_scope_and_order_when_resuming() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let earlier = thread(&store, EngineId::Claude, "Earlier").await;
    let later = thread(&store, EngineId::Claude, "Later").await;
    let hidden = thread(&store, EngineId::Claude, "Archived").await;
    let other = thread(&store, EngineId::Codex, "Other").await;
    for entry in [
        said(&earlier, "hit one"),
        said(&hidden, "hit hidden"),
        said(&other, "hit other"),
        shell(&later, "cargo build", "hit two"),
    ] {
        store.upsert_item(entry).await.unwrap();
    }
    store
        .update_thread(
            &hidden,
            UpdateThread {
                archived: Some(true),
                ..UpdateThread::default()
            },
        )
        .await
        .unwrap();
    let scope = RecallScope {
        skip_archived: true,
        engine: Some(EngineId::Claude),
        ..RecallScope::default()
    };
    let mut query = grep("hit", true, 1);
    let page = store
        .recall_grep(scope.clone(), query.clone())
        .await
        .unwrap();
    let [first] = page.matches.as_slice() else {
        panic!("expected the newest visible match")
    };
    assert_eq!(first.thread_id, later);
    assert_eq!(first.field, GrepField::Output);
    assert_eq!(first.text, "hit two");
    query.cursor = Some(page.next.unwrap());
    query.max_matches = Some(5);
    let rest = store.recall_grep(scope, query).await.unwrap();
    let [last] = rest.matches.as_slice() else {
        panic!("expected just the earlier visible match")
    };
    assert_eq!(last.thread_id, earlier);
    assert_eq!(last.text, "hit one");
    assert_eq!(rest.next, None);
}

#[tokio::test]
async fn grep_pages_through_every_match_inside_one_item() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store, EngineId::Claude, "Warnings").await;
    store
        .upsert_item(said(
            &thread,
            "warning one\nfine\nwarning two\nwarning three\nwarning four\nwarning five",
        ))
        .await
        .unwrap();
    store
        .upsert_item(shell(&thread, "cargo build", "warning six\nwarning seven"))
        .await
        .unwrap();
    let mut query = grep("warning", true, 2);
    let mut found = Vec::new();
    let mut pages = 0;
    loop {
        let page = store
            .recall_grep(RecallScope::default(), query.clone())
            .await
            .unwrap();
        pages += 1;
        found.extend(
            page.matches
                .into_iter()
                .map(|found| (found.field, found.text)),
        );
        match page.next {
            Some(next) => query.cursor = Some(next),
            None => break,
        }
        assert!(pages < 10, "grep never finished: {found:?}");
    }
    let texts: Vec<&str> = found.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "warning six",
            "warning seven",
            "warning one",
            "warning two",
            "warning three",
            "warning four",
            "warning five"
        ]
    );
    assert_eq!(found[0].0, GrepField::Output);
    assert_eq!(found[2].0, GrepField::Text);
}

#[tokio::test]
async fn grep_keeps_context_on_both_sides_of_a_page_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store, EngineId::Claude, "Build").await;
    store
        .upsert_item(shell(
            &thread,
            "cargo build",
            "start\r\nhit 1\r\n\r\nhit 2\r\nend\r\n",
        ))
        .await
        .unwrap();
    let mut query = grep("hit", true, 1);
    query.context = 2;
    let first = store
        .recall_grep(RecallScope::default(), query.clone())
        .await
        .unwrap();
    assert_eq!(first.matches[0].before, ["start"]);
    assert_eq!(first.matches[0].after, ["", "hit 2"]);
    query.cursor = Some(first.next.unwrap());
    let second = store
        .recall_grep(RecallScope::default(), query)
        .await
        .unwrap();
    assert_eq!(second.matches[0].line, 4);
    assert_eq!(second.matches[0].before, ["hit 1", ""]);
    assert_eq!(second.matches[0].after, ["end"]);
}

#[tokio::test]
async fn grep_shows_a_match_late_in_a_long_line() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store, EngineId::Claude, "Minified").await;
    let line = format!("{}needle{}", "x".repeat(2_000), "y".repeat(2_000));
    store.upsert_item(said(&thread, &line)).await.unwrap();
    let page = store
        .recall_grep(RecallScope::default(), grep("needle", false, 5))
        .await
        .unwrap();
    let text = &page.matches[0].text;
    assert!(text.contains("needle"), "{text}");
    assert!(text.starts_with('…') && text.ends_with('…'), "{text}");
}

#[tokio::test]
async fn an_unindexed_term_still_searches_command_output_and_reports_invalid_queries() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let home = thread(&store, EngineId::Claude, "Build").await;
    let saved = store
        .upsert_item(shell(&home, "cargo build", "linker crashed"))
        .await
        .unwrap();
    let search = |query: &str, output| {
        store.recall_search(RecallScope::default(), query.into(), output, 2, None)
    };
    assert!(
        search("linker crashed", false)
            .await
            .unwrap()
            .hits
            .is_empty()
    );
    let page = search("linker crashed", true).await.unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].item_id, saved.id);
    assert!(page.next.is_none());
    let failure = search("linker cra\0shed", false)
        .await
        .expect_err("a missing first word must not hide an invalid search term");
    assert!(matches!(
        *failure.cause,
        forge_store::SearchFailure::Content(forge_store::ContentError::Storage(
            forge_store::StorageError::Sql { .. }
        ))
    ));
}

#[tokio::test]
async fn output_search_continues_past_its_first_page() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store, EngineId::Claude, "Builds").await;
    for build in 0..5 {
        store
            .upsert_item(shell(
                &thread,
                "cargo build",
                &format!("build {build}: linker crashed"),
            ))
            .await
            .unwrap();
    }
    let mut cursor = None;
    let mut seen = Vec::new();
    for _ in 0..10 {
        let page = store
            .recall_search(
                RecallScope::default(),
                "linker crashed".into(),
                true,
                2,
                cursor,
            )
            .await
            .unwrap();
        seen.extend(page.hits.into_iter().map(|hit| hit.item_id));
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none(), "search never finished");
    let distinct: std::collections::HashSet<_> = seen.iter().collect();
    assert_eq!(seen.len(), 5, "{seen:?}");
    assert_eq!(distinct.len(), 5, "{seen:?}");
}

#[tokio::test]
async fn search_filters_items_by_the_engine_that_wrote_them() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).unwrap();
    let thread = thread(&store, EngineId::Claude, "Switched").await;
    let run = store
        .begin_run(Run {
            config: None,
            id: RunId::new(),
            thread_id: thread.clone(),
            engine: EngineId::Claude,
            model: None,
            input_cutoff: 0,
            state: RunState::Running,
            usage: Usage::default(),
            session_id: None,
            seq: 0,
            started_at: now(),
            continuation: None,
            seat: artisan_api::Seat::Primary,
        })
        .await
        .unwrap();
    let mut reply = said(&thread, "the pelican migration is done");
    reply.run_id = Some(run.id);
    store.upsert_item(reply).await.unwrap();
    store
        .update_thread(
            &thread,
            UpdateThread {
                title: None,
                archived: None,
                config: Some(EngineConfig::new(EngineId::Codex)),
                read_seq: None,
            },
        )
        .await
        .unwrap();
    let on = |engine| RecallScope {
        engine: Some(engine),
        ..RecallScope::default()
    };
    let search =
        |engine| store.recall_search(on(engine), "pelican migration".into(), false, 10, None);
    assert_eq!(search(EngineId::Claude).await.unwrap().hits.len(), 1);
    assert_eq!(
        search(EngineId::Codex).await.unwrap().hits,
        <[forge_store::SearchHit; 0]>::default()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stored_edit_list_that_no_longer_reads_is_left_out_and_the_rebuild_reaches_later_items() {
    const NOTES: usize = 300;
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let notes = thread(&store, EngineId::Claude, "Notes").await;
    let paths: Vec<_> = (0..=forge_content::INLINE_COLLECTION_ENTRIES)
        .map(|number| format!("src/module_{number}.rs"))
        .collect();
    store
        .upsert_item(edited(&notes, &paths))
        .await
        .expect("save an edit long enough to be stored as a collection");
    let mut entries = Vec::with_capacity(NOTES);
    for number in 0..NOTES {
        entries.push(
            store
                .upsert_item(said(&notes, &ledger_entry(number)))
                .await
                .expect("save a ledger entry")
                .id,
        );
    }
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .expect("open the database beside the store");
    let damaged = raw
        .execute(include_str!("recall/unreadable_records.sql"), [])
        .expect("make the stored edit records unreadable without moving their bytes");
    assert!(damaged > 0, "the edit list is stored in chunks");
    raw.execute_batch(include_str!("recall/forget_index.sql"))
        .expect("make the next start rebuild the recall index");
    drop(raw);

    let store = Store::open(dir.path()).expect("Forge starts despite the unreadable edit list");

    assert_eq!(index_built(&store).await, forge_store::RecallIndex::Built);
    assert_eq!(
        found(&store, &ledger_entry(0)).await,
        vec![entries[0].clone()]
    );
    assert_eq!(
        found(&store, &ledger_entry(NOTES - 1)).await,
        vec![entries[NOTES - 1].clone()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn forge_starts_with_a_damaged_item_and_still_finds_the_rest() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let notes = thread(&store, EngineId::Claude, "Notes").await;
    store
        .upsert_item(said(&notes, "The scene bound stops at 512 items."))
        .await
        .expect("save the healthy note");
    let damaged = store
        .upsert_item(said(&notes, "This note loses its text."))
        .await
        .expect("save the note that gets damaged")
        .id;
    drop(store);
    let raw = rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .expect("open the database beside the store");
    let lost = serde_json::to_string(&artisan_api::ContentRef::from_text("words never stored"))
        .expect("encode a reference to missing content");
    raw.execute(
        include_str!("recall/damage_item.sql"),
        [damaged.as_str(), lost.as_str()],
    )
    .expect("point the note at content that is not stored");
    raw.execute_batch(include_str!("recall/forget_index.sql"))
        .expect("make the next start rebuild the recall index");
    drop(raw);

    let store = Store::open(dir.path()).expect("Forge starts despite the damaged item");
    assert_eq!(index_built(&store).await, forge_store::RecallIndex::Built);
    let found = store
        .recall_search(
            RecallScope::default(),
            "scene bound".into(),
            false,
            10,
            None,
        )
        .await
        .expect("search recall");
    assert_eq!(found.hits.len(), 1, "{found:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn search_counts_as_complete_when_the_other_forge_of_an_upgrade_finished_the_index() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let notes = thread(&store, EngineId::Claude, "Notes").await;
    store
        .upsert_item(said(&notes, "the kestrel hovers over the field"))
        .await
        .expect("save a note");
    drop(store);
    forget_recall_index(dir.path());
    let advances = Advances::allowing(0);

    let (store, _lock) = store_counting_advances(dir.path(), &advances, false)
        .expect("Forge starts and rebuilds the index in the background");
    advances.refused().await;
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .expect("open the database as the other Forge")
        .execute_batch(include_str!("recall/finish_index.sql"))
        .expect("the other Forge finishes the index");
    advances.lift();

    assert_eq!(
        index_built(&store).await,
        forge_store::RecallIndex::Built,
        "an index the other Forge finished doesn't leave search saying it may miss messages"
    );
}

const UNLIMITED: usize = usize::MAX;

struct Advances {
    budget: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    refused: std::sync::Arc<tokio::sync::Notify>,
}

impl Advances {
    fn allowing(budget: usize) -> Self {
        Self {
            budget: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(budget)),
            refused: std::sync::Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn lift(&self) {
        self.budget
            .store(UNLIMITED, std::sync::atomic::Ordering::SeqCst);
    }

    async fn refused(&self) {
        tokio::time::timeout(test_support::wait::LIVENESS, self.refused.notified())
            .await
            .expect("the recall index build is refused an advance in time");
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other statement is authorised as usual"
)]
fn store_counting_advances(
    dir: &std::path::Path,
    advances: &Advances,
    refuse_index_tables: bool,
) -> Result<(Store, forge_store::DataLock), forge_store::OpenStoreError> {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::atomic::Ordering;
    let budget = std::sync::Arc::clone(&advances.budget);
    let refused = std::sync::Arc::clone(&advances.refused);
    let connections = forge_store::Connections::new(move |path| {
        let mut conn = rusqlite::Connection::open(path)?;
        let budget = std::sync::Arc::clone(&budget);
        let refused = std::sync::Arc::clone(&refused);
        conn.authorizer(Some(move |context: AuthContext<'_>| match context.action {
            AuthAction::CreateTable {
                table_name: "item_text",
            } if refuse_index_tables => Authorization::Deny,
            AuthAction::Update {
                table_name: "recall_index",
                column_name: "building_after",
            } => {
                let spent = budget.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    (left != UNLIMITED).then(|| left.saturating_sub(1))
                });
                match spent {
                    Ok(0) => {
                        refused.notify_one();
                        Authorization::Deny
                    }
                    Ok(_) | Err(_) => Authorization::Allow,
                }
            }
            _ => Authorization::Allow,
        }))?;
        Ok(conn)
    });
    let lock = forge_store::DataLock::acquire(dir).expect("hold the data folder");
    let store = Store::open_restoring_in(
        &lock,
        forge_store::Environment {
            connections,
            recall: forge_store::Pacing::system().retrying(forge_store::RetryPace {
                first: std::time::Duration::ZERO,
                last: std::time::Duration::ZERO,
            }),
            ..forge_store::Environment::system()
        },
    )?;
    Ok((store, lock))
}

fn forget_recall_index(dir: &std::path::Path) {
    rusqlite::Connection::open(dir.join("forge.sqlite3"))
        .expect("open the database beside the store")
        .execute_batch(include_str!("recall/forget_index.sql"))
        .expect("make the next start rebuild the recall index");
}

fn ledger_entry(number: usize) -> String {
    format!("ledger entry {number:04} closes")
}

async fn found(store: &Store, text: &str) -> Vec<ItemId> {
    store
        .recall_search(RecallScope::default(), text.into(), false, 100, None)
        .await
        .expect("search recall")
        .hits
        .into_iter()
        .map(|hit| hit.item_id)
        .collect()
}

#[tokio::test]
async fn a_reused_message_id_only_finds_text_from_its_new_thread() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let first = thread(&store, EngineId::Claude, "First").await;
    let original = store.upsert_item(said(&first, "cobalt")).await.unwrap();
    assert_eq!(
        found(&store, "cobalt").await,
        std::slice::from_ref(&original.id)
    );

    let removed = store
        .remove_inactive_threads(now() + 60_000, std::collections::HashSet::new(), 8)
        .await
        .unwrap();
    assert_eq!(removed.len(), 1);
    let second = thread(&store, EngineId::Claude, "Second").await;
    let mut next = said(&second, "amber");
    next.id = original.id.clone();
    store.upsert_item(next).await.unwrap();
    assert!(found(&store, "cobalt").await.is_empty());
    assert_eq!(found(&store, "amber").await, [original.id]);
}

async fn index_built(store: &Store) -> forge_store::RecallIndex {
    let mut index = store.recall_index();
    *tokio::time::timeout(
        test_support::wait::LIVENESS,
        index.wait_for(|index| *index != forge_store::RecallIndex::Building),
    )
    .await
    .expect("the recall index build ends in time")
    .expect("the recall index build reports how it ended")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forge_that_cannot_prepare_its_search_index_refuses_to_start_instead_of_failing_every_message()
 {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let notes = thread(&store, EngineId::Claude, "Notes").await;
    store
        .upsert_item(said(&notes, "the heron count is due on Friday"))
        .await
        .expect("save a note");
    drop(store);
    forget_recall_index(dir.path());
    let advances = Advances::allowing(UNLIMITED);

    let refused = store_counting_advances(dir.path(), &advances, true)
        .map(drop)
        .expect_err("Forge must not serve with a search index it couldn't prepare");

    assert!(
        matches!(refused, forge_store::OpenStoreError::PrepareRecall { .. }),
        "{}",
        diagnostics::chain(&refused)
    );
    let (store, _lock) =
        store_counting_advances(dir.path(), &advances, false).expect("the next start prepares it");
    store
        .upsert_item(said(&notes, "the heron count moved to Monday"))
        .await
        .expect("messages save once the index is prepared");
    assert_eq!(index_built(&store).await, forge_store::RecallIndex::Built);
    assert_eq!(found(&store, "heron count").await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recall_index_batch_that_fails_is_retried_without_restarting_forge() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let notes = thread(&store, EngineId::Claude, "Notes").await;
    let note = store
        .upsert_item(said(&notes, "the osprey nest has two eggs"))
        .await
        .expect("save a note")
        .id;
    drop(store);
    forget_recall_index(dir.path());
    let advances = Advances::allowing(0);

    let (store, _lock) = store_counting_advances(dir.path(), &advances, false)
        .expect("Forge starts and rebuilds the index in the background");
    advances.refused().await;
    advances.lift();

    assert_eq!(index_built(&store).await, forge_store::RecallIndex::Built);
    assert_eq!(found(&store, "osprey nest").await, vec![note]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recall_build_resumed_after_a_restart_finds_every_message_once_despite_writes_and_removals_during_it()
 {
    use std::collections::HashSet;
    const ENTRIES: usize = 600;
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let kept = thread(&store, EngineId::Claude, "Kept").await;
    let removed = thread(&store, EngineId::Claude, "Removed").await;
    let mut entries = Vec::with_capacity(ENTRIES);
    for number in 0..ENTRIES {
        let owner = if number % 3 == 0 { &removed } else { &kept };
        let saved = store
            .upsert_item(said(owner, &ledger_entry(number)))
            .await
            .expect("save a ledger entry");
        entries.push(saved.id);
    }
    drop(store);
    forget_recall_index(dir.path());
    let advances = Advances::allowing(1);
    let (store, lock) = store_counting_advances(dir.path(), &advances, false)
        .expect("Forge starts and rebuilds the index in the background");
    advances.refused().await;
    assert_eq!(
        found(&store, &ledger_entry(0)).await.len(),
        1,
        "the first batch is indexed"
    );
    assert!(
        found(&store, &ledger_entry(ENTRIES - 1)).await.is_empty(),
        "the build stops after its first batch"
    );
    drop(store);
    drop(lock);

    let advances = Advances::allowing(0);
    let (store, _lock) = store_counting_advances(dir.path(), &advances, false)
        .expect("the next start resumes the build");
    let late = store
        .upsert_item(said(&kept, &ledger_entry(ENTRIES)))
        .await
        .expect("save an entry while the index builds")
        .id;
    let edited = ENTRIES - 2;
    let rewritten = store
        .upsert_item(NewItem {
            id: entries[edited].clone(),
            ..said(&kept, "ledger entry rewritten after the audit")
        })
        .await
        .expect("edit an entry the build hasn't reached")
        .id;
    let gone = store
        .remove_inactive_threads(now() + 60_000, HashSet::from([kept.clone()]), usize::MAX)
        .await
        .expect("remove a thread while the index builds");
    assert_eq!(gone.len(), 1);
    advances.lift();

    assert_eq!(index_built(&store).await, forge_store::RecallIndex::Built);
    for (number, entry) in entries.iter().enumerate() {
        let hits = found(&store, &ledger_entry(number)).await;
        let expected = if number % 3 == 0 || number == edited {
            Vec::new()
        } else {
            vec![entry.clone()]
        };
        assert_eq!(hits, expected, "entry {number}");
    }
    assert_eq!(found(&store, &ledger_entry(ENTRIES)).await, vec![late]);
    assert_eq!(
        found(&store, "rewritten after the audit").await,
        vec![rewritten]
    );
}

#[tokio::test]
async fn a_grep_cursor_before_the_first_row_is_refused_and_never_wraps() {
    let refused = "-9223372036854775808".parse::<forge_store::GrepCursor>();
    assert!(
        matches!(refused, Err(forge_store::GrepCursorError::Row { .. })),
        "{refused:?}"
    );

    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let home = thread(&store, EngineId::Claude, "Cursor").await;
    store
        .upsert_item(said(&home, "the needle is here"))
        .await
        .expect("store the message");
    let page = store
        .recall_grep(
            RecallScope::default(),
            GrepQuery {
                cursor: Some(forge_store::GrepCursor::Before { row: i64::MIN }),
                ..grep("needle", false, 5)
            },
        )
        .await
        .expect("grep before the first row");
    assert!(page.matches.is_empty(), "{page:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn message_search_says_older_items_may_be_missing_until_the_index_is_built() {
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let notes = thread(&store, EngineId::Claude, "Notes").await;
    store
        .upsert_item(said(&notes, "the kestrel hovered over the field"))
        .await
        .expect("save a note");
    drop(store);
    forget_recall_index(dir.path());
    let advances = Advances::allowing(0);
    let (store, _lock) = store_counting_advances(dir.path(), &advances, false)
        .expect("Forge starts and rebuilds the index in the background");
    advances.refused().await;
    let search = || {
        store.text_search(artisan_api::TextSearchQuery {
            query: "kestrel".into(),
            limit: None,
        })
    };

    let building = search().await.expect("search while the index builds");
    assert_eq!(building.coverage, artisan_api::SearchCoverage::Indexing);

    advances.lift();
    assert_eq!(index_built(&store).await, forge_store::RecallIndex::Built);
    let built = search().await.expect("search once the index is built");
    assert_eq!(built.coverage, artisan_api::SearchCoverage::Complete);
    assert_eq!(built.hits.len(), 1, "{built:?}");
}

fn edited(thread: &ThreadId, paths: &[String]) -> NewItem {
    item(
        thread,
        Status::Done,
        ItemKind::Tool {
            tool: ToolKind::Edit {
                changes: Collection::Inline(
                    paths
                        .iter()
                        .map(|path| FileChange {
                            path: path.clone(),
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
    )
}

#[tokio::test]
async fn file_touches_count_exact_paths_in_the_requested_project_newest_first() {
    let dir = tempfile::tempdir().expect("create the data folder");
    let store = Store::open_in(
        dir.path(),
        forge_store::Environment {
            clock: artisan_api::WallClock::new(|| 1_000),
            ..forge_store::Environment::system()
        },
    )
    .expect("open the store");
    let home = thread(&store, EngineId::Claude, "Editor").await;
    let other = thread(&store, EngineId::Codex, "Website").await;
    let project = store
        .thread(&home)
        .await
        .expect("read the thread")
        .expect("the thread exists")
        .project_id;
    let older = store
        .upsert_item(edited(&home, &["src/view.rs".into()]))
        .await
        .expect("save an older edit");
    let newer = store
        .upsert_item(edited(
            &home,
            &[
                "src/view.rs".into(),
                "other.rs".into(),
                "src/main.rs".into(),
            ],
        ))
        .await
        .expect("save a multi-file edit");
    store
        .upsert_item(edited(&home, &["SRC/skipped.rs".into()]))
        .await
        .expect("save a case-insensitive candidate");
    store
        .upsert_item(edited(&other, &["src/other.rs".into()]))
        .await
        .expect("save a newer edit in another project");

    let scope = RecallScope {
        project: Some(project),
        ..RecallScope::default()
    };
    let expected = [
        (&newer.id, "src/view.rs"),
        (&newer.id, "src/main.rs"),
        (&older.id, "src/view.rs"),
    ];
    for (query, limit) in [
        ("src", 1),
        ("sr", 2),
        ("src", 3),
        ("src", 4),
        ("src/view.rs", 2),
        ("src/view.rs", 4),
        ("src/main.rs", 1),
        ("missing.rs", 1),
    ] {
        let touches = store
            .recall_touching(scope.clone(), query.into(), limit)
            .await
            .expect("find matching file activity");
        assert_eq!(
            touches
                .iter()
                .map(|touch| (&touch.item_id, touch.path.as_str()))
                .collect::<Vec<_>>(),
            expected
                .into_iter()
                .filter(|(_, file)| file.contains(query))
                .take(limit as usize)
                .collect::<Vec<_>>(),
            "{query}, limit {limit}"
        );
    }
    let absent = RecallScope {
        project: Some(ProjectId::new()),
        ..RecallScope::default()
    };
    for query in ["src", "src/main.rs"] {
        let touches = store
            .recall_touching(absent.clone(), query.into(), 1)
            .await
            .expect("look up activity in an unknown project");
        assert!(touches.is_empty(), "{query}");
    }
}

#[tokio::test]
async fn saving_a_tool_call_as_its_output_grows_and_ends_indexes_its_text_once() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let index_writes = std::sync::Arc::new(AtomicU64::new(0));
    let connections = forge_store::Connections::new({
        let index_writes = std::sync::Arc::clone(&index_writes);
        move |path| {
            let mut conn = rusqlite::Connection::open(path)?;
            let index_writes = std::sync::Arc::clone(&index_writes);
            conn.update_hook(Some(move |_, _: &str, table: &str, _| {
                if table.starts_with("item_search") || table.starts_with("message_search") {
                    index_writes.fetch_add(1, Ordering::SeqCst);
                }
            }))?;
            Ok(conn)
        }
    });
    let store = Store::open_in(
        dir.path(),
        forge_store::Environment {
            connections,
            ..forge_store::Environment::system()
        },
    )
    .expect("open the store");
    index_built(&store).await;
    let home = thread(&store, EngineId::Claude, "Builds").await;
    let started = item(
        &home,
        Status::Running,
        ItemKind::Tool {
            tool: ToolKind::Shell {
                command: "cargo build --workspace".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
    );
    let id = started.id.clone();
    let saved_as = |status: Status, output: &str| {
        let mut saved = started.clone();
        saved.status = status;
        if let ItemKind::Tool {
            output: shown,
            exit_code,
            ..
        } = &mut saved.kind
        {
            *shown = Some(Output::from_text(output));
            *exit_code = status.is_terminal().then_some(0);
        }
        saved
    };
    store
        .upsert_item(started.clone())
        .await
        .expect("save the started call");
    let indexed_once = index_writes.load(Ordering::SeqCst);
    assert!(indexed_once > 0, "the started call is indexed");

    let mut output = String::new();
    for number in 0..4 {
        output = format!("{output}Compiling crate {number}\n");
        store
            .upsert_item(saved_as(Status::Running, &output))
            .await
            .expect("save the growing output");
    }
    output.push_str("Finished in 12 s");
    store
        .upsert_item(saved_as(Status::Done, &output))
        .await
        .expect("save the finished call");

    assert_eq!(index_writes.load(Ordering::SeqCst), indexed_once);
    let found =
        |query: &str| store.recall_search(RecallScope::default(), query.into(), true, 10, None);
    for query in ["cargo build", "Finished in 12"] {
        let hits = found(query).await.expect("search recall").hits;
        assert_eq!(hits.len(), 1, "{query}: {hits:?}");
        assert_eq!(hits[0].item_id, id);
    }
}

#[tokio::test]
async fn ranked_search_pages_return_every_hit_once_while_other_items_are_saved() {
    use std::collections::HashSet;
    let dir = tempfile::tempdir().expect("create the test's temporary directory");
    let store = Store::open(dir.path()).expect("open the store");
    let home = thread(&store, EngineId::Claude, "Herons").await;
    let mut matching = HashSet::new();
    for number in 0..12 {
        let text = if number % 3 == 0 {
            "a grey bird, one heron only"
        } else {
            "the grey heron waits"
        };
        let saved = store
            .upsert_item(said(&home, text))
            .await
            .expect("save a matching note");
        matching.insert(saved.id);
    }
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = store
            .recall_search(
                RecallScope::default(),
                "grey heron".into(),
                false,
                2,
                cursor,
            )
            .await
            .expect("search recall");
        seen.extend(page.hits.into_iter().map(|hit| hit.item_id));
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
        assert!(seen.len() <= matching.len(), "a page repeated: {seen:?}");
        store
            .upsert_item(said(&home, "an unrelated note about the weather"))
            .await
            .expect("save an item between two pages");
    }
    assert_eq!(seen.len(), matching.len(), "{seen:?}");
    assert_eq!(seen.into_iter().collect::<HashSet<_>>(), matching);
}
