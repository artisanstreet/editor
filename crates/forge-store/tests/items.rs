use artisan_api::AGENT_NAMES;
use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
    Status, ThreadId,
};
use forge_store::{NewItem, PendingRequest, RequestKind, Store, WAITING_ITEMS};
use std::collections::HashSet;

#[tokio::test]
async fn the_items_waiting_on_the_user_stop_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .unwrap();
    let thread = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: project.id,
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id;
    for index in 0..WAITING_ITEMS + 5 {
        store
            .upsert_item(NewItem {
                id: ItemId::from(format!("waiting-{index}").as_str()),
                thread_id: thread.clone(),
                run_id: None,
                parent_id: None,
                native_id: None,
                status: Status::AwaitingUser,
                kind: ItemKind::AssistantMessage {
                    text: "Allow?".into(),
                    phase: Phase::Final,
                },
            })
            .await
            .unwrap();
    }
    let waiting = store.items_awaiting_user().await.unwrap();
    assert_eq!(waiting.len(), WAITING_ITEMS);
    assert_eq!(
        waiting[0].id.as_str(),
        "waiting-0",
        "the oldest wait comes first"
    );
    let before = store.read_count();
    let requests = store.pending_requests().await.unwrap();
    assert_eq!(
        store.read_count() - before,
        1,
        "one read for the whole queue"
    );
    assert!(
        requests
            .iter()
            .map(|request| &request.id)
            .eq(waiting.iter().map(|item| &item.id)),
        "the requests must cover the same page in the same order as the pending items"
    );
}

#[tokio::test]
async fn a_legacy_question_without_a_thread_still_appears_in_pending_requests() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let question = serde_json::json!({
        "id": "legacy", "thread_id": "t", "position": 1, "seq": 1,
        "status": "awaiting_user", "created_at": 1, "updated_at": 1,
        "kind": {"type": "question", "blocking": true, "questions": []}
    });
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .execute(
            include_str!("schema/insert_legacy_item.sql"),
            rusqlite::params!["legacy", 1, "awaiting_user", question.to_string()],
        )
        .unwrap();

    assert_eq!(
        store.pending_requests().await.unwrap(),
        [PendingRequest {
            id: ItemId::from("legacy"),
            thread_title: None,
            kind: RequestKind::Question,
        }]
    );
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn thread_in(store: &Store) -> ThreadId {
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
            config: EngineConfig::new(EngineId::Claude),
            title: None,
            parent_thread_id: None,
            spawned_by: None,
        })
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn a_new_notice_belongs_only_on_an_existing_root_thread() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let root = thread_in(&store).await;
    let parent = store.thread(&root).await.unwrap().unwrap();
    let child = store
        .create_thread(CreateThread {
            id: ThreadId::new(),
            project_id: parent.project_id,
            config: parent.config,
            title: None,
            parent_thread_id: Some(root.clone()),
            spawned_by: None,
        })
        .await
        .unwrap();
    let notice = ItemId::from("warning");
    let before = store.read_count();
    assert!(store.needs_root_notice(&root, &notice).await.unwrap());
    assert_eq!(store.read_count() - before, 1);
    assert!(!store.needs_root_notice(&child.id, &notice).await.unwrap());
    assert!(
        !store
            .needs_root_notice(&ThreadId::new(), &notice)
            .await
            .unwrap()
    );
    put_running(&store, &root, "warning", None, running_shell(false)).await;
    assert!(!store.needs_root_notice(&root, &notice).await.unwrap());
}

#[tokio::test]
async fn an_item_is_visible_only_in_its_owning_project() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let project = store.thread(&thread).await.unwrap().unwrap().project_id;
    put_running(&store, &thread, "build", None, running_shell(false)).await;
    let id = ItemId::from("build");
    let expected = store.item(&id).await.unwrap().unwrap();
    let before = store.read_count();
    assert_eq!(
        store.item_in_project(&id, &project).await.unwrap(),
        Some(expected)
    );
    assert_eq!(store.read_count() - before, 1);
    assert!(
        store
            .item_in_project(&id, &ProjectId::new())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .item_in_project(&ItemId::new(), &project)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn handoff_loads_nested_options_once_and_leaves_the_result_inline() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let options = (0..100)
        .map(|i| artisan_api::QuestionOption {
            id: format!("option-{i}"),
            label: format!("Choice {i}"),
            description: None,
        })
        .collect::<Vec<_>>();
    let kind = ItemKind::Question {
        blocking: false,
        questions: vec![artisan_api::Question {
            id: "q".into(),
            header: None,
            text: "Choose".into(),
            multi_select: false,
            options: options.into(),
        }]
        .into(),
        answers: None,
        answer_text: None,
    };
    let saved = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread,
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: kind.clone(),
        })
        .await
        .unwrap();
    let before = store.read_count();
    let loaded = store.resolve_item_collections(saved).await.unwrap();
    assert_eq!(loaded.kind, kind);
    let again = store.resolve_item_collections(loaded).await.unwrap();
    assert_eq!(again.kind, kind);
    assert_eq!(store.read_count() - before, 1);
}

