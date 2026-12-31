use super::*;

fn tool(key: &str, title: Option<String>, tool: ToolKind) -> EngineEvent {
    EngineEvent::Item {
        key: key.to_owned(),
        parent: None,
        status: Status::Done,
        kind: ItemKind::Tool {
            tool,
            title,
            output: None,
            exit_code: None,
            approval: None,
        },
    }
}

fn long_command() -> String {
    "python3 -c 'import json; print(json.dumps({\"listing\": \"ø\"}))' && ".repeat(130)
}

fn long_url() -> String {
    format!("https://example.com/search?q={}", "å".repeat(3000))
}

fn many_addresses() -> Vec<String> {
    (0..300).map(|index| format!("worker-{index}")).collect()
}

fn long_thread_title() -> String {
    "Investigate ".repeat(200)
}

fn oversized_turn() -> Vec<EngineEvent> {
    vec![
        tool(
            "shell",
            Some(long_command()),
            ToolKind::Shell {
                command: long_command().into(),
                cwd: None,
                background: false,
                watch: false,
            },
        ),
        tool("fetch", None, ToolKind::WebFetch { url: long_url() }),
        tool(
            "wait",
            None,
            ToolKind::Agents {
                action: artisan_api::AgentAction::Wait,
                addresses: many_addresses(),
                targets: Vec::new(),
            },
        ),
    ]
}

async fn play(items: Vec<EngineEvent>, title: String) -> (Fixture, artisan_api::Run, usize) {
    let count = items.len();
    let turn = Mutex::new(Some((items, title)));
    let fixture = fixture(Arc::new(move |_, io| {
        let (items, title) = turn
            .lock()
            .unwrap()
            .take()
            .expect("one turn per oversized batch");
        Box::pin(async move {
            for item in items {
                io.emit(item).await;
            }
            io.emit(EngineEvent::Title { title }).await;
            io.emit(reply("answer", "Done.")).await;
            Outcome::done()
        })
    }))
    .await;
    fixture.send("go").await;
    let run = fixture.settled_runs().await.remove(0);
    (fixture, run, count)
}

#[tokio::test]
async fn an_engine_that_names_items_and_threads_past_the_store_limits_still_finishes_its_turn() {
    let (fixture, run, _) = play(oversized_turn(), long_thread_title()).await;

    assert_eq!(run.status(), RunStatus::Done, "{:?}", run.error());
    assert_eq!(fixture.by_native("answer").await.preview(), Some("Done."));

    let ItemKind::Tool {
        title: Some(title),
        tool: ToolKind::Shell { command: kept, .. },
        ..
    } = fixture.by_native("shell").await.kind
    else {
        panic!("the shell row is stored as a shell tool");
    };
    assert!(
        title.len() <= forge_store::MAX_FIELD_BYTES,
        "{}",
        title.len()
    );
    assert!(title.ends_with('…'), "a shortened title says so: {title}");
    assert!(long_command().starts_with(title.trim_end_matches('…')));
    assert_eq!(
        kept.full(),
        Some(&long_command().into()),
        "the row keeps the whole command"
    );

    let ItemKind::Tool {
        tool: ToolKind::WebFetch { url: shown },
        ..
    } = fixture.by_native("fetch").await.kind
    else {
        panic!("the fetch row is stored as a fetch");
    };
    assert!(
        shown.len() <= forge_store::MAX_FIELD_BYTES,
        "{}",
        shown.len()
    );
    assert!(long_url().starts_with(shown.trim_end_matches('…')));

    let ItemKind::Tool {
        tool: ToolKind::Agents {
            addresses: shown, ..
        },
        ..
    } = fixture.by_native("wait").await.kind
    else {
        panic!("the wait row is stored as an agents tool");
    };
    assert_eq!(
        shown[..],
        many_addresses()[..forge_store::MAX_FIELD_ENTRIES]
    );

    let thread = fixture
        .hub
        .store()
        .thread(&fixture.thread_id)
        .await
        .unwrap()
        .unwrap();
    let title = thread.title.unwrap();
    assert!(
        title.len() <= forge_store::MAX_TITLE_BYTES,
        "{}",
        title.len()
    );
    assert!(
        long_thread_title()
            .trim()
            .starts_with(title.trim_end_matches('…'))
    );
    fixture.hub.shutdown();
}

fn stuffed() -> String {
    "aø€".repeat(2000)
}

fn stuffed_list() -> Vec<String> {
    (0..600).map(|_| stuffed()).collect()
}

fn approval() -> artisan_api::Approval {
    artisan_api::Approval {
        request: ApprovalRequest::Command {
            command: stuffed().into(),
            cwd: Some(stuffed()),
        },
        reason: Some(stuffed().into()),
        options: vec![Decision::AllowOnce; 600],
        decision: None,
    }
}

