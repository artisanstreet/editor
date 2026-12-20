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
        let row = line(item, &HashMap::new());
        assert_eq!(row.verb, "Called");
        assert_eq!(row.object, "Artisan › Read computers");
    }
    assert_eq!(
        super::chain_clause(items.iter().filter_map(super::category)),
        "Made 4 tool calls"
    );
    for item in &mut items {
        item.status = Status::Running;
    }
    assert_eq!(
        super::doing(&[&items[0]], &HashMap::new()).as_deref(),
        Some("Calling Artisan › Read computers")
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
fn artisan_tools_read_as_words_under_current_and_older_names_while_other_servers_keep_theirs() {
    for (server, tool, expected) in [
        ("artisan", "list_threads", "Artisan › Read threads"),
        ("artisan", "thread_list", "Artisan › Read threads"),
        ("artisan", "agent_message", "Artisan › Message agent"),
        ("artisan", "list_mcp_servers", "Artisan › Read MCP servers"),
        ("artisan_browser", "snapshot", "Artisan Browser › Read page"),
        ("artisan", "browser_snapshot", "Artisan Browser › Read page"),
        ("linear", "list_threads", "Linear › list_threads"),
        ("linear", "recall", "Linear › recall"),
    ] {
        let row = line(&mcp(server, tool, None), &HashMap::new());
        assert_eq!(
            (row.verb.as_str(), row.object.as_str()),
            ("Called", expected)
        );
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
    let rows: Vec<String> = items
        .iter()
        .map(|item| {
            let row = line(item, &HashMap::new());
            format!("{} {}", row.verb, row.object)
        })
        .collect();
    assert_eq!(
        rows,
        [
            "Checked memory",
            "Read memory no-interpuncts",
            "Read memories mac-mini, taste",
            "Made memory tool-labels",
            "Forgot a memory",
        ]
    );
    let clause = |items: &[Item]| super::chain_clause(items.iter().filter_map(super::category));
    assert_eq!(
        clause(&items),
        "Checked memory, read 3 memories, made a memory, forgot a memory"
    );
    assert_eq!(clause(&items[1..2]), "Read a memory");
}

#[test]
fn loaded_artisan_tools_read_as_words() {
    let item = call(
        ToolKind::Other {
            name: "ToolSearch".into(),
            input: Some(
                r#"{"query":"select:mcp__artisan__list_threads,mcp__linear__get_issue,Monitor"}"#
                    .into(),
            ),
        },
        None,
    );
    let row = line(&item, &HashMap::new());
    assert_eq!(row.verb, "Loaded");
    assert_eq!(row.object, "Read threads, get_issue, Monitor");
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