#[tokio::test]
async fn a_new_engine_key_replaces_the_previous_lookup_without_replaying_the_item() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let mut message = NewItem {
        id: ItemId::new(),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: Some("first".into()),
        status: Status::Running,
        kind: ItemKind::AssistantMessage {
            text: "Working".into(),
            phase: Phase::Commentary,
        },
    };
    let initial = store.upsert_item(message.clone()).await.unwrap();
    let head = store.head();
    for key in [Some("first"), Some("second"), None] {
        message.native_id = key.map(str::to_owned);
        assert_eq!(store.upsert_item(message.clone()).await.unwrap(), initial);
    }
    assert_eq!(store.head(), head);
    assert_eq!(
        store.item_by_native(&thread, None, "first").await.unwrap(),
        None
    );
    assert_eq!(
        store.item_by_native(&thread, None, "second").await.unwrap(),
        Some(initial)
    );
}

#[tokio::test]
async fn an_agent_page_requires_the_owner_in_the_requested_thread() {
    use artisan_api::{ItemsQuery, RowsView};
    use forge_store::AgentPage;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let other = thread_in(&store).await;
    let owner = store
        .upsert_item(agent(&thread, "review", Status::Running, None))
        .await
        .unwrap()
        .id;
    put_running(
        &store,
        &thread,
        "shell",
        Some("review"),
        running_shell(false),
    )
    .await;
    let query = ItemsQuery {
        before: None,
        after: None,
        limit: Some(10),
    };
    let before = store.read_count();
    let page = store
        .agent_page(&thread, &owner, query.clone(), None)
        .await
        .unwrap();
    assert_eq!(store.read_count() - before, 1);
    assert!(
        matches!(page, AgentPage::Items(page) if page.items.len() == 1 && page.items[0].id.as_str() == "shell")
    );

    let rows = Some(RowsView::Items);
    let read = async |thread: &ThreadId, id: &ItemId| {
        store
            .agent_page(thread, id, query.clone(), rows)
            .await
            .unwrap()
    };
    assert!(matches!(read(&thread, &owner).await, AgentPage::Rows(page) if page.rows.len() == 1));
    assert!(matches!(read(&other, &owner).await, AgentPage::NotInThread));
    assert!(matches!(
        read(&thread, &ItemId::from("shell")).await,
        AgentPage::NotInThread
    ));
    assert!(matches!(
        read(&thread, &ItemId::from("absent")).await,
        AgentPage::Missing
    ));
}

#[tokio::test]
async fn multiple_agent_addresses_keep_order_and_resolve_the_latest_in_this_thread() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let other = thread_in(&store).await;
    for (owner, key, address) in [
        (&thread, "old", "review"),
        (&thread, "check", "test"),
        (&thread, "new", "review"),
        (&other, "foreign", "review"),
    ] {
        let mut task = agent(owner, key, Status::Done, None);
        let ItemKind::Agent { agent_id, .. } = &mut task.kind else {
            panic!("expected an agent task");
        };
        *agent_id = Some(address.into());
        store.upsert_item(task).await.unwrap();
    }
    let before = store.read_count();
    assert!(store.agent_targets(&thread, &[]).await.unwrap().is_empty());
    let requested = ["test", "missing", "review", "test"].map(String::from);
    let targets = store.agent_targets(&thread, &requested).await.unwrap();
    assert_eq!(targets, ["check", "new", "check"].map(ItemId::from));
    assert_eq!(store.read_count() - before, 1);
}

fn agent(thread: &ThreadId, id: &str, status: Status, label: Option<String>) -> NewItem {
    NewItem {
        id: ItemId::from(id),
        thread_id: thread.clone(),
        run_id: None,
        parent_id: None,
        native_id: None,
        status,
        kind: ItemKind::Agent {
            name: None,
            description: "Review the diff".into(),
            prompt: None,
            agent_id: None,
            context_used: None,
            model: None,
            background: true,
            result: None,
            label,
            engine: Some(EngineId::Claude),
            thread: None,
            machine: None,
        },
    }
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn spawn_named(store: &Store, thread: &ThreadId, id: &str) -> String {
    store
        .upsert_item(agent(thread, id, Status::Running, None))
        .await
        .unwrap()
        .agent_label()
        .unwrap()
}

#[expect(
    clippy::unwrap_used,
    reason = "test helper; a failure fails the calling test"
)]
async fn live_names(store: &Store, ids: &[String]) -> Vec<String> {
    let mut names = Vec::new();
    for id in ids {
        let item = store
            .item(&ItemId::from(id.as_str()))
            .await
            .unwrap()
            .unwrap();
        if !item.status.is_terminal() {
            names.push(item.agent_label().unwrap().to_lowercase());
        }
    }
    names
}

