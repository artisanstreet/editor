use super::{Item, ItemKind, Row, TextSection, ThreadView, expanded, fold, mark_unread};
use artisan_api::{
    ContentId, ContentRef, Continuation, EngineId, ErrorKind, ImageSource, ItemId, Run, RunId,
    RunOutcome, RunState, RunStatus, Sender, Status, TextContent, ThreadId, ToolKind, WorkSpan,
};

fn agent(name: &str, description: TextContent, prompt: Option<TextContent>) -> Item {
    Item {
        id: ItemId("native-agent".into()),
        thread_id: ThreadId("thread".into()),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: Status::Running,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::Agent {
            name: Some(name.into()),
            description,
            prompt,
            agent_id: None,
            context_used: None,
            model: None,
            background: false,
            result: None,
            label: None,
            engine: None,
            thread: None,
            machine: None,
        },
    }
}

#[test]
fn native_agent_addresses_without_a_prompt_show_the_encryption_fallback() {
    for name in ["/root", "/root/reviewer"] {
        let item = agent(name, name.into(), None);
        assert_eq!(
            TextSection::AgentTask.inline_text(&item),
            Some("[This message is encrypted.]")
        );
    }
    for (name, description) in [
        ("/root/reviewer", "Review the patch"),
        ("reviewer", "reviewer"),
        ("/rooted", "/rooted"),
    ] {
        let item = agent(name, description.into(), None);
        assert_eq!(TextSection::AgentTask.inline_text(&item), Some(description));
    }
}

#[test]
fn agent_task_uses_the_prompt_and_keeps_stored_prompts_out_of_inline_fallbacks() {
    let item = agent("/root", "/root".into(), Some("Inspect the decoder".into()));
    assert_eq!(
        TextSection::AgentTask.inline_text(&item),
        Some("Inspect the decoder")
    );
    let reference = ContentRef {
        id: ContentId("a".repeat(64)),
        bytes: 100,
        lines: 2,
    };
    let item = agent(
        "/root",
        "/root".into(),
        Some(TextContent::Stored(reference.clone())),
    );
    assert_eq!(TextSection::AgentTask.inline_text(&item), None);
    assert_eq!(
        TextSection::AgentTask.text(&item),
        Some(&TextContent::Stored(reference))
    );
}

#[test]
fn missing_native_task_text_has_an_explanation() {
    let item = agent("reviewer", "".into(), None);
    assert_eq!(
        TextSection::AgentTask.inline_text(&item),
        Some("Task message not provided by the engine.")
    );
}

#[test]
fn empty_agent_messages_use_the_summary_without_replacing_reported_text() {
    use artisan_api::{MessageDirection, ToolKind};

    let mut item = agent("reviewer", "Review".into(), None);
    for (text, expected) in [("", "Encrypted handoff"), ("The findings", "The findings")] {
        item.kind = ItemKind::Tool {
            tool: ToolKind::AgentMessage {
                recipient: "/root/reviewer".into(),
                target: None,
                summary: Some("Encrypted handoff".into()),
                text: text.into(),
                direction: MessageDirection::Sent,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        };
        assert_eq!(TextSection::AgentMessage.inline_text(&item), Some(expected));
    }
}

#[test]
fn a_resumed_agent_shows_its_status_until_it_reports_again() {
    let tail = |status: Status| {
        let mut item = agent("general-purpose", "Task".into(), None);
        item.status = status;
        if let ItemKind::Agent { result, .. } = &mut item.kind {
            *result = Some("Earlier report".into());
        }
        let id = item.id.clone();
        let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
        view.context
            .make_mut()
            .insert(id.clone(), std::sync::Arc::new(item));
        fold(&view, None, Some(&id))
            .rows
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>()
    };
    assert!(matches!(
        tail(Status::Running).as_slice(),
        [Row::AgentStatus(_, None)]
    ));
    assert!(matches!(
        tail(Status::Done).as_slice(),
        [Row::AgentResult(_)]
    ));
}

#[test]
fn the_status_line_names_what_runs_in_the_foreground() {
    use artisan_api::ToolKind;
    use std::collections::HashMap;

    let shell = |id: &str, title: Option<&str>, background: bool, status: Status| {
        let mut item = agent("general-purpose", "Task".into(), None);
        item.id = ItemId(id.into());
        item.status = status;
        item.kind = ItemKind::Tool {
            tool: ToolKind::Shell {
                command: "make".into(),
                cwd: None,
                background,
                watch: false,
            },
            title: title.map(str::to_owned),
            output: None,
            exit_code: None,
            approval: None,
        };
        item
    };
    let titled = shell("a", Some("Relaunch Unreal Editor"), false, Status::Running);
    let plain = shell("b", None, false, Status::Running);
    let detached = shell("c", Some("Serve"), true, Status::Running);
    let finished = shell("d", Some("Build"), false, Status::Done);
    let mut delegate = agent("general-purpose", "Task".into(), None);
    if let ItemKind::Agent { label, .. } = &mut delegate.kind {
        *label = Some("Sunniva".into());
    }
    let doing = |items: &[&Item]| super::activity::doing(items, &HashMap::new());
    assert_eq!(
        doing(&[&titled, &detached, &finished]).as_deref(),
        Some("Relaunch Unreal Editor")
    );
    assert_eq!(doing(&[&plain]).as_deref(), Some("Running a command"));
    assert_eq!(
        doing(&[&titled, &plain]).as_deref(),
        Some("Running 2 commands")
    );
    assert_eq!(doing(&[&delegate]).as_deref(), Some("Waiting on Sunniva"));
    assert_eq!(
        doing(&[&delegate, &plain]).as_deref(),
        Some("Running 2 actions")
    );
    assert_eq!(doing(&[&detached, &finished]), None);
}

fn run(id: &str, status: RunStatus, started_at: artisan_api::Timestamp, carried: bool) -> Run {
    run_with(
        id,
        status,
        started_at,
        started_at,
        carried.then_some(Continuation::Restart),
    )
}

fn reply_in(run: &str, position: u64) -> Item {
    Item {
        id: ItemId(format!("reply-{position}")),
        thread_id: ThreadId("thread".into()),
        position,
        seq: position,
        run_id: Some(RunId(run.into())),
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::AssistantMessage {
            text: format!("Reply {position}.").into(),
            phase: artisan_api::Phase::Final,
        },
    }
}

fn thread_with(runs: Vec<Run>) -> ThreadView {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    for (index, run) in runs.into_iter().enumerate() {
        let position = u64::try_from(index).expect("a handful of runs") + 1;
        assert!(view.apply_item(reply_in(run.id.as_str(), position), None));
        view.remember_run(run);
    }
    view
}

#[test]
fn an_open_reply_keeps_the_status_at_the_tail_until_the_run_ends() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let mut reply = reply_in("audit", 2);
    reply.status = Status::Running;
    assert!(view.apply_item(prompt_in("audit", 1), None));
    assert!(view.apply_item(reply, None));

    let running = run("audit", RunStatus::Running, 1_000, false);
    let active = fold(&view, Some(&running), None);
    assert_eq!(active.rows.last(), Some(&Row::Status(running.id.clone())));
    assert_eq!(
        crate::conversation::phase::status_copy(active.runs[&running.id].phase),
        Some("Thinking")
    );

    let finished = run("audit", RunStatus::Done, 1_000, false);
    let ended = fold(&view, Some(&finished), None);
    assert!(!ended.rows.contains(&Row::Status(finished.id)));
}

