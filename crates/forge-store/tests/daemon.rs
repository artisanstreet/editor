use artisan_api::{
    CreateProject, CreateThread, EngineConfig, EngineId, ItemId, ItemKind, Phase, ProjectId,
    Status, ThreadId, daemon::ENABLED,
};
use forge_store::{NewItem, Store};

async fn conversations(store: &Store) -> (ProjectId, ThreadId) {
    let project = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/app".into(),
            name: None,
        })
        .await
        .expect("register the project and both conversations");
    let ordinary = ThreadId::new();
    for id in [ordinary.clone(), project.id.conversation()] {
        store
            .create_thread(CreateThread {
                id,
                project_id: project.id.clone(),
                config: EngineConfig::new(EngineId::Claude),
                title: None,
                parent_thread_id: None,
                spawned_by: None,
            })
            .await
            .expect("register the project and both conversations");
    }
    (project.id, ordinary)
}

#[tokio::test]
async fn a_delivered_incident_stays_handled_after_the_project_is_removed() {
    use forge_store::daemon::IncidentTarget;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    let incident = ItemId::incident();
    let before = store.read_count();
    assert!(matches!(
        store.incident_target(&project, &incident).await.unwrap(),
        IncidentTarget::Ready(target) if target.id == project
    ));
    assert_eq!(store.read_count() - before, 1);
    store
        .daemon_post(
            project.conversation(),
            incident.clone(),
            "Build failed".into(),
        )
        .await
        .unwrap();
    store.remove_project(&project).await.unwrap();
    assert!(matches!(
        store.incident_target(&project, &incident).await.unwrap(),
        IncidentTarget::Handled
    ));
    for id in [project, ProjectId::new()] {
        assert!(matches!(
            store
                .incident_target(&id, &ItemId::incident())
                .await
                .unwrap(),
            IncidentTarget::Removed
        ));
    }
}

#[tokio::test]
async fn startup_distinguishes_missing_empty_and_active_conversations_in_project_order() {
    use forge_store::daemon::Conversation;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (active, _) = conversations(&store).await;
    let (removed, _) = conversations(&store).await;
    let missing = store
        .create_project(CreateProject {
            id: ProjectId::new(),
            path: "/work/second".into(),
            name: Some("Εργασία".into()),
        })
        .await
        .unwrap();
    let (empty, ordinary) = conversations(&store).await;
    let message = store
        .daemon_post(active.conversation(), ItemId::new(), "First reply".into())
        .await
        .unwrap();
    store
        .daemon_post(ordinary, ItemId::new(), "Separate thread".into())
        .await
        .unwrap();
    store.remove_project(&removed).await.unwrap();

    assert_eq!(
        store.daemon_conversations().await.unwrap(),
        [
            (
                active,
                Conversation::Existing {
                    last_message: Some(message.updated_at)
                }
            ),
            (missing.id, Conversation::Missing { name: missing.name }),
            (empty, Conversation::Existing { last_message: None }),
        ]
    );
}

#[tokio::test]
async fn a_short_observation_page_covers_unrelated_changes_but_leaves_later_replies_for_next_time()
{
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, other) = conversations(&store).await;
    let chat = project.conversation();
    let start = store.head();
    let mut expected = Vec::new();
    for index in 0..65 {
        let reply = store
            .daemon_post(chat.clone(), ItemId::new(), format!("Update {index}"))
            .await
            .unwrap();
        expected.push(reply.id);
    }
    store
        .daemon_post(other, ItemId::new(), "Unrelated".into())
        .await
        .unwrap();
    let through = store.head();
    let first = store.daemon_changes(start, through).await.unwrap();
    assert!(first.reached < through);
    let later = store
        .daemon_post(chat, ItemId::new(), "Later".into())
        .await
        .unwrap();
    let second = store.daemon_changes(first.reached, through).await.unwrap();
    assert_eq!(second.reached, through);
    let seen = first
        .items
        .into_iter()
        .chain(second.items)
        .map(|observation| observation.item.id)
        .collect::<Vec<_>>();
    assert_eq!(seen, expected);
    let next = store
        .daemon_changes(second.reached, store.head())
        .await
        .unwrap();
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].item.id, later.id);
}