#[tokio::test]
async fn agents_started_after_others_finished_get_plain_names() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    for round in 0..2 {
        for index in 0..AGENT_NAMES.len() {
            let id = format!("round-{round}-agent-{index}");
            let name = spawn_named(&store, &thread, &id).await;
            assert!(
                AGENT_NAMES.contains(&name.as_str()),
                "agent {index} of round {round} is named {name}"
            );
            store
                .upsert_item(agent(&thread, &id, Status::Done, Some(name)))
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn a_finished_agent_woken_while_another_holds_its_name_is_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let first = spawn_named(&store, &thread, "first").await;
    store
        .upsert_item(agent(&thread, "first", Status::Done, Some(first.clone())))
        .await
        .unwrap();
    let mut ids = vec!["first".to_owned()];
    for index in 0..AGENT_NAMES.len() {
        let id = format!("next-{index}");
        spawn_named(&store, &thread, &id).await;
        ids.push(id);
    }
    let woken = store
        .upsert_item(agent(
            &thread,
            "first",
            Status::Running,
            Some(first.clone()),
        ))
        .await
        .unwrap()
        .agent_label()
        .unwrap();
    assert_ne!(woken, first, "two live agents are both called {first}");
    let names = live_names(&store, &ids).await;
    let unique: HashSet<&String> = names.iter().collect();
    assert_eq!(
        unique.len(),
        names.len(),
        "live agents share a name: {names:?}"
    );
    let still = store
        .upsert_item(agent(&thread, "first", Status::AwaitingUser, None))
        .await
        .unwrap()
        .agent_label();
    assert_eq!(still, Some(woken), "a live agent keeps its name");
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_started_at_once_never_share_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let ids: Vec<String> = (0..AGENT_NAMES.len() + 20)
        .map(|index| format!("agent-{index}"))
        .collect();
    let mut spawns = tokio::task::JoinSet::new();
    for id in ids.clone() {
        let store = store.clone();
        let thread = thread.clone();
        spawns.spawn(async move { spawn_named(&store, &thread, &id).await });
    }
    while let Some(spawned) = spawns.join_next().await {
        spawned.unwrap();
    }
    let names = live_names(&store, &ids).await;
    let unique: HashSet<&String> = names.iter().collect();
    assert_eq!(names.len(), ids.len());
    assert_eq!(
        unique.len(),
        names.len(),
        "live agents share a name: {names:?}"
    );
}

#[tokio::test]
async fn only_running_foreground_tools_and_agents_hold_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let shell = |background| ItemKind::Tool {
        tool: artisan_api::ToolKind::Shell {
            command: "cargo test".into(),
            cwd: None,
            background,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    let agent = |background| ItemKind::Agent {
        name: None,
        description: "Review the parser".into(),
        prompt: None,
        agent_id: None,
        context_used: None,
        model: None,
        background,
        result: None,
        label: None,
        engine: None,
        thread: None,
        machine: None,
    };
    let workflow = ItemKind::Tool {
        tool: artisan_api::ToolKind::Workflow {
            name: Some("review-changes".into()),
            input: None,
            progress: None,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    };
    for (id, parent, status, kind) in [
        ("command", None, Status::Running, shell(false)),
        ("watcher", None, Status::Running, shell(true)),
        ("finished", None, Status::Done, shell(false)),
        ("inside-agent", Some("agent"), Status::Running, shell(false)),
        ("agent", None, Status::Running, agent(false)),
        ("background-agent", None, Status::Running, agent(true)),
        ("workflow", None, Status::Running, workflow),
    ] {
        store
            .upsert_item(NewItem {
                id: ItemId::from(id),
                thread_id: thread.clone(),
                run_id: None,
                parent_id: parent.map(ItemId::from),
                native_id: None,
                status,
                kind,
            })
            .await
            .unwrap();
    }
    let mut holders: Vec<String> = store
        .items_holding_the_turn()
        .await
        .unwrap()
        .into_iter()
        .map(|item| item.id.0)
        .collect();
    holders.sort();
    assert_eq!(holders, ["agent", "command"]);
}

fn running_shell(background: bool) -> ItemKind {
    ItemKind::Tool {
        tool: artisan_api::ToolKind::Shell {
            command: "cargo test".into(),
            cwd: None,
            background,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    }
}

async fn put_running(
    store: &Store,
    thread: &ThreadId,
    id: &str,
    parent: Option<&str>,
    kind: ItemKind,
) {
    store
        .upsert_item(NewItem {
            id: ItemId::from(id),
            thread_id: thread.clone(),
            run_id: None,
            parent_id: parent.map(ItemId::from),
            native_id: None,
            status: Status::Running,
            kind,
        })
        .await
        .expect("the running item is stored");
}

#[tokio::test]
async fn focusing_a_thread_switches_its_running_command_from_summary_to_full_item() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let shown = thread_in(&store).await;
    let other = thread_in(&store).await;
    let start = store.head();
    put_running(&store, &shown, "build", None, running_shell(false)).await;
    put_running(&store, &other, "test", None, running_shell(false)).await;

    let (seed, backlog) = store
        .stream_replay(start, 10, true, Some(shown))
        .await
        .unwrap();
    assert_eq!(
        seed.turn_holders,
        [artisan_api::PendingItem {
            id: ItemId::from("test"),
            thread_id: other
        }]
    );
    let changes = backlog.unwrap();
    assert!(
        matches!(&changes[0].event, artisan_api::Event::Item { item } if item.id.as_str() == "build" && item.holds_the_turn())
    );
    assert!(
        matches!(&changes[1].event, artisan_api::Event::ItemState { id, holds_the_turn: Some(true), .. } if id.as_str() == "test")
    );

    let (sidebar, _) = store
        .stream_replay(store.head(), 10, true, None)
        .await
        .unwrap();
    assert_eq!(sidebar.turn_holders.len(), 2);
}

#[tokio::test]
async fn resuming_and_reloading_a_workspace_include_waits_and_foreground_work() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    let since = store.head();
    put_running(&store, &thread, "foreground", None, running_shell(false)).await;
    put_running(&store, &thread, "background", None, running_shell(true)).await;
    let waiting = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::AwaitingUser,
            kind: ItemKind::AssistantMessage {
                text: "Allow?".into(),
                phase: Phase::Final,
            },
        })
        .await
        .unwrap();
    let head = store.head();
    for (query, expected) in [
        (forge_store::WorkspaceQuery::Resume(since), Some(since)),
        (forge_store::WorkspaceQuery::Resume(head + 1), None),
        (forge_store::WorkspaceQuery::Full, None),
        (forge_store::WorkspaceQuery::Compact, None),
    ] {
        let before = store.read_count();
        let workspace = store.workspace(query).await.unwrap();
        assert_eq!(store.read_count() - before, 1);
        assert_eq!(workspace.resumed_from, expected);
        assert_eq!(workspace.snapshot.head, head);
        assert_eq!(workspace.snapshot.threads.is_empty(), expected.is_some());
        assert_eq!(
            workspace.waiting,
            [artisan_api::PendingItem {
                id: waiting.id.clone(),
                thread_id: thread.clone()
            }]
        );
        assert_eq!(
            workspace.turn_holders,
            [artisan_api::PendingItem {
                id: ItemId::from("foreground"),
                thread_id: thread.clone()
            }]
        );
    }
}