#[test]
fn a_continuation_started_in_the_same_millisecond_carries_on_the_stopped_turn() {
    let view = thread_with(vec![
        run("run-a", RunStatus::Cancelled, 1_000, false),
        run("run-b", RunStatus::Running, 1_000, true),
    ]);

    let folded = fold(&view, None, None);
    assert_eq!(
        folded.turns.of(&RunId("run-b".into())),
        RunId("run-a".into())
    );
    assert!(
        folded.runs[&RunId("run-a".into())].live(),
        "the stopped turn shows its continuation running, not Stopped"
    );
}

#[test]
fn the_latest_of_two_same_millisecond_continuations_sets_the_turn_status() {
    for _ in 0..32 {
        let view = thread_with(vec![
            run("run-a", RunStatus::Cancelled, 1_000, false),
            run("run-b", RunStatus::Cancelled, 2_000, true),
            run("run-c", RunStatus::Running, 2_000, true),
        ]);

        let folded = fold(&view, None, None);
        for id in ["run-a", "run-b", "run-c"] {
            assert!(
                folded.runs[&RunId(id.into())].live(),
                "{id} belongs to a turn whose latest continuation is running"
            );
        }
    }
}

fn run_with(
    id: &str,
    status: RunStatus,
    started_at: artisan_api::Timestamp,
    ended_at: artisan_api::Timestamp,
    continuation: Option<Continuation>,
) -> Run {
    Run {
        config: None,
        id: RunId(id.into()),
        thread_id: ThreadId("thread".into()),
        engine: EngineId::Claude,
        model: None,
        input_cutoff: 0,
        state: RunOutcome::of(status).map_or(RunState::Running, |outcome| RunState::Finished {
            outcome,
            error: None,
            ended_at,
        }),
        usage: artisan_api::Usage::default(),
        session_id: None,
        seq: 1,
        started_at,
        continuation,
        seat: artisan_api::Seat::Primary,
    }
}

