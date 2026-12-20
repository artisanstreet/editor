use super::line;
use artisan_api::{
    Collection, CollectionRef, ContentId, ContentRef, Item, ItemId, ItemKind, Status, ThreadId,
    ToolKind,
};
use std::collections::HashMap;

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
    let object = |count| line(&stored_edit(count), &HashMap::new()).object;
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

#[test]
fn repeated_calls_across_engine_formats_count_together_and_keep_the_tool_identifier() {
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
    ];
    for item in &items {
        let row = line(item, &HashMap::new());
        assert_eq!(row.verb, "Called");
        assert_eq!(row.object, "Artisan › list_hosts");
    }
    assert_eq!(
        super::chain_clause(items.iter().filter_map(super::category)),
        "Made 3 tool calls"
    );
    for item in &mut items {
        item.status = Status::Running;
    }
    assert_eq!(
        super::doing(&[&items[0]], &HashMap::new()).as_deref(),
        Some("Calling Artisan › list_hosts")
    );
    assert_eq!(
        super::doing(&items.iter().collect::<Vec<_>>(), &HashMap::new()).as_deref(),
        Some("Making 3 tool calls")
    );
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
        assert_eq!(line(&item, &HashMap::new()).object, "recall");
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
        assert_eq!(line(&item, &HashMap::new()).object, expected);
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
        super::chain_clause(items.iter().filter_map(super::category)),
        "Set a goal, ran a command, delegated 2 tasks"
    );
    let row = line(&goal, &HashMap::new());
    assert_eq!(
        (row.verb.as_str(), row.object.as_str()),
        ("Set", "Fix every cut corner")
    );
}