#[tokio::test]
async fn a_foreground_command_holds_the_turn_behind_any_number_of_running_children() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    for index in 0..=WAITING_ITEMS {
        put_running(
            &store,
            &thread,
            &format!("child-{index}"),
            Some("agent"),
            running_shell(false),
        )
        .await;
    }
    put_running(&store, &thread, "command", None, running_shell(false)).await;
    let holders: Vec<String> = store
        .items_holding_the_turn()
        .await
        .unwrap()
        .into_iter()
        .map(|item| item.id.0)
        .collect();
    assert_eq!(holders, ["command"]);
}

#[tokio::test]
async fn a_summarised_catch_up_says_which_running_items_hold_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let thread = thread_in(&store).await;
    put_running(&store, &thread, "command", None, running_shell(false)).await;
    put_running(&store, &thread, "watcher", None, running_shell(true)).await;
    let before = store.read_count();
    let (seed, backlog) = store.stream_replay(0, 100, true, None).await.unwrap();
    assert_eq!(store.read_count() - before, 1);
    assert_eq!(
        seed.turn_holders,
        [artisan_api::PendingItem {
            id: ItemId::from("command"),
            thread_id: thread,
        }]
    );
    let backlog = backlog.expect("the changes fit one page");
    let caught_up = store
        .changes_between_scoped(0, store.head(), true, None)
        .await
        .unwrap();
    assert_eq!(caught_up.changes, backlog);
    let states: Vec<(String, Option<bool>)> = backlog
        .into_iter()
        .filter_map(|envelope| {
            if let artisan_api::Event::ItemState {
                id, holds_the_turn, ..
            } = envelope.event
            {
                Some((id.0, holds_the_turn))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        states,
        [
            ("command".to_owned(), Some(true)),
            ("watcher".to_owned(), Some(false))
        ]
    );
}