fn tool_in(run: &str, position: u64, status: Status) -> Item {
    Item {
        id: ItemId(format!("tool-{position}")),
        status,
        kind: ItemKind::Tool {
            tool: ToolKind::Shell {
                command: "git log".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
        ..reply_in(run, position)
    }
}

fn row_shape(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|row| match row {
            Row::Work {
                run: Some(run),
                segment,
                ..
            } => format!("work {run}#{segment}"),
            Row::WorkHeader(run) => format!("header {run}"),
            Row::Chain { ids, .. } => format!("chain {}", ids.first()),
            Row::Status(run) => format!("status {run}"),
            Row::Unread => "new".to_owned(),
            other @ (Row::Projected { .. }
            | Row::Work { run: None, .. }
            | Row::WorkEntry { .. }
            | Row::Text { .. }
            | Row::Prompt(_)
            | Row::Compaction(_)
            | Row::Failure(..)
            | Row::Notice(..)
            | Row::Image(_)
            | Row::AgentResult(_)
            | Row::AgentStatus(..)) => other.anchor().map_or("-", |id| id.as_str()).to_owned(),
        })
        .collect()
}

fn report_in(run: &str, position: u64) -> Item {
    Item {
        id: ItemId(format!("report-{position}")),
        kind: ItemKind::UserMessage {
            text: "Agent finished".into(),
            images: Vec::new(),
            steer: false,
            from_agent: Some(ItemId("agent-1".into())),
            sender: None,
        },
        ..reply_in(run, position)
    }
}

fn peer_message_in(run: &str, position: u64) -> Item {
    Item {
        id: ItemId(format!("peer-{position}")),
        kind: ItemKind::UserMessage {
            text: "Coordination update".into(),
            images: Vec::new(),
            steer: false,
            from_agent: None,
            sender: Some(Sender {
                thread: ThreadId("peer-thread".into()),
                engine: EngineId::Claude,
                title: Some("Peer".into()),
                machine: None,
            }),
        },
        ..reply_in(run, position)
    }
}

fn expanded_rows(view: &ThreadView, latest: Option<&Run>) -> Vec<Row> {
    let folded = fold(view, latest, None);
    expanded(view, folded.rows, &folded.runs)
        .into_iter()
        .map(|(row, _)| row)
        .collect()
}

#[test]
fn sparse_forge_pages_stop_at_the_nearest_missing_section_of_open_work() {
    use crate::conversation::thread::contiguous_page;
    use crate::conversation::viewport::Fetch;

    let mut items = Vec::new();
    let mut work = Vec::new();
    for index in 0..22 {
        let position = 1 + index * 100;
        items.push(Item {
            kind: ItemKind::Compaction {
                summary: None,
                tokens_before: None,
                tokens_after: None,
                switch: None,
            },
            ..reply_in("live", position)
        });
        work.push(WorkSpan {
            run_id: Some(RunId::from("live")),
            first: position + 1,
            last: position + 99,
            count: 99,
            worked: true,
        });
    }
    items.push(tool_in("live", 2201, Status::Done));
    let page = artisan_api::ItemsPage {
        items,
        runs: vec![run("live", RunStatus::Running, 1000, false)],
        work,
        more: false,
    };
    let tail = contiguous_page(Fetch::Tail, page.clone());
    assert!(tail.more);
    assert_eq!(tail.items, page.items[22..]);
    assert_eq!(tail.work, page.work[21..]);
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    view.apply_page(Fetch::Tail, tail);
    let folded = fold(&view, None, None);
    let expanded = super::expand(&view, folded.rows, &folded.runs);
    assert_eq!(expanded.work.len(), 1);
    assert_eq!(expanded.work[0].demand, super::WorkDemand::Scroll);
    assert!(
        expanded
            .rows
            .iter()
            .any(|(row, _)| matches!(row, Row::Chain { .. }))
    );
    let forward = contiguous_page(Fetch::Newer { after: 0 }, page.clone());
    assert!(forward.more);
    assert_eq!(forward.items, page.items[..1]);
    assert_eq!(forward.work, page.work[..1]);
    let stopped = contiguous_page(
        Fetch::Tail,
        artisan_api::ItemsPage {
            runs: vec![run("live", RunStatus::Interrupted, 1000, false)],
            ..page.clone()
        },
    );
    assert_eq!(stopped.items, page.items[22..]);
    assert_eq!(stopped.work, page.work[21..]);
    let done = artisan_api::ItemsPage {
        runs: vec![run("live", RunStatus::Done, 1000, false)],
        ..page
    };
    let closed = contiguous_page(Fetch::Tail, done.clone());
    assert_eq!(closed.items, done.items);
    assert_eq!(closed.work, done.work);
    assert!(!closed.more);
}

#[test]
fn scrolling_above_a_resumed_reply_reaches_the_prompt_and_can_expand_the_work() {
    use crate::conversation::thread::contiguous_page;
    use crate::conversation::viewport::{Fetch, Input};

    let (mut view, _) = ThreadView::open("thread".into());
    view.apply_page(
        Fetch::Tail,
        artisan_api::ItemsPage {
            items: vec![reply_in("answer", 1_502)],
            runs: vec![run("answer", RunStatus::Done, 3_000, true)],
            work: Vec::new(),
            more: true,
        },
    );
    view.handle(&Input::TopReached);
    let older = Fetch::Older { before: 1_502 };
    let page = artisan_api::ItemsPage {
        items: vec![prompt_in("first", 1)],
        runs: vec![
            run("first", RunStatus::Interrupted, 1_000, false),
            run("retry", RunStatus::Interrupted, 2_000, true),
            run("answer", RunStatus::Done, 3_000, true),
        ],
        work: [("first", 2), ("retry", 502), ("answer", 1_002)]
            .into_iter()
            .map(|(run, first)| WorkSpan {
                run_id: Some(run.into()),
                first,
                last: first + 499,
                count: 500,
                worked: true,
            })
            .collect(),
        more: false,
    };
    assert_eq!(
        contiguous_page(Fetch::Newer { after: 0 }, page.clone()),
        page
    );
    view.apply_page(older, contiguous_page(older, page));
    assert_eq!(
        row_shape(&expanded_rows(&view, None)),
        ["prompt-1", "work first#0", "reply-1502"]
    );
    view.work_open.make_mut().insert("first".into(), true);
    let folded = fold(&view, None, None);
    let open = super::expand(&view, folded.rows, &folded.runs);
    assert_eq!(
        open.work
            .iter()
            .map(|section| section.first)
            .collect::<Vec<_>>(),
        [2, 502, 1_002]
    );
    view.apply_work(
        open.work[0].first,
        artisan_api::ItemsPage {
            items: vec![tool_in("first", 501, Status::Done)],
            runs: Vec::new(),
            work: Vec::new(),
            more: true,
        },
    );
    assert_eq!(
        row_shape(&expanded_rows(&view, None)),
        ["prompt-1", "work first#0", "chain tool-501", "reply-1502"]
    );
}

#[test]
fn extending_a_chain_backwards_keeps_its_scroll_key() {
    use crate::conversation::viewport::{Fetch, Input};
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    let live = run("live", RunStatus::Running, 1_000, false);
    let page = |range: std::ops::RangeInclusive<u64>| artisan_api::ItemsPage {
        items: range
            .map(|position| tool_in("live", position, Status::Done))
            .collect(),
        runs: vec![live.clone()],
        more: true,
        work: Vec::new(),
    };
    view.apply_page(Fetch::Tail, page(41..=60));
    let key = super::RowKey::Chain(ItemId::from("tool-41"));
    for before in [41, 21] {
        view.handle(&Input::TopReached);
        view.apply_page(Fetch::Older { before }, page(before - 20..=before - 1));
        let rows = expanded_rows(&view, Some(&live));
        let chains: Vec<_> = rows
            .iter()
            .filter(|row| matches!(row, Row::Chain { .. }))
            .collect();
        assert_eq!(chains.len(), 1);
        assert_eq!(chains[0].key(), key);
        assert_eq!(
            chains[0].anchor(),
            Some(&ItemId::from(format!("tool-{}", before - 20)))
        );
        assert_eq!(chains[0].last_anchor(), Some(&ItemId::from("tool-60")));
    }
}

#[test]
fn a_summarized_activity_keeps_its_counts_after_its_middle_is_dropped() {
    use crate::conversation::activity::chain_clause;
    use crate::conversation::viewport::{Effect, Fetch, Input, Jump};
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    let live = run("live", RunStatus::Running, 1_000, false);
    let page = |range: std::ops::RangeInclusive<u64>, more| artisan_api::ItemsPage {
        items: range
            .map(|position| {
                let mut item = tool_in("live", position, Status::Done);
                if position == 288 {
                    item.kind = ItemKind::Compaction {
                        summary: None,
                        tokens_before: None,
                        tokens_after: None,
                        switch: None,
                    };
                } else if matches!(position, 123 | 218)
                    && let ItemKind::Tool { tool, .. } = &mut item.kind
                {
                    *tool = ToolKind::Read {
                        path: "image.png".into(),
                        range: None,
                    };
                }
                item
            })
            .collect(),
        runs: vec![live.clone()],
        more,
        work: Vec::new(),
    };
    let rows = |view: &ThreadView| {
        let folded = fold(view, Some(&live), None);
        super::expand(view, folded.rows, &folded.runs)
    };
    let first_group = |rows: &super::Expansion| {
        rows.rows
            .iter()
            .find_map(|(row, _)| {
                if let Row::Chain { ids, .. } = row {
                    Some((row.key(), chain_clause(ids.categories.iter().copied())))
                } else {
                    None
                }
            })
            .unwrap()
    };
    view.apply_page(Fetch::Tail, page(401..=440, true));
    view.observe_density(1);
    view.handle(&Input::TopReached);
    view.apply_page(Fetch::Older { before: 401 }, page(101..=400, true));
    view.handle(&Input::ScrolledAway {
        anchor: 101,
        through: 440,
    });
    let original = rows(&view);
    let group = first_group(&original);
    assert_eq!(group.1, "Ran 185 commands, viewed 2 images");
    view.make_room_for_page(Fetch::Older { before: 101 }, 100, &original.rows);
    let folded = rows(&view);
    assert!(folded.work.is_empty());
    assert_eq!(first_group(&folded), group);
    assert!(!view.items.contains_key(&218));
    assert_eq!(view.jump(Jump::To(218)), [Effect::ScrollTo(218)]);
}

#[test]
#[expect(clippy::too_many_lines, reason = "multi-run fold scenario")]
fn non_user_followup_runs_share_one_header_from_the_opening_message() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let items = [
        prompt_in("run-a", 1),
        tool_in("run-a", 2, Status::Done),
        reply_in("run-a", 3),
        tool_in("run-b", 4, Status::Done),
        reply_in("run-b", 5),
        report_in("run-c", 6),
        tool_in("run-c", 7, Status::Done),
        reply_in("run-c", 8),
        peer_message_in("run-d", 9),
        tool_in("run-d", 10, Status::Done),
        reply_in("run-d", 11),
        tool_in("run-f", 12, Status::Done),
        reply_in("run-f", 13),
        prompt_in("run-g", 14),
        tool_in("run-g", 15, Status::Done),
        reply_in("run-g", 16),
    ];
    for item in items {
        assert!(view.apply_item(item, None));
    }
    let runs = [
        run_with("run-a", RunStatus::Done, 1_000, 11_000, None),
        run_with(
            "run-b",
            RunStatus::Done,
            60_000,
            77_000,
            Some(Continuation::Background),
        ),
        run_with("run-c", RunStatus::Done, 120_000, 141_000, None),
        run_with("run-d", RunStatus::Done, 180_000, 191_000, None),
        run_with(
            "run-e",
            RunStatus::Failed,
            200_000,
            201_000,
            Some(Continuation::Background),
        ),
        run_with(
            "run-f",
            RunStatus::Done,
            240_000,
            250_000,
            Some(Continuation::UsageLimit),
        ),
        run_with("run-g", RunStatus::Done, 300_000, 310_000, None),
    ];
    for run in runs {
        view.remember_run(run);
    }

    let folded = fold(&view, None, None);
    for id in ["run-a", "run-b", "run-c", "run-d", "run-e", "run-f"] {
        assert_eq!(
            folded.turns.of(&RunId(id.into())),
            RunId("run-a".into()),
            "{id} should stay inside the user's opening turn"
        );
    }
    assert_eq!(
        folded.turns.of(&RunId("run-g".into())),
        RunId("run-g".into()),
        "a new user message starts a new turn"
    );

    let summary = &folded.runs[&RunId("run-a".into())];
    assert_eq!(summary.started_at, Some(1_000));
    assert_eq!(summary.ended_at, Some(250_000));
    assert!(!summary.open);
    assert!(summary.worked);

    assert_eq!(
        row_shape(&expanded_rows(&view, None)),
        [
            "prompt-1",
            "work run-a#0",
            "reply-3",
            "reply-5",
            "reply-8",
            "peer-9",
            "reply-11",
            "reply-13",
            "prompt-14",
            "work run-g#0",
            "reply-16",
        ]
    );

    view.work_open
        .make_mut()
        .insert(RunId("run-a".into()), true);
    assert_eq!(
        row_shape(&expanded_rows(&view, None)),
        [
            "prompt-1",
            "work run-a#0",
            "chain tool-2",
            "reply-3",
            "chain tool-4",
            "reply-5",
            "chain report-6",
            "reply-8",
            "peer-9",
            "chain tool-10",
            "reply-11",
            "chain tool-12",
            "reply-13",
            "prompt-14",
            "work run-g#0",
            "reply-16",
        ]
    );
}