#[tokio::test]
async fn observations_use_persisted_thread_keys_even_when_the_embedded_id_is_stale() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (first, _) = conversations(&store).await;
    let (second, _) = conversations(&store).await;
    let start = store.head();
    for project in [&first, &first, &second, &second] {
        store
            .daemon_post(project.conversation(), ItemId::new(), "Ready".into())
            .await
            .unwrap();
    }
    let mut page = store
        .daemon_changes(start, store.head())
        .await
        .unwrap()
        .items;
    page[2].item.thread_id = ProjectId::new().conversation();
    let mut stale = store.thread(&first.conversation()).await.unwrap().unwrap();
    stale.id = second.conversation();
    rusqlite::Connection::open(dir.path().join("forge.sqlite3"))
        .unwrap()
        .execute(
            include_str!("../src/sql/state/save_thread.sql"),
            rusqlite::params![
                first.conversation().as_str(),
                stale.seq,
                serde_json::to_string(&stale).unwrap()
            ],
        )
        .unwrap();
    let before = store.read_count();
    let single = store.observation_threads(&page[..2]).await.unwrap();
    assert_eq!(store.read_count() - before, 1);
    assert_eq!(single[&first.conversation()].project_id, first);
    let before = store.read_count();
    let threads = store.observation_threads(&page).await.unwrap();
    assert_eq!(
        store.read_count() - before,
        1,
        "one read for the whole page"
    );
    assert_eq!(threads.len(), 2);
    for project in [first, second] {
        assert_eq!(threads[&project.conversation()].project_id, project);
    }
}

#[tokio::test]
async fn replays_only_new_completed_replies_and_posts_a_reminder_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, ordinary) = conversations(&store).await;
    let chat = project.conversation();
    store
        .daemon_post(ordinary, ItemId::new(), "past result".into())
        .await
        .unwrap();
    let start = store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    assert_eq!(
        store.daemon_activation(None).await.unwrap().unwrap().since,
        start
    );
    let draft = store
        .upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: chat.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Running,
            kind: ItemKind::AssistantMessage {
                text: "draft".into(),
                phase: Phase::Final,
            },
        })
        .await
        .unwrap();
    assert!(store.has_active_threads(&project).await.unwrap());
    store
        .set_item_status(draft.id.clone(), Status::AwaitingUser)
        .await
        .unwrap();
    assert!(store.has_active_threads(&project).await.unwrap());
    assert!(!store.has_active_threads(&ProjectId::new()).await.unwrap());
    let id = ItemId::new();
    let reply = store
        .daemon_post(chat.clone(), id.clone(), "Time to check in.".into())
        .await
        .unwrap();
    assert_eq!(
        reply,
        store
            .daemon_post(chat.clone(), id, "Time to check in.".into())
            .await
            .unwrap()
    );
    let head = store.head();
    assert_eq!(
        store.daemon_changes(start, head).await.unwrap().items,
        [forge_store::daemon::Observation {
            input_cutoff: reply.position,
            item: reply.clone()
        }]
    );
    store
        .update_daemon(move |board| board.cursor = head)
        .await
        .unwrap();
    store
        .set_item_status(draft.id.clone(), Status::Done)
        .await
        .unwrap();
    let cursor = store.daemon_board().await.unwrap().cursor;
    let changes = store
        .daemon_changes(cursor, store.head())
        .await
        .unwrap()
        .items;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].item.id, draft.id);
    assert_eq!(
        store.daemon_recent(&chat, reply.position, 8).await.unwrap(),
        changes
    );
    assert!(!store.has_active_threads(&project).await.unwrap());
}

#[tokio::test]
async fn resuming_reads_delivered_updates_in_order_between_turns() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, other) = conversations(&store).await;
    let thread = project.conversation();
    let post = |text: String| store.daemon_post(thread.clone(), ItemId::new(), text);
    let prior = post("prior".into()).await.unwrap();
    let first = post(format!("{}worker finished", " ".repeat(40_000)))
        .await
        .unwrap();
    store
        .daemon_post(other, ItemId::new(), "another conversation".into())
        .await
        .unwrap();
    let second = post("next     task".into()).await.unwrap();
    let current = post("current".into()).await.unwrap();
    let resume = store
        .daemon_resume(&thread, prior.position, current.position)
        .await
        .unwrap();
    assert_eq!(
        resume.updates,
        [
            (first.id, "worker finished".into()),
            (second.id, "next task".into()),
        ]
    );
}

