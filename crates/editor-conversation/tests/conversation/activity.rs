use super::Line;
use crate::conversation::content::SourceField;
use artisan_api::{
    Collection, CollectionRef, ContentId, ContentRef, Item, ItemId, ItemKind, Status, ThreadId,
    ToolKind,
};
use std::collections::HashMap;

fn line(item: &Item) -> Line {
    let ItemKind::Tool { tool, title, .. } = &item.kind else {
        unreachable!("only tool calls are described")
    };
    super::line(tool, title.as_deref(), &HashMap::new())
}

fn sentence(item: &Item) -> String {
    let Line { verb, object, .. } = line(item);
    format!("{verb} {object}")
}

fn stored_edit(count: u64) -> Item {
    Item {
        id: ItemId("edit".into()),
        thread_id: ThreadId("thread".into()),
        position: 1,
        seq: 1,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind: ItemKind::Tool {
            tool: ToolKind::Edit {
                changes: Collection::Stored(CollectionRef {
                    source: ContentRef {
                        id: ContentId("a".repeat(64)),
                        bytes: 100,
                        lines: 2,
                    },
                    count,
                }),
            },
            title: None,
            output: None,
            exit_code: None,
            approval: None,
        },
    }
}

#[test]
fn an_edit_stored_apart_counts_its_files_in_singular_and_plural() {
    let object = |count| line(&stored_edit(count)).object;
    assert_eq!(object(1), "1 file");
    assert_eq!(object(3), "3 files");
}

fn call(tool: ToolKind, title: Option<&str>) -> Item {
    test_support::items::item(
        "call",
        "thread",
        1,
        ItemKind::Tool {
            tool,
            title: title.map(str::to_owned),
            output: None,
            exit_code: None,
            approval: None,
        },
    )
}

fn clause(items: &[Item]) -> String {
    let steps: Vec<super::Step> = items
        .iter()
        .filter_map(|item| {
            super::Step::of(item, |id| {
                (id.as_str() == "agent").then(|| "Ada".to_owned())
            })
        })
        .collect();
    super::chain_clause(&steps)
}