#[test]
fn an_unassigned_user_prompt_starts_a_new_turn_while_cancelled_prompts_do_not() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    assert!(view.apply_item(prompt_in("run-a", 1), None));
    assert!(view.apply_item(reply_in("run-a", 2), None));
    view.remember_run(run_with("run-a", RunStatus::Done, 1_000, 2_000, None));

    assert!(view.apply_item(
        Item {
            id: ItemId("cancelled-3".into()),
            run_id: None,
            status: Status::Cancelled,
            ..prompt_in("run-a", 3)
        },
        None,
    ));
    assert!(view.apply_item(reply_in("run-b", 4), None));
    view.remember_run(run_with("run-b", RunStatus::Done, 3_000, 4_000, None));

    assert!(view.apply_item(
        Item {
            id: ItemId("prompt-5".into()),
            run_id: None,
            status: Status::Failed,
            ..prompt_in("run-c", 5)
        },
        None,
    ));
    assert!(view.apply_item(
        Item {
            id: ItemId("error-6".into()),
            kind: ItemKind::Error {
                message: "handoff failed".into(),
                kind: ErrorKind::Execution,
                retryable: false,
            },
            ..reply_in("run-c", 6)
        },
        None,
    ));
    let mut failed = run_with("run-c", RunStatus::Failed, 5_000, 6_000, None);
    failed.input_cutoff = 5;
    view.remember_run(failed);

    assert!(view.apply_item(
        Item {
            id: ItemId("prompt-7".into()),
            run_id: None,
            status: Status::Running,
            ..prompt_in("run-d", 7)
        },
        None,
    ));
    let mut live = run_with("run-d", RunStatus::Running, 7_000, 7_000, None);
    live.input_cutoff = 7;

    let folded = fold(&view, Some(&live), None);
    assert_eq!(
        folded.turns.of(&RunId("run-b".into())),
        RunId("run-a".into())
    );
    assert_eq!(
        folded.turns.of(&RunId("run-c".into())),
        RunId("run-c".into())
    );
    assert_eq!(
        folded.turns.of(&RunId("run-d".into())),
        RunId("run-d".into())
    );
}

#[test]
fn a_live_background_wake_keeps_settled_work_collapsed_while_showing_live_tools() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    assert!(view.apply_item(prompt_in("run-a", 1), None));
    assert!(view.apply_item(tool_in("run-a", 2, Status::Done), None));
    assert!(view.apply_item(reply_in("run-a", 3), None));
    view.remember_run(run_with("run-a", RunStatus::Done, 1_000, 10_000, None));

    assert!(view.apply_item(tool_in("run-b", 4, Status::Running), None));
    let live = run_with(
        "run-b",
        RunStatus::Running,
        60_000,
        60_000,
        Some(Continuation::Background),
    );
    view.remember_run(live.clone());

    let folded = fold(&view, Some(&live), None);
    let summary = &folded.runs[&RunId("run-a".into())];
    assert!(summary.live());
    assert_eq!(summary.started_at, Some(1_000));
    assert_eq!(summary.ended_at, None);
    assert!(!summary.open);

    let rows: Vec<Row> = expanded(&view, folded.rows, &folded.runs)
        .into_iter()
        .map(|(row, _)| row)
        .collect();
    assert_eq!(
        row_shape(&rows),
        [
            "prompt-1",
            "work run-a#0",
            "reply-3",
            "chain tool-4",
            "status run-b",
        ]
    );
}

#[test]
fn work_in_a_followup_run_places_one_clickable_header_right_after_the_prompt() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    assert!(view.apply_item(prompt_in("run-a", 1), None));
    assert!(view.apply_item(reply_in("run-a", 2), None));
    view.remember_run(run_with("run-a", RunStatus::Done, 1_000, 2_000, None));

    assert!(view.apply_item(tool_in("run-b", 3, Status::Done), None));
    assert!(view.apply_item(reply_in("run-b", 4), None));
    view.remember_run(run_with(
        "run-b",
        RunStatus::Done,
        10_000,
        15_000,
        Some(Continuation::Background),
    ));

    let folded = fold(&view, None, None);
    let collapsed: Vec<Row> = expanded(&view, folded.rows, &folded.runs)
        .into_iter()
        .map(|(row, _)| row)
        .collect();
    assert_eq!(
        row_shape(&collapsed),
        ["prompt-1", "work run-a#0", "reply-2", "reply-4"]
    );
    assert!(matches!(
        &collapsed[1],
        Row::Work { members, .. } if members.has_work()
    ));

    view.work_open
        .make_mut()
        .insert(RunId("run-a".into()), true);
    let reopened = fold(&view, None, None);
    let open_rows: Vec<Row> = expanded(&view, reopened.rows, &reopened.runs)
        .into_iter()
        .map(|(row, _)| row)
        .collect();
    assert_eq!(
        row_shape(&open_rows),
        [
            "prompt-1",
            "work run-a#0",
            "reply-2",
            "chain tool-3",
            "reply-4",
        ]
    );
}