#[tokio::test]
async fn summaries_join_split_words_and_clip_only_after_skipping_whitespace() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    for (message, expected) in [
        (
            format!("{}updates\u{2003}from\n\n  東京", " ".repeat(32_765)),
            "updates from 東京".to_owned(),
        ),
        (
            format!("{}{}📬 finish", "\t".repeat(33_000), "y".repeat(698)),
            format!("{}…", "y".repeat(698)),
        ),
        (
            format!("{} a{}b", "x".repeat(698), " ".repeat(40_000)),
            format!("{} a…", "x".repeat(698)),
        ),
    ] {
        let reply = store
            .daemon_post(project.conversation(), ItemId::new(), message)
            .await
            .unwrap();
        let ItemKind::AssistantMessage {
            text: text @ artisan_api::TextContent::Stored(_),
            ..
        } = reply.kind
        else {
            panic!("expected a stored update");
        };
        assert_eq!(store.daemon_summary(&text).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn history_keeps_the_newest_excerpts_and_only_the_checkpoint_overlap() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    let thread = project.conversation();
    let save = |text: String| {
        store.upsert_item(NewItem {
            id: ItemId::new(),
            thread_id: thread.clone(),
            run_id: None,
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::AssistantMessage {
                text: text.into(),
                phase: Phase::Final,
            },
        })
    };
    for n in 0..6 {
        save(n.to_string()).await.unwrap();
    }
    let covered = store.head();
    let long = format!("{}🧩{}", "a".repeat(3999), "b".repeat(18_000));
    let first = save(long).await.unwrap();
    let recent = store
        .daemon_history(&thread, u64::MAX, 0, 24, Some(covered))
        .await
        .unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|line| line.text.as_str())
            .take(4)
            .collect::<Vec<_>>(),
        ["2", "3", "4", "5"]
    );
    assert_eq!(recent.len(), 5);
    assert_eq!(recent[4].id, first.id);
    assert_eq!(recent[4].text, "a".repeat(3999));
    assert!(recent[4].truncated);

    for n in 0..7 {
        save(n.to_string().repeat(4000)).await.unwrap();
    }
    let page = store
        .daemon_history(&thread, u64::MAX, covered, 24, None)
        .await
        .unwrap();
    assert_eq!(page.len(), 6);
    assert_eq!(page[0].text, "1".repeat(4000));
    assert_eq!(page[5].text, "6".repeat(4000));
    assert!(page.iter().all(|entry| !entry.truncated));
}

#[tokio::test]
async fn only_new_human_replies_advance_the_daemon_answer() {
    use artisan_api::{SendMessage, Steer};
    use forge_store::Acceptance;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    let send =
        |message, acceptance| store.send_message(project.conversation(), message, acceptance);
    let message = || SendMessage {
        id: ItemId::new(),
        text: "Continue".into(),
        images: Vec::new(),
        steer: Steer::Queue,
        config: None,
        draft: None,
    };
    let first = message();
    send(first.clone(), Acceptance::default()).await.unwrap();
    let (last, _, _) = send(message(), Acceptance::default()).await.unwrap();
    send(first, Acceptance::default()).await.unwrap();
    send(
        message(),
        Acceptance {
            from_agent: Some(ItemId::new()),
            ..Acceptance::default()
        },
    )
    .await
    .unwrap();
    let board = store.daemon_board().await.unwrap();
    assert_eq!(board.answered_through[&project], last.seq);
    assert_eq!(board.last_message[&project], last.updated_at);
}