#[test]
fn repeated_calls_across_engine_formats_count_together_and_read_as_words() {
    let mut items = [
        call(
            ToolKind::Mcp {
                server: "artisan".into(),
                tool: "list_hosts".into(),
                input: None,
            },
            None,
        ),
        call(
            ToolKind::Other {
                name: "call_mcp_tool".into(),
                input: Some(r#"{"ServerName":"artisan","ToolName":"list_hosts"}"#.into()),
            },
            Some("MCP Tool list_hosts"),
        ),
        call(
            ToolKind::Other {
                name: "mcp__artisan__list_hosts".into(),
                input: None,
            },
            None,
        ),
        call(
            ToolKind::Other {
                name: "mcp_artisan_list_hosts".into(),
                input: Some(r#"{"toolSummary":"List computers"}"#.into()),
            },
            Some("Run mcp_artisan_list_hosts"),
        ),
    ];
    for item in &items {
        assert_eq!(sentence(item), "Reading computers");
    }
    assert_eq!(clause(&items), "Made 4 tool calls");
    for item in &mut items {
        item.status = Status::Running;
    }
    assert_eq!(
        super::doing(&[&items[0]], &HashMap::new()).as_deref(),
        Some("Reading computers")
    );
    assert_eq!(
        super::doing(&items.iter().collect::<Vec<_>>(), &HashMap::new()).as_deref(),
        Some("Making 4 tool calls")
    );
}

fn mcp(server: &str, tool: &str, input: Option<&str>) -> Item {
    call(
        ToolKind::Mcp {
            server: server.into(),
            tool: tool.into(),
            input: input.map(Into::into),
        },
        None,
    )
}

#[test]
fn artisan_tools_read_as_sentences_under_current_and_older_names_while_other_servers_keep_theirs() {
    for (server, tool, expected) in [
        ("artisan", "list_threads", "Reading threads"),
        ("artisan", "thread_list", "Reading threads"),
        ("artisan", "agent_message", "Messaging agent"),
        ("artisan", "remove_mcp_server", "Removing MCP server"),
        ("artisan", "wait_for_agents", "Waiting for agents"),
        ("artisan_browser", "snapshot", "Reading the page"),
        ("artisan", "browser_snapshot", "Reading the page"),
        ("computer", "look", "Looking at a window"),
        ("computer", "act", "Using an app"),
        ("linear", "list_threads", "Calling list_threads in Linear"),
        ("linear", "recall", "Calling recall in Linear"),
    ] {
        assert_eq!(sentence(&mcp(server, tool, None)), expected);
    }
}

#[test]
fn memory_calls_name_their_memories_and_count_each_one_read() {
    let items = [
        mcp("artisan", "recall", Some("{}")),
        mcp("artisan", "recall", Some(r#"{"names":["no-interpuncts"]}"#)),
        call(
            ToolKind::Other {
                name: "call_mcp_tool".into(),
                input: Some(
                    r#"{"Arguments":{"names":["mac-mini","taste"]},"ServerName":"artisan","ToolName":"recall"}"#
                        .into(),
                ),
            },
            Some("MCP Tool recall"),
        ),
        mcp(
            "artisan",
            "remember",
            Some(r#"{"name":"tool-labels","body":"b"}"#),
        ),
        mcp("artisan", "forget", None),
    ];
    assert_eq!(
        items.iter().map(sentence).collect::<Vec<_>>(),
        [
            "Checking memory",
            "Reading memory no-interpuncts",
            "Reading memories mac-mini, taste",
            "Making memory tool-labels",
            "Forgetting a memory",
        ]
    );
    assert_eq!(
        clause(&items),
        "Checked memory, read 3 memories, made a memory, forgot a memory"
    );
    assert_eq!(clause(&items[1..2]), "Read a memory");
}

fn titled(tool: &str, title: &str) -> Item {
    call(
        ToolKind::Mcp {
            server: "artisan".into(),
            tool: tool.into(),
            input: None,
        },
        Some(title),
    )
}

#[test]
fn a_chain_names_the_one_agent_it_dealt_with_and_counts_several() {
    let spawned = |id: &str, name: &str| Item {
        id: ItemId(id.into()),
        kind: ItemKind::Agent {
            name: None,
            description: "Port the parser".into(),
            prompt: None,
            agent_id: None,
            context_used: None,
            model: None,
            background: true,
            result: None,
            label: Some(name.into()),
            engine: None,
            thread: None,
            machine: None,
        },
        ..stored_edit(1)
    };
    let spawn = mcp("artisan", "spawn_agent", None);
    for (items, expected) in [
        (vec![spawn.clone(), spawned("a", "Ada")], "Spawned Ada"),
        (
            vec![
                spawn.clone(),
                spawned("a", "Ada"),
                spawn.clone(),
                spawned("b", "Bo"),
                titled("message_agent", "Ada"),
                titled("message_agent", "Ada"),
                titled("wait_for_agents", "Ada, Bo"),
                titled("cancel_agent", "Bo"),
            ],
            "Spawned 2 agents, messaged Ada, waited for 2 agents, stopped Bo",
        ),
        (
            vec![titled("message_thread", "Fix the seam")],
            "Messaged \u{201c}Fix the seam\u{201d}",
        ),
        (
            vec![
                titled("message_thread", "Fix the seam"),
                titled("message_agent", "Ada"),
            ],
            "Messaged 2 threads",
        ),
        (
            vec![mcp("artisan", "message_thread", None)],
            "Messaged another thread",
        ),
        (vec![spawn], "Made a tool call"),
    ] {
        assert_eq!(clause(&items), expected);
    }
    let mut refused = titled("message_agent", "Ada");
    refused.status = Status::Failed;
    assert_eq!(clause(&[refused]), "Made a tool call");
}

#[test]
fn unqualified_calls_keep_the_tool_name_without_exposing_arguments_or_guessing_a_server() {
    for input in [None, Some("{".into()), Some(r#"{"args":"private"}"#.into())] {
        let item = call(
            ToolKind::Other {
                name: "call_mcp_tool".into(),
                input,
            },
            Some("MCP Tool recall"),
        );
        assert_eq!(line(&item).object, "recall");
    }
}

#[test]
fn deep_paths_keep_the_parent_filename_and_range_on_both_platforms() {
    for (path, expected) in [
        (
            "/home/user/.local/share/artisan-street/forge/data/engines/antigravity/settings.json",
            "…/antigravity/settings.json:3-9",
        ),
        (
            r"C:\Users\user\AppData\Local\Artisan Street\Forge\engines\config\résumé.toml",
            r"…\config\résumé.toml:3-9",
        ),
        ("src/main.rs", "src/main.rs:3-9"),
    ] {
        let item = call(
            ToolKind::Read {
                path: path.into(),
                range: Some((3, 9)),
            },
            None,
        );
        assert_eq!(line(&item).object, expected);
    }
}

#[test]
fn a_goal_reads_as_one_more_step_of_the_turn_s_activity() {
    let item = |id: &str, kind: ItemKind| Item {
        id: ItemId(id.into()),
        kind,
        ..stored_edit(1)
    };
    let agent = |id: &str| {
        item(
            id,
            ItemKind::Agent {
                name: None,
                description: "Map the popups".into(),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: true,
                result: None,
                label: None,
                engine: None,
                thread: None,
                machine: None,
            },
        )
    };
    let goal = item(
        "goal",
        ItemKind::Notice {
            kind: artisan_api::NoticeKind::Goal {
                state: "active".into(),
            },
            text: "Fix every cut corner\nfrom the audit".into(),
        },
    );
    let items = [
        goal.clone(),
        item(
            "command",
            ItemKind::Tool {
                tool: ToolKind::Shell {
                    command: "cargo test".into(),
                    cwd: None,
                    background: false,
                    watch: false,
                },
                title: None,
                output: None,
                exit_code: None,
                approval: None,
            },
        ),
        agent("a"),
        agent("b"),
    ];
    assert_eq!(
        clause(&items),
        "Set a goal, ran a command, spawned 2 agents"
    );
    assert_eq!(clause(&[goal]), "Set a goal");
}

#[test]
fn a_row_without_its_undrawn_bodies_reads_and_counts_like_the_whole_item() {
    let names = HashMap::from([(ItemId("agent".into()), "Ada".to_owned())]);
    for item in test_support::items::every_kind() {
        let row = item.for_transcript();
        let words = |item: &Item| match &item.kind {
            ItemKind::Tool { tool, title, .. } => Some(super::line(tool, title.as_deref(), &names)),
            ItemKind::UserMessage { .. }
            | ItemKind::AssistantMessage { .. }
            | ItemKind::Agent { .. }
            | ItemKind::Question { .. }
            | ItemKind::Plan { .. }
            | ItemKind::Image { .. }
            | ItemKind::Compaction { .. }
            | ItemKind::Notice { .. }
            | ItemKind::Error { .. } => None,
        };
        assert_eq!(words(&row), words(&item), "{item:?}");
        assert_eq!(super::category(&row), super::category(&item), "{item:?}");
        assert_eq!(
            clause(std::slice::from_ref(&row)),
            clause(std::slice::from_ref(&item)),
            "{item:?}"
        );
        assert_eq!(
            super::doing(&[&row], &names),
            super::doing(&[&item], &names),
            "{item:?}"
        );
        assert_eq!(super::agent_message(&row), super::agent_message(&item));
        if item.status == Status::AwaitingUser {
            for field in [
                SourceField::ApprovalCommand,
                SourceField::ApprovalDescription,
                SourceField::ApprovalReason,
            ] {
                assert_eq!(field.text(&row), field.text(&item), "{field:?} of {item:?}");
            }
        }
        assert_eq!(row.status, item.status);
        assert_eq!(row.folds_into_work(), item.folds_into_work());
        assert_eq!(row.holds_the_turn(), item.holds_the_turn());
    }
}

#[test]
fn a_goal_transition_keeps_both_verbs_alongside_counted_memory_reads() {
    use super::{
        ActivityCategory::{Goal, MemoryRead},
        GoalEvent,
    };
    assert_eq!(
        super::chain_clause(
            &[
                Goal(GoalEvent::Set),
                MemoryRead { memories: 1 },
                MemoryRead { memories: 2 },
                Goal(GoalEvent::Complete)
            ]
            .map(super::Step::Counted)
        ),
        "Set a goal, read 3 memories, completed the goal"
    );
    assert_eq!(
        super::chain_clause(
            &[Goal(GoalEvent::Paused), Goal(GoalEvent::Set)].map(super::Step::Counted)
        ),
        "Paused the goal, set a goal"
    );
}