#[test]
fn missing_work_stays_at_its_prompt_and_only_open_sections_can_request_it() {
    use super::{WorkDemand, expand};

    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let id = RunId("turn".into());
    view.apply_page(
        crate::conversation::viewport::Fetch::Tail,
        artisan_api::ItemsPage {
            items: vec![
                prompt_in("turn", 1),
                reply_in("turn", 4),
                tool_in("turn", 7, Status::Done),
                reply_in("turn", 8),
            ],
            work: vec![2, 5]
                .into_iter()
                .map(|first| WorkSpan {
                    run_id: Some(id.clone()),
                    first,
                    last: first + 1,
                    count: 2,
                    worked: true,
                })
                .collect(),
            runs: vec![run_with("turn", RunStatus::Interrupted, 1_000, 5_000, None)],
            more: false,
        },
    );
    let sections = |view: &ThreadView| {
        let folded = fold(view, None, None);
        expand(view, folded.rows, &folded.runs)
    };
    let open = sections(&view);
    let rows: Vec<_> = open.rows.into_iter().map(|(row, _)| row).collect();
    assert_eq!(
        row_shape(&rows),
        [
            "prompt-1",
            "work turn#0",
            "reply-4",
            "chain tool-7",
            "reply-8"
        ]
    );
    assert_eq!(open.work.len(), 2);
    assert!(
        open.work
            .iter()
            .all(|work| work.demand == WorkDemand::Scroll)
    );
    assert_eq!(open.work[0].before, Some(rows[2].key()));
    assert_eq!(open.work[1].before, Some(rows[3].key()));

    view.work_open.make_mut().insert(id.clone(), false);
    assert!(sections(&view).work.is_empty());
    view.work_open.make_mut().insert(id, true);
    let reopened = sections(&view);
    assert_eq!(reopened.work[0].demand, WorkDemand::Visible);
    assert_eq!(reopened.work[1].demand, WorkDemand::Scroll);
}

#[test]
fn a_clipped_tail_page_puts_one_header_at_the_top_not_between_replies() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    view.apply_page(
        crate::conversation::viewport::Fetch::Tail,
        artisan_api::ItemsPage {
            items: vec![
                reply_in("run-b", 10),
                reply_in("run-c", 13),
                reply_in("run-d", 16),
            ],
            work: vec![
                WorkSpan {
                    run_id: Some(RunId("run-c".into())),
                    first: 11,
                    last: 12,
                    count: 2,
                    worked: true,
                },
                WorkSpan {
                    run_id: Some(RunId("run-d".into())),
                    first: 14,
                    last: 15,
                    count: 2,
                    worked: true,
                },
            ],
            runs: vec![
                run_with(
                    "run-b",
                    RunStatus::Done,
                    10_000,
                    11_000,
                    Some(Continuation::Background),
                ),
                run_with(
                    "run-c",
                    RunStatus::Done,
                    20_000,
                    25_000,
                    Some(Continuation::Background),
                ),
                run_with(
                    "run-d",
                    RunStatus::Done,
                    30_000,
                    33_000,
                    Some(Continuation::Background),
                ),
            ],
            more: true,
        },
    );

    let folded = fold(&view, None, None);
    let rows: Vec<Row> = expanded(&view, folded.rows, &folded.runs)
        .into_iter()
        .map(|(row, _)| row)
        .collect();
    assert_eq!(
        row_shape(&rows),
        ["work run-b#0", "reply-10", "reply-13", "reply-16"]
    );
}

#[test]
fn a_failed_background_wake_after_done_runs_stays_collapsed_while_a_failed_turn_opens() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    assert!(view.apply_item(prompt_in("run-a", 1), None));
    assert!(view.apply_item(tool_in("run-a", 2, Status::Done), None));
    assert!(view.apply_item(reply_in("run-a", 3), None));
    view.remember_run(run_with("run-a", RunStatus::Done, 1_000, 10_000, None));

    assert!(view.apply_item(tool_in("run-b", 4, Status::Failed), None));
    view.remember_run(run_with(
        "run-b",
        RunStatus::Failed,
        20_000,
        21_000,
        Some(Continuation::Background),
    ));

    assert!(view.apply_item(prompt_in("run-c", 5), None));
    assert!(view.apply_item(tool_in("run-c", 6, Status::Failed), None));
    view.remember_run(run_with("run-c", RunStatus::Failed, 30_000, 31_000, None));

    let folded = fold(&view, None, None);
    assert!(!folded.runs[&RunId("run-a".into())].open);
    assert!(folded.runs[&RunId("run-c".into())].open);
}

fn prompt_in(run: &str, position: u64) -> Item {
    Item {
        id: ItemId(format!("prompt-{position}")),
        kind: ItemKind::UserMessage {
            text: format!("Prompt {position}.").into(),
            images: Vec::new(),
            steer: false,
            from_agent: None,
            sender: None,
        },
        ..reply_in(run, position)
    }
}

#[test]
fn every_turn_without_tools_gets_its_header_right_after_its_prompt() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    for (index, id) in ["run-a", "run-b", "run-c"].into_iter().enumerate() {
        let position = u64::try_from(index).expect("three turns") * 2 + 1;
        assert!(view.apply_item(prompt_in(id, position), None));
        assert!(view.apply_item(reply_in(id, position + 1), None));
        view.remember_run(run(
            id,
            RunStatus::Done,
            1_000 * (position + 1).cast_signed(),
            false,
        ));
    }
    let rows = fold(&view, None, None).rows;
    let shape = rows
        .iter()
        .map(|row| match row {
            Row::WorkHeader(run) => format!("header {run}"),
            other @ (Row::Projected { .. }
            | Row::Work { .. }
            | Row::WorkEntry { .. }
            | Row::Chain { .. }
            | Row::Text { .. }
            | Row::Prompt(_)
            | Row::Compaction(_)
            | Row::Failure(..)
            | Row::Notice(..)
            | Row::Image(_)
            | Row::Unread
            | Row::Status(_)
            | Row::AgentResult(_)
            | Row::AgentStatus(..)) => other.anchor().map_or("-", |id| id.as_str()).to_owned(),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        shape,
        [
            "prompt-1",
            "header run-a",
            "reply-2",
            "prompt-3",
            "header run-b",
            "reply-4",
            "prompt-5",
            "header run-c",
            "reply-6",
        ]
    );
}