#[tokio::test]
async fn identical_daemon_completions_are_recorded_until_the_activity_window_stops_changing() {
    use artisan_api::{Event, Run, RunId, RunOutcome, RunState, Seat, Usage, daemon::BOARD};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    let thread = project.conversation();
    for prior in 0..=64 {
        let mut run = store
            .upsert_run(Run {
                id: RunId::new(),
                thread_id: thread.clone(),
                engine: EngineId::Claude,
                config: None,
                model: None,
                state: RunState::Running,
                usage: Usage::default(),
                session_id: None,
                seq: 0,
                input_cutoff: 0,
                started_at: 50,
                continuation: None,
                seat: Seat::Primary,
            })
            .await
            .unwrap();
        run.state = RunState::Finished {
            outcome: RunOutcome::Done,
            error: None,
            ended_at: 100,
        };
        let before = store.head();
        store.upsert_run(run).await.unwrap();
        let changes = store.changes_since(before, 10).await.unwrap().unwrap();
        let board_emitted = changes
            .iter()
            .any(|change| matches!(&change.event, Event::Setting { key, .. } if key == BOARD));
        assert_eq!(board_emitted, prior < 64);
    }
    let board = store.daemon_board().await.unwrap();
    assert_eq!(board.activity.len(), 64);
    assert!(
        board
            .activity
            .iter()
            .all(|entry| entry.thread.as_ref() == Some(&thread))
    );
}

#[tokio::test]
async fn a_stale_activation_never_uses_the_next_profile() {
    use artisan_api::daemon::{InvalidProfile, PROFILE};
    use forge_store::daemon::ActivationError;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let old = store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    store
        .set_setting(ENABLED.into(), false.into())
        .await
        .unwrap();
    store
        .set_setting(PROFILE.into(), serde_json::json!({"name":""}))
        .await
        .unwrap();
    assert!(store.daemon_activation(None).await.unwrap().is_none());
    let current = store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    assert!(store.daemon_activation(Some(old)).await.unwrap().is_none());
    assert!(matches!(
        store.daemon_activation(Some(current)).await,
        Err(ActivationError::Profile { since, source: InvalidProfile::Name }) if since == current
    ));
    store
        .set_setting(PROFILE.into(), serde_json::json!({"name":"North"}))
        .await
        .unwrap();
    let active = store
        .daemon_activation(Some(current))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(active.profile.name, "North");
}

#[tokio::test]
async fn disabling_daemon_preserves_its_history_during_inactive_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, ordinary) = conversations(&store).await;
    let chat = project.conversation();
    store
        .set_setting(ENABLED.into(), true.into())
        .await
        .unwrap();
    store
        .daemon_post(chat.clone(), ItemId::new(), "saved".into())
        .await
        .unwrap();
    store
        .set_setting(ENABLED.into(), false.into())
        .await
        .unwrap();
    assert!(store.daemon_activation(None).await.unwrap().is_none());
    let removed = store
        .remove_inactive_threads(store.now() + 1_000, std::collections::HashSet::new(), 50)
        .await
        .unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].id, ordinary);
    assert!(store.thread(&chat).await.unwrap().is_some());
}

#[tokio::test]
async fn forgetting_a_source_rejects_a_late_checkpoint_and_removes_the_briefing_entry() {
    use artisan_api::daemon::board::{Entry, Source};
    use forge_store::memories::{MemoryKind, MemoryScope, NewMemory};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    let scope = MemoryScope::Project(project.clone());
    let memory = NewMemory::new(
        scope.clone(),
        "launch",
        MemoryKind::Project,
        "Launch",
        "Launch on Tuesday",
    )
    .unwrap();
    let name = memory.entry().name.clone();
    store.remember(memory).await.unwrap();
    let message = store
        .daemon_post(
            project.conversation(),
            ItemId::new(),
            "Launch on Tuesday".into(),
        )
        .await
        .unwrap();
    let source = Source {
        thread: message.thread_id,
        item: message.id,
        seq: message.seq,
    };
    let now = store.now();
    let entry = Entry {
        project: project.clone(),
        at: now,
        source: source.clone(),
        text: "Launch on Tuesday".into(),
    };
    store
        .update_daemon(move |board| board.update(entry, now))
        .await
        .unwrap();
    let checkpoint = forge_store::daemon::Checkpoint {
        source,
        text: "Launch on Tuesday".into(),
        written: now,
    };
    assert!(
        store
            .save_checkpoint(&project, checkpoint.clone())
            .await
            .unwrap()
    );
    assert!(store.forget(&scope, &name).await.unwrap());
    assert!(store.daemon_board().await.unwrap().home().is_empty());
    assert!(store.checkpoint(&project).await.unwrap().is_none());
    assert!(!store.save_checkpoint(&project, checkpoint).await.unwrap());
}