fn every_tool() -> Vec<ToolKind> {
    vec![
        ToolKind::AgentMessage {
            recipient: stuffed(),
            target: None,
            summary: Some(stuffed()),
            text: stuffed().into(),
            direction: artisan_api::MessageDirection::Sent,
        },
        ToolKind::Agents {
            action: artisan_api::AgentAction::Stop,
            addresses: stuffed_list(),
            targets: Vec::new(),
        },
        ToolKind::Shell {
            command: stuffed().into(),
            cwd: Some(stuffed()),
            background: true,
            watch: false,
        },
        ToolKind::Read {
            path: stuffed(),
            range: Some((1, 2)),
        },
        ToolKind::Edit {
            changes: (0..600)
                .map(|_| artisan_api::FileChange {
                    path: stuffed(),
                    op: artisan_api::FileOp::Move { from: stuffed() },
                    diff: Some(stuffed().into()),
                })
                .collect::<Vec<_>>()
                .into(),
        },
        ToolKind::Search {
            pattern: stuffed(),
            path: Some(stuffed()),
            mode: artisan_api::SearchMode::Grep,
        },
        ToolKind::WebFetch { url: stuffed() },
        ToolKind::WebSearch { query: stuffed() },
        ToolKind::Mcp {
            server: stuffed(),
            tool: stuffed(),
            input: Some(stuffed().into()),
        },
        ToolKind::ViewImage { path: stuffed() },
        ToolKind::Workflow {
            name: Some(stuffed()),
            input: Some(stuffed().into()),
            progress: None,
        },
        ToolKind::Other {
            name: stuffed(),
            input: Some(stuffed().into()),
        },
    ]
}

fn every_kind() -> Vec<ItemKind> {
    let mut kinds: Vec<ItemKind> = every_tool()
        .into_iter()
        .map(|tool| ItemKind::Tool {
            tool,
            title: Some(stuffed()),
            output: Some(artisan_api::Output::from_text(&stuffed())),
            exit_code: Some(0),
            approval: Some(approval()),
        })
        .collect();
    let model = || artisan_api::NamedModel {
        engine: EngineId::Codex,
        name: stuffed(),
    };
    kinds.extend([
        ItemKind::UserMessage {
            text: stuffed().into(),
            images: Vec::new(),
            steer: true,
            from_agent: None,
            sender: Some(artisan_api::Sender {
                thread: ThreadId::new(),
                engine: EngineId::Codex,
                title: Some(stuffed()),
                machine: None,
            }),
        },
        ItemKind::Agent {
            name: Some(stuffed()),
            description: stuffed().into(),
            prompt: Some(stuffed().into()),
            agent_id: Some(stuffed()),
            context_used: Some(1),
            model: Some(stuffed()),
            background: true,
            result: Some(stuffed().into()),
            label: Some(stuffed()),
            engine: None,
            thread: None,
            machine: None,
        },
        ItemKind::Question {
            blocking: false,
            questions: vec![artisan_api::Question {
                id: stuffed(),
                header: Some(stuffed()),
                text: stuffed().into(),
                multi_select: true,
                options: (0..600)
                    .map(|index| artisan_api::QuestionOption {
                        id: format!("{index}{}", stuffed()),
                        label: stuffed(),
                        description: Some(stuffed().into()),
                    })
                    .collect::<Vec<_>>()
                    .into(),
            }]
            .into(),
            answers: None,
            answer_text: None,
        },
        ItemKind::Plan {
            steps: (0..600)
                .map(|_| artisan_api::PlanStep {
                    text: stuffed().into(),
                    status: artisan_api::StepStatus::Pending,
                })
                .collect::<Vec<_>>()
                .into(),
            proposal: Some(stuffed().into()),
            approval: Some(approval()),
        },
        ItemKind::Compaction {
            summary: Some(stuffed().into()),
            tokens_before: Some(2),
            tokens_after: Some(1),
            switch: Some(artisan_api::ModelSwitch {
                from: model(),
                to: model(),
            }),
        },
        ItemKind::Notice {
            kind: artisan_api::NoticeKind::Goal { state: stuffed() },
            text: stuffed().into(),
        },
        ItemKind::Notice {
            kind: artisan_api::NoticeKind::Reroute {
                model: stuffed(),
                from: Some(stuffed()),
                reason: Some(stuffed()),
            },
            text: stuffed().into(),
        },
    ]);
    kinds
}

fn every_kind_turn() -> Vec<EngineEvent> {
    every_kind()
        .into_iter()
        .enumerate()
        .map(|(index, kind)| EngineEvent::Item {
            key: format!("item-{index}"),
            parent: None,
            status: Status::Done,
            kind,
        })
        .collect()
}

#[tokio::test]
async fn every_field_an_engine_can_fill_fits_the_store_however_long_it_is() {
    let (fixture, run, count) = play(every_kind_turn(), stuffed()).await;

    assert_eq!(run.status(), RunStatus::Done, "{:?}", run.error());
    for index in 0..count {
        fixture.by_native(&format!("item-{index}")).await;
    }
    fixture.hub.shutdown();
}