#[test]
fn a_reply_with_background_work_still_running_keeps_its_turn_working() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let job = Item {
        kind: ItemKind::Tool {
            tool: ToolKind::Shell {
                command: "cargo build".into(),
                cwd: None,
                background: true,
                watch: false,
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
        ..tool_in("run-a", 2, Status::Running)
    };
    for item in [prompt_in("run-a", 1), job, reply_in("run-a", 3)] {
        assert!(view.apply_item(item, None));
    }
    let replied = run_with("run-a", RunStatus::Done, 1_000, 11_000, None);
    view.remember_run(replied.clone());
    let id = RunId("run-a".into());
    let title = |folded: &super::Folded| {
        let summary = &folded.runs[&id];
        crate::conversation::phase::section_title(
            summary.phase,
            summary.worked,
            (summary.ended_at.unwrap_or(31_000) - 1_000).unsigned_abs(),
        )
    };

    view.set_background_work(true);
    let parked = fold(&view, Some(&replied), None);
    assert_eq!(title(&parked), "Working for 30s");
    assert!(
        !parked.runs[&id].open,
        "the reply is the answer, so the work stays folded"
    );
    assert!(
        parked.rows.contains(&Row::Status(id.clone())),
        "the turn says it is waiting on its background work"
    );

    view.set_background_work(false);
    let ended = fold(&view, Some(&replied), None);
    assert_eq!(title(&ended), "Worked for 10s");
    assert!(!ended.rows.contains(&Row::Status(id.clone())));
}

#[test]
fn the_new_divider_sits_above_the_first_unseen_row_and_takes_new_work_headers_with_it() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    assert!(view.apply_item(prompt_in("run-a", 1), None));
    assert!(view.apply_item(reply_in("run-a", 2), None));
    view.remember_run(run_with("run-a", RunStatus::Done, 1_000, 2_000, None));
    assert!(view.apply_item(tool_in("run-b", 3, Status::Done), None));
    assert!(view.apply_item(reply_in("run-b", 4), None));
    view.remember_run(run_with(
        "run-b",
        RunStatus::Done,
        10_000,
        15_000,
        Some(Continuation::Background),
    ));
    let marked = |view: &ThreadView, after| {
        let folded = fold(view, None, None);
        let rows = mark_unread(
            expanded(view, folded.rows, &folded.runs),
            view,
            &folded.turns,
            after,
        );
        row_shape(&rows.into_iter().map(|(row, _)| row).collect::<Vec<_>>())
    };

    assert_eq!(
        marked(&view, 1),
        ["prompt-1", "new", "work run-a#0", "reply-2", "reply-4"],
        "collapsed work hiding unseen tools is new with the reply under it"
    );
    assert_eq!(
        marked(&view, 2),
        ["prompt-1", "work run-a#0", "reply-2", "new", "reply-4"],
        "a read reply stays above the divider even when unseen work is folded away"
    );
    assert_eq!(
        marked(&view, 0),
        ["prompt-1", "work run-a#0", "reply-2", "reply-4"]
    );
    assert_eq!(
        marked(&view, 4),
        ["prompt-1", "work run-a#0", "reply-2", "reply-4"]
    );

    view.work_open
        .make_mut()
        .insert(RunId("run-a".into()), true);
    assert_eq!(
        marked(&view, 2),
        [
            "prompt-1",
            "work run-a#0",
            "reply-2",
            "new",
            "chain tool-3",
            "reply-4"
        ],
        "open work puts the divider between the read commentary and the first unseen step"
    );
}

#[test]
fn historical_generated_images_do_not_add_prompt_rows_to_the_transcript() {
    for caption in [
        TextContent::Inline("Generate a wide banner".into()),
        TextContent::Stored(ContentRef {
            id: ContentId("a".repeat(64)),
            bytes: 1024,
            lines: 10,
        }),
    ] {
        let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
        let image = Item {
            kind: ItemKind::Image {
                blob: artisan_api::BlobHash("banner".into()),
                caption: Some(caption),
                source: ImageSource::Reply,
            },
            run_id: None,
            ..reply_in("run-a", 1)
        };
        let image_id = image.id.clone();
        assert!(view.apply_item(image, None));
        assert!(matches!(
            expanded_rows(&view, None).as_slice(),
            [Row::Image(id)] if *id == image_id
        ));
    }
}

#[test]
fn pictures_an_agent_took_of_the_screen_stay_with_its_work() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let picture = Item {
        kind: ItemKind::Image {
            blob: artisan_api::BlobHash("window".into()),
            caption: Some("Invoice".into()),
            source: ImageSource::Screen,
        },
        ..reply_in("run-a", 1)
    };
    let id = picture.id.clone();
    assert!(view.apply_item(picture, None));
    assert!(view.apply_item(reply_in("run-a", 2), None));
    let is_picture = |row: &Row| matches!(row, Row::Image(shown) if *shown == id);
    assert!(
        !fold(&view, None, None).rows.iter().any(is_picture),
        "closed work hides the picture"
    );
    assert!(expanded_rows(&view, None).iter().any(is_picture));
}

#[test]
fn only_the_matching_usage_limit_echo_disappears() {
    let limit = ErrorKind::UsageLimit { resets_at: None };
    for (run, kind, message, hidden) in [
        ("a", limit, "Weekly limit reached", true),
        ("b", limit, "Weekly limit reached", false),
        ("a", ErrorKind::Api, "Weekly limit reached", false),
        ("a", limit, "Different diagnostic", false),
    ] {
        for phase in [artisan_api::Phase::Commentary, artisan_api::Phase::Final] {
            let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
            let reply = Item {
                kind: ItemKind::AssistantMessage {
                    text: "Weekly limit reached".into(),
                    phase,
                },
                ..reply_in("a", 1)
            };
            let failure = Item {
                kind: ItemKind::Error {
                    kind,
                    message: message.into(),
                    retryable: true,
                },
                ..reply_in(run, 2)
            };
            let id = failure.id.clone();
            assert!(view.apply_item(reply, None));
            assert!(view.apply_item(failure, None));
            let rows = fold(&view, None, None).rows;
            assert!(rows.contains(&Row::Failure(id, super::Recovery::Failed)));
            assert_eq!(rows.len() == 1, hidden, "{rows:?}");
        }
    }
}