#[tokio::test]
async fn project_resets_keep_other_checkpoints_until_a_global_memory_changes() {
    use artisan_api::daemon::board::{Entry, Source};
    use forge_store::daemon::Checkpoint;
    use forge_store::memories::{MemoryKind, MemoryScope, NewMemory};

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (first, _) = conversations(&store).await;
    let (second, _) = conversations(&store).await;
    for project in [&first, &second] {
        let message = store
            .daemon_post(project.conversation(), ItemId::new(), "Ready".into())
            .await
            .unwrap();
        let source = Source {
            thread: message.thread_id,
            item: message.id,
            seq: message.seq,
        };
        let now = store.now();
        let entry = Entry {
            project: project.clone(),
            at: now,
            source: source.clone(),
            text: "Ready".into(),
        };
        store
            .update_daemon(move |board| board.update(entry, now))
            .await
            .unwrap();
        let checkpoint = Checkpoint {
            source,
            text: "Ready".into(),
            written: now,
        };
        assert!(store.save_checkpoint(project, checkpoint).await.unwrap());
    }

    store.clear_checkpoint(&first).await.unwrap();
    assert!(store.checkpoint(&first).await.unwrap().is_none());
    assert!(store.checkpoint(&second).await.unwrap().is_some());

    for body in ["Tabs", "Spaces"] {
        let memory = NewMemory::new(
            MemoryScope::Global,
            "style",
            MemoryKind::Feedback,
            "Indentation",
            body,
        )
        .unwrap();
        store.remember(memory).await.unwrap();
    }
    assert!(store.checkpoint(&second).await.unwrap().is_none());
}

#[tokio::test]
async fn a_disabled_cancelled_or_rescheduled_reminder_cannot_post_a_stale_message() {
    use artisan_api::daemon::{
        HOUR, PROFILE,
        board::{Condition, Watch},
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let (project, _) = conversations(&store).await;
    let id = ItemId::new();
    let delivered = ItemId(format!("reminder-{id}"));
    let now = store.now();
    let old = Watch {
        project,
        purpose: "Check the build".to_owned(),
        condition: Condition::Reminder { at: now - 1000 },
    };
    let scheduled = Watch {
        condition: Condition::Reminder { at: now + HOUR },
        ..old.clone()
    };
    let install = |watch: Watch| {
        let key = id.clone();
        store.update_daemon(move |board| {
            board.watches.insert(key, watch);
        })
    };
    install(old.clone()).await.unwrap();
    store.deliver_daemon_reminder(&id, &old).await.unwrap();
    assert!(store.item(&delivered).await.unwrap().is_none());
    store
        .set_setting(ENABLED.to_owned(), true.into())
        .await
        .unwrap();
    install(scheduled.clone()).await.unwrap();
    store.deliver_daemon_reminder(&id, &old).await.unwrap();
    store
        .deliver_daemon_reminder(&id, &scheduled)
        .await
        .unwrap();
    assert!(store.item(&delivered).await.unwrap().is_none());
    let key = id.clone();
    store
        .update_daemon(move |board| board.remove_watch(&key))
        .await
        .unwrap();
    store.deliver_daemon_reminder(&id, &old).await.unwrap();
    assert!(store.item(&delivered).await.unwrap().is_none());
    install(old.clone()).await.unwrap();
    let hour = now.div_euclid(HOUR) % 24;
    store
        .set_setting(
            PROFILE.to_owned(),
            serde_json::json!({"quiet":{"start_utc":hour,"end_utc":(hour+2)%24}}),
        )
        .await
        .unwrap();
    store.deliver_daemon_reminder(&id, &old).await.unwrap();
    assert!(store.item(&delivered).await.unwrap().is_none());
    assert!(
        store
            .daemon_board()
            .await
            .unwrap()
            .watches
            .contains_key(&id)
    );
    store
        .set_setting(PROFILE.to_owned(), serde_json::json!({}))
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        store.deliver_daemon_reminder(&id, &old),
        store.deliver_daemon_reminder(&id, &old)
    );
    first.unwrap();
    second.unwrap();
    assert!(
        !store
            .daemon_board()
            .await
            .unwrap()
            .watches
            .contains_key(&id)
    );
    assert_eq!(
        store.item(&delivered).await.unwrap().unwrap().thread_id,
        old.project.conversation()
    );
}