#[test]
fn only_a_provider_retry_can_resolve_the_previous_error() {
    use super::Recovery;
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    view.remember_run(run_with("a", RunStatus::Failed, 1, 2, None));
    let failure = Item {
        kind: ItemKind::Error {
            kind: ErrorKind::Api,
            message: "Provider overloaded".into(),
            retryable: true,
        },
        status: Status::Failed,
        ..reply_in("a", 1)
    };
    let id = failure.id.clone();
    assert!(view.apply_item(failure, None), "the failure should appear");
    for (continuation, status, expected) in [
        (None, RunStatus::Done, Recovery::Failed),
        (
            Some(Continuation::Background),
            RunStatus::Done,
            Recovery::Failed,
        ),
        (
            Some(Continuation::Overloaded),
            RunStatus::Running,
            Recovery::Retrying,
        ),
        (
            Some(Continuation::UsageLimit),
            RunStatus::Done,
            Recovery::Recovered,
        ),
        (
            Some(Continuation::Overloaded),
            RunStatus::Failed,
            Recovery::Retried,
        ),
    ] {
        let next = run_with("b", status, 3, 4, continuation);
        let folded = fold(&view, Some(&next), None);
        if expected == Recovery::Recovered {
            let recovered = Row::Failure(id.clone(), expected);
            assert!(!expanded_rows(&view, Some(&next)).contains(&recovered));
            view.work_open.make_mut().insert(RunId("a".into()), true);
            assert!(expanded_rows(&view, Some(&next)).contains(&recovered));
            continue;
        }
        assert!(
            folded.rows.contains(&Row::Failure(id.clone(), expected)),
            "unexpected state for {next:?}: {:?}",
            folded.rows
        );
    }
}

#[test]
fn expanding_a_large_failure_pages_its_text_unless_it_contains_credentials() {
    for (suffix, visible) in [
        ("more context", true),
        ("Authorization: Bearer secret", false),
    ] {
        let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
        let failure = Item {
            kind: ItemKind::Error {
                kind: ErrorKind::Execution,
                message: format!("{}{suffix}", "trace ".repeat(300)).into(),
                retryable: false,
            },
            status: Status::Failed,
            ..reply_in("a", 1)
        };
        let id = failure.id.clone();
        assert!(
            view.apply_item(failure, None),
            "the failed item should appear"
        );
        for open in [false, true, false] {
            view.ui.make_mut().entry(id.clone()).or_default().expanded = Some(open);
            let folded = fold(&view, None, None);
            let rows = expanded(&view, folded.rows, &folded.runs);
            assert_eq!(
                rows.iter().any(|(row, _)| matches!(
                    row,
                    Row::Text {
                        slot: super::Slot::Plain(_),
                        ..
                    }
                )),
                open && visible,
                "the trace should only be loaded when it can be shown"
            );
        }
    }
}

#[test]
fn flags_stored_without_a_reason_still_show_the_one_in_their_text() {
    use super::SystemNotice;
    for (text, expected) in [
        (
            "claude-opus-5-5 handed this turn off (cryptanalysis). Claude's classifiers (beta).",
            Some("cryptanalysis"),
        ),
        ("gpt-6.2 handed this turn off.", None),
    ] {
        let kind = artisan_api::NoticeKind::Reroute {
            model: "gpt-5.6".into(),
            from: None,
            reason: None,
        };
        assert_eq!(
            SystemNotice::from_notice(&kind, &text.into()),
            Some(SystemNotice::Flagged {
                reason: expected.map(str::to_owned),
            }),
            "{text}"
        );
    }
}

#[test]
fn notices_keep_their_meaning_when_work_is_collapsed() {
    use super::SystemNotice;
    use artisan_api::NoticeKind;
    for (kind, text, expected) in [
        (
            NoticeKind::DiskLow {
                free_bytes: 10_307_921_510,
            },
            "/project",
            Some(SystemNotice::DiskLow("9.6 GiB".into())),
        ),
        (
            NoticeKind::Info,
            "Disk low: 9.6 GiB free on /project. Asked the agent to free space; runs stop below 3 GiB.",
            Some(SystemNotice::DiskLow("9.6 GiB".into())),
        ),
        (
            NoticeKind::Info,
            "Disk low: unknown GiB free on /project. Asked the agent to free space; runs stop below 3 GiB.",
            None,
        ),
        (
            NoticeKind::ImageUnavailable,
            "image read failure",
            Some(SystemNotice::ImageUnavailable),
        ),
        (
            NoticeKind::UnsupportedInput,
            "Which workspace?",
            Some(SystemNotice::UnsupportedInput),
        ),
        (
            NoticeKind::ProviderWarning,
            "Disk almost full",
            Some(SystemNotice::ProviderWarning),
        ),
        (
            NoticeKind::Reroute {
                model: "claude-opus-5".into(),
                from: Some("claude-opus-5-5".into()),
                reason: Some("cryptanalysis".into()),
            },
            "Stopped before claude-opus-5 could answer instead of claude-opus-5-5.",
            Some(SystemNotice::Flagged {
                reason: Some("cryptanalysis".into()),
            }),
        ),
        (
            NoticeKind::Goal {
                state: "complete".into(),
            },
            "Verify the layout",
            None,
        ),
        (NoticeKind::Safety, "Safety check", None),
        (NoticeKind::Info, "  ", None),
    ] {
        let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
        let item = Item {
            kind: ItemKind::Notice {
                kind,
                text: text.into(),
            },
            ..reply_in("a", 1)
        };
        let id = item.id.clone();
        assert!(view.apply_item(item, None));
        let folded = fold(&view, None, None);
        assert_eq!(
            folded.rows.iter().find_map(|row| {
                if let Row::Notice(_, notice) = row {
                    Some(notice.clone())
                } else {
                    None
                }
            }),
            expected,
            "{text}"
        );
        if text.trim().is_empty() {
            assert!(!folded.rows.iter().any(|row| row.anchor() == Some(&id)));
        }
    }
}

#[test]
fn long_warnings_page_only_after_disclosure_and_keep_distinct_row_keys() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let item = Item {
        kind: ItemKind::Notice {
            kind: artisan_api::NoticeKind::ProviderWarning,
            text: "diagnostic ".repeat(400).into(),
        },
        ..reply_in("a", 1)
    };
    let id = item.id.clone();
    assert!(view.apply_item(item, None));
    for open in [false, true, false] {
        view.ui.make_mut().entry(id.clone()).or_default().expanded = Some(open);
        let rows = expanded_rows(&view, None);
        let notice = rows
            .iter()
            .find(|row| matches!(row, Row::Notice(..)))
            .unwrap();
        let details = rows.iter().find(|row| {
            matches!(
                row,
                Row::Text {
                    slot: super::Slot::Plain(_),
                    ..
                }
            )
        });
        assert_eq!(details.is_some(), open);
        if let Some(details) = details {
            assert_ne!(notice.key(), details.key());
        }
    }
}

#[test]
fn only_receipts_disappear_from_peer_messages() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let mut receipt = peer_message_in("a", 1);
    receipt.id = ItemId("coordination-receipt:1".into());
    let update = peer_message_in("a", 2);
    let keep = update.id.clone();
    let hide = receipt.id.clone();
    assert!(view.apply_item(receipt, None));
    assert!(view.apply_item(update, None));
    let rows = expanded_rows(&view, None);
    assert!(rows.iter().any(|row| row.anchor() == Some(&keep)));
    assert!(!rows.iter().any(|row| row.anchor() == Some(&hide)));
}

#[test]
fn a_goal_set_during_a_turn_joins_that_turn_s_activity_instead_of_its_own_row() {
    let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
    let goal = Item {
        id: ItemId("goal".into()),
        kind: ItemKind::Notice {
            kind: artisan_api::NoticeKind::Goal {
                state: "active".into(),
            },
            text: "Fix every cut corner".into(),
        },
        ..reply_in("swarm", 1)
    };
    assert!(view.apply_item(goal, None));
    assert!(view.apply_item(tool_in("swarm", 2, Status::Done), None));
    assert!(view.apply_item(reply_in("swarm", 3), None));
    let folded = fold(&view, None, None);
    assert!(
        !folded.rows.iter().any(|row| matches!(row, Row::Notice(..))),
        "the goal is not a row of its own"
    );
    assert_eq!(
        row_shape(&folded.rows),
        ["work swarm#0", "reply-3"],
        "the goal and the command share one activity group before the reply"
    );
}

#[test]
fn daemon_posts_complete_messages_and_decisions_without_leaking_worker_traffic() {
    let id = artisan_api::ProjectId::scratch().conversation();
    let (mut view, _) = ThreadView::open(id.clone());
    let turn = "work";
    let mut commentary = reply_in(turn, 2);
    commentary.kind = ItemKind::AssistantMessage {
        text: "Reading the repository".into(),
        phase: artisan_api::Phase::Commentary,
    };
    let mut reply = reply_in(turn, 7);
    reply.status = Status::Running;
    reply.thread_id = id.clone();
    for mut item in [
        prompt_in(turn, 1),
        commentary,
        tool_in(turn, 3, Status::Done),
        report_in(turn, 4),
        reply_in(turn, 5),
        tool_in(turn, 6, Status::AwaitingUser),
        reply.clone(),
    ] {
        item.thread_id = id.clone();
        assert!(view.apply_item(item, None));
    }
    assert_eq!(
        row_shape(&fold(&view, None, None).rows),
        ["prompt-1", "reply-5", "tool-6"]
    );
    reply.status = Status::Done;
    reply.seq = 8;
    assert!(view.apply_item(reply, None));
    assert_eq!(
        row_shape(&fold(&view, None, None).rows),
        ["prompt-1", "reply-5", "tool-6", "reply-7"]
    );
}

#[test]
fn a_daemon_chat_shows_the_acknowledgement_and_correction_while_the_reply_is_in_flight() {
    let chat = artisan_api::ProjectId::scratch().conversation();
    let (mut view, _) = ThreadView::open(chat.clone());
    let mut thinking = reply_in("task", 4);
    let ItemKind::AssistantMessage { phase, .. } = &mut thinking.kind else {
        unreachable!()
    };
    *phase = artisan_api::Phase::Commentary;
    let mut correction = prompt_in("task", 6);
    let ItemKind::UserMessage { steer, .. } = &mut correction.kind else {
        unreachable!()
    };
    *steer = true;
    let mut reply = reply_in("task", 7);
    reply.thread_id = chat.clone();
    reply.status = Status::Running;
    for mut item in [
        prompt_in("task", 1),
        reply_in("task", 2),
        tool_in("task", 3, Status::Done),
        thinking,
        report_in("task", 5),
        correction,
        reply.clone(),
    ] {
        item.thread_id = chat.clone();
        assert!(view.apply_item(item, None));
    }
    let mut live = run("task", RunStatus::Running, 1_000, false);
    live.thread_id = chat;
    assert_eq!(
        row_shape(&fold(&view, Some(&live), None).rows),
        ["prompt-1", "reply-2", "prompt-6", "status task"]
    );
    reply.seq += 1;
    reply.status = Status::Done;
    assert!(view.apply_item(reply, None));
    assert_eq!(
        row_shape(&fold(&view, None, None).rows),
        ["prompt-1", "reply-2", "prompt-6", "reply-7"]
    );
}

#[test]
fn a_server_warning_sits_above_its_turn_instead_of_splitting_the_work() {
    use artisan_api::{McpServerIssue, McpServerOrigin, McpServerProblem, NoticeKind};

    let asked = Item {
        kind: test_support::items::user_message("Check every result."),
        ..reply_in("a", 1)
    };
    let warning = Item {
        kind: ItemKind::Notice {
            kind: NoticeKind::McpServers {
                servers: vec![McpServerIssue {
                    name: "linear".into(),
                    origin: McpServerOrigin::Artisan,
                    problem: McpServerProblem::NeedsSignIn,
                }],
            },
            text: String::new().into(),
        },
        ..reply_in("a", 2)
    };
    let step = tool_in("a", 3, Status::Done);
    for opening in [Some(asked), None] {
        let (mut view, _) = ThreadView::open(ThreadId("thread".into()));
        for item in opening.into_iter().chain([warning.clone(), step.clone()]) {
            assert!(view.apply_item(item, None));
        }
        let rows = fold(&view, None, None).rows;
        assert!(
            matches!(
                rows.as_slice(),
                [.., Row::Notice(id, _), Row::Work { segment: 0, members, .. }]
                    if *id == warning.id && members.entries() == std::slice::from_ref(&step.id)
            ),
            "{rows:?}"
        );
    }
}

#[test]
fn background_work_keeps_only_the_current_turn_open() {
    let latest = run_with("last", RunStatus::Done, 41_000, 51_000, None);
    let (mut view, _) = ThreadView::open(ThreadId::from("thread"));
    for (position, run) in [
        (1, run_with("first", RunStatus::Done, 1_000, 11_000, None)),
        (
            4,
            run_with("second", RunStatus::Cancelled, 21_000, 31_000, None),
        ),
        (7, latest.clone()),
    ] {
        let name = run.id.as_str();
        assert!(view.apply_item(prompt_in(name, position), None));
        assert!(view.apply_item(tool_in(name, position + 1, Status::Done), None));
        assert!(view.apply_item(reply_in(name, position + 2), None));
        view.remember_run(run);
    }
    view.set_background_work(true);
    let titles = |latest: Option<&Run>| {
        let folded = fold(&view, latest, None);
        ["first", "second", "last"].map(|name| {
            let summary = &folded.runs[&RunId::from(name)];
            crate::conversation::phase::section_title(summary.phase, summary.worked, 10_000)
        })
    };
    assert_eq!(
        titles(Some(&latest)),
        ["Worked for 10s", "Stopped after 10s", "Working for 10s"]
    );
    assert_eq!(
        titles(None),
        ["Worked for 10s", "Stopped after 10s", "Worked for 10s"]
    );
}
