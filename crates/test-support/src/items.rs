use artisan_api::{
    AgentAction, Approval, ApprovalRequest, BlobHash, Collection, CollectionRef, ContentRef,
    CreateProject, CreateThread, Decision, EngineConfig, EngineId, ErrorKind, FileChange, FileOp,
    Item, ItemId, ItemKind, MessageDirection, NoticeKind, Output, Phase, PlanStep, ProjectId,
    Question, Run, RunId, RunStatus, SearchMode, Seq, Status, StepStatus, TextContent, ThreadId,
    ToolBody, ToolKind, Usage, now,
};

pub fn project_thread(path: &str, engine: EngineId) -> (CreateProject, CreateThread) {
    let project = CreateProject {
        id: ProjectId::new(),
        path: path.into(),
        name: None,
    };
    let thread = CreateThread {
        id: ThreadId::new(),
        project_id: project.id.clone(),
        config: EngineConfig::new(engine),
        title: None,
        parent_thread_id: None,
        spawned_by: None,
    };
    (project, thread)
}

pub fn claude_run(thread: &ThreadId, status: RunStatus) -> Run {
    Run {
        config: None,
        id: RunId::new(),
        thread_id: thread.clone(),
        engine: EngineId::Claude,
        model: None,
        input_cutoff: 0,
        state: artisan_api::RunOutcome::of(status).map_or(
            artisan_api::RunState::Running,
            |outcome| artisan_api::RunState::Finished {
                outcome,
                error: None,
                ended_at: now(),
            },
        ),
        usage: Usage::default(),
        session_id: None,
        seq: 0,
        started_at: now(),
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

pub fn item(id: impl Into<ItemId>, thread: impl Into<ThreadId>, seq: Seq, kind: ItemKind) -> Item {
    Item {
        id: id.into(),
        thread_id: thread.into(),
        position: seq,
        seq,
        run_id: None,
        parent_id: None,
        status: Status::Done,
        created_at: 0,
        updated_at: 0,
        kind,
    }
}

pub fn assistant_reply(text: impl Into<String>) -> ItemKind {
    ItemKind::AssistantMessage {
        text: TextContent::Inline(text.into()),
        phase: Phase::Final,
    }
}

pub fn user_message(text: impl Into<String>) -> ItemKind {
    ItemKind::UserMessage {
        text: TextContent::Inline(text.into()),
        images: Vec::new(),
        steer: false,
        from_agent: None,
        sender: None,
    }
}

pub fn successful_shell(command: &str) -> ItemKind {
    ItemKind::Tool {
        tool: ToolKind::Shell {
            command: command.into(),
            cwd: None,
            background: false,
            watch: false,
        },
        title: None,
        output: None,
        exit_code: Some(0),
        approval: None,
    }
}

pub fn read_tool(path: impl Into<String>) -> ItemKind {
    ItemKind::Tool {
        tool: ToolKind::Read {
            path: path.into(),
            range: None,
        },
        title: None,
        output: None,
        exit_code: None,
        approval: None,
    }
}

fn tool(tool: ToolKind, title: Option<&str>) -> ItemKind {
    ItemKind::Tool {
        tool,
        title: title.map(str::to_owned),
        output: Some(Output {
            text: "line one\nline two\n".into(),
            omitted_bytes: 7,
        }),
        exit_code: Some(1),
        approval: None,
    }
}

fn stored(text: &str) -> TextContent {
    TextContent::Stored(ContentRef::from_text(text))
}

fn shell(command: impl Into<ToolBody>) -> ToolKind {
    ToolKind::Shell {
        command: command.into(),
        cwd: Some("/project".into()),
        background: false,
        watch: false,
    }
}

fn edit(changes: Vec<FileChange>) -> ToolKind {
    ToolKind::Edit {
        changes: changes.into(),
    }
}

fn change(path: &str, op: FileOp) -> FileChange {
    FileChange {
        path: path.into(),
        op,
        diff: Some("@@ -1 +1 @@\n-old\n+new\n".into()),
    }
}

fn mcp(server: &str, tool: &str, input: impl Into<ToolBody>) -> ToolKind {
    ToolKind::Mcp {
        server: server.into(),
        tool: tool.into(),
        input: Some(input.into()),
    }
}

fn other(name: &str, input: impl Into<ToolBody>) -> ToolKind {
    ToolKind::Other {
        name: name.into(),
        input: Some(input.into()),
    }
}

fn search(mode: SearchMode) -> ToolKind {
    ToolKind::Search {
        pattern: "fn main".into(),
        path: Some("src".into()),
        mode,
    }
}

fn message(direction: MessageDirection, summary: Option<&str>) -> ToolKind {
    ToolKind::AgentMessage {
        recipient: "main".into(),
        target: Some("agent".into()),
        summary: summary.map(str::to_owned),
        text: "The build passes.\nNothing else changed.".into(),
        direction,
    }
}

fn agents(action: AgentAction) -> ToolKind {
    ToolKind::Agents {
        action,
        addresses: vec!["a".into(), "b".into()],
        targets: vec!["agent".into()],
    }
}

fn large_input(key: &str) -> ToolBody {
    stored(&format!(r#"{{"{key}":"{}"}}"#, "x".repeat(20_000))).into()
}

fn workspace_tools() -> Vec<ToolKind> {
    vec![
        shell("cargo test"),
        shell("\n  \ncargo test -p forge-store\ncargo clippy\n"),
        shell("#\r\n# # Build it\r\nmake all\r\n"),
        shell(" \n\n"),
        shell(stored("cat <<END\nbig\nEND")),
        ToolKind::Shell {
            command: "tail -f log\nwait".into(),
            cwd: None,
            background: true,
            watch: true,
        },
        ToolKind::Read {
            path: "src/main.rs".into(),
            range: Some((3, 9)),
        },
        ToolKind::Read {
            path: "shot.PNG".into(),
            range: None,
        },
        ToolKind::ViewImage {
            path: "shot.png".into(),
        },
        edit(Vec::new()),
        edit(vec![change("a.rs", FileOp::Add)]),
        edit(vec![change("a.rs", FileOp::Delete)]),
        edit(vec![change(
            "b.rs",
            FileOp::Move {
                from: "a.rs".into(),
            },
        )]),
        edit(vec![
            change("a.rs", FileOp::Modify),
            change("b.rs", FileOp::Add),
            FileChange {
                path: "c.rs".into(),
                op: FileOp::Modify,
                diff: Some(stored("+c\n").into()),
            },
        ]),
        ToolKind::Edit {
            changes: Collection::Stored(CollectionRef {
                source: ContentRef::from_text("records"),
                count: 90,
            }),
        },
        search(SearchMode::Grep),
        search(SearchMode::Glob),
        search(SearchMode::List),
        ToolKind::WebFetch {
            url: "https://example.com/page".into(),
        },
        ToolKind::WebSearch {
            query: "sqlite pages".into(),
        },
        message(MessageDirection::Sent, None),
        message(MessageDirection::Received, None),
        message(MessageDirection::Report, None),
        message(MessageDirection::Report, Some("Done")),
        agents(AgentAction::List),
        agents(AgentAction::Wait),
        agents(AgentAction::Stop),
    ]
}

fn tools_with_input() -> Vec<ToolKind> {
    vec![
        mcp("artisan", "recall", "{}"),
        mcp(
            "artisan",
            "recall",
            r#"{"names":["one","two"],"extra":[1,2]}"#,
        ),
        mcp("artisan", "recall", r#"{"names":[1]}"#),
        mcp("artisan", "recall", "not json"),
        mcp("artisan", "recall", large_input("names")),
        mcp(
            "artisan",
            "remember",
            r#"{"name":"tool-labels","body":"a long memory"}"#,
        ),
        mcp("artisan", "remember", r#"{"body":"a long memory"}"#),
        mcp("artisan", "forget", r#"{"name":"tool-labels"}"#),
        mcp("artisan", "list_threads", r#"{"query":"budget"}"#),
        mcp("artisan", "browser_click", r#"{"ref":"e12"}"#),
        mcp("artisan_browser", "snapshot", r#"{"tab":"t1"}"#),
        mcp("computer", "screenshot", "{}"),
        mcp("claude_ai_github", "create_issue", r#"{"title":"Bug"}"#),
        mcp("linear", "recall", r#"{"names":["one"]}"#),
        ToolKind::Mcp {
            server: "artisan".into(),
            tool: "forget".into(),
            input: None,
        },
        ToolKind::Workflow {
            name: Some("review\nand fix".into()),
            input: Some(r#"{"script":"export default 1"}"#.into()),
            progress: None,
        },
        other("ToolSearch", r#"{"query":"notebook","max_results":5}"#),
        other("ToolSearch", r#"{"query":"select:Read,Edit"}"#),
        other("ToolSearch", r#"{"query":"  "}"#),
        other("ToolSearch", r#"{"max_results":5}"#),
        other("ToolSearch", large_input("query")),
        other("mcp__artisan__recall", r#"{"names":["one"]}"#),
        other("mcp_artisan_remember", r#"{"name":"one","body":"two"}"#),
        other("mcp__linear__list_issues", r#"{"team":"core"}"#),
        other("Sleep", r#"{"seconds":5}"#),
        other("tool", r#"{"anything":1}"#),
    ]
}

fn wrapped_calls() -> Vec<ItemKind> {
    let title = Some("MCP Tool recall");
    let mut calls: Vec<ItemKind> = [
        r#"{"ServerName":"artisan","ToolName":"recall","Arguments":{"names":["one"],"x":1}}"#,
        r#"{"server_name":"artisan","tool_name":"remember","arguments":{"name":"n","body":"b"}}"#,
        r#"{"serverName":" linear ","toolName":" list_issues ","arguments":{"team":"core"}}"#,
        r#"{"server":"artisan","arguments":{"names":["one"]}}"#,
        r#"{"server":"artisan","tool":"recall","arguments":null}"#,
        r#"{"server":"artisan","ServerName":"linear","tool":"recall"}"#,
        r#"{"server":7}"#,
        "not json",
    ]
    .map(|input| tool(other("call_mcp_tool", input), title))
    .into();
    calls.push(tool(other("CallMcpTool", large_input("ToolName")), title));
    calls.push(tool(other("tool", "{}"), Some("## Clean up\nthe cache")));
    calls.push(tool(shell("make\nmake test"), Some("Build and test")));
    calls
}

fn messages() -> Vec<ItemKind> {
    vec![
        user_message("Fix the build"),
        ItemKind::UserMessage {
            text: "The agent is done".into(),
            images: Vec::new(),
            steer: false,
            from_agent: Some("agent".into()),
            sender: None,
        },
        assistant_reply("Done."),
        ItemKind::Agent {
            name: None,
            description: "Map the popups\nand list them".into(),
            prompt: Some("Map every popup".into()),
            agent_id: None,
            context_used: None,
            model: None,
            background: true,
            result: Some("Six popups".into()),
            label: None,
            engine: None,
            thread: None,
            machine: None,
        },
        ItemKind::Question {
            blocking: true,
            questions: vec![Question {
                id: "scope".into(),
                header: None,
                text: "Which part first?".into(),
                multi_select: false,
                options: Vec::new().into(),
            }]
            .into(),
            answers: None,
            answer_text: None,
        },
        ItemKind::Plan {
            steps: vec![PlanStep {
                text: "Read the code".into(),
                status: StepStatus::Done,
            }]
            .into(),
            proposal: Some("Rewrite it".into()),
            approval: None,
        },
        ItemKind::Image {
            blob: BlobHash("a".repeat(64)),
            caption: Some("The result".into()),
            source: artisan_api::ImageSource::Reply,
        },
        ItemKind::Compaction {
            summary: Some("So far".into()),
            tokens_before: Some(9),
            tokens_after: Some(1),
            switch: None,
        },
        ItemKind::Notice {
            kind: NoticeKind::Goal {
                state: "complete".into(),
            },
            text: "Fix every cut corner".into(),
        },
        ItemKind::Notice {
            kind: NoticeKind::Info,
            text: "The engine restarted".into(),
        },
        ItemKind::Error {
            kind: ErrorKind::Execution,
            message: "The engine stopped".into(),
            retryable: true,
        },
    ]
}

pub fn command_approval(command: &str, decision: Option<Decision>) -> ItemKind {
    ItemKind::Tool {
        tool: shell(command),
        title: None,
        output: Some(Output::from_text("waiting\n")),
        exit_code: None,
        approval: Some(Approval {
            request: ApprovalRequest::Command {
                command: command.into(),
                cwd: Some("/project".into()),
            },
            reason: Some("It writes outside the project".into()),
            options: vec![Decision::AllowOnce, Decision::DenyOnce],
            decision,
        }),
    }
}

pub fn every_kind() -> impl Iterator<Item = Item> {
    let approval = |decision| command_approval("rm -r build\nmake", decision);
    workspace_tools()
        .into_iter()
        .chain(tools_with_input())
        .map(|kind| tool(kind, None))
        .chain(wrapped_calls())
        .chain(messages())
        .flat_map(|kind| [(Status::Running, kind.clone()), (Status::Failed, kind)])
        .chain([
            (Status::AwaitingUser, approval(None)),
            (Status::AwaitingUser, approval(Some(Decision::AllowOnce))),
            (Status::Running, approval(None)),
            (Status::Done, approval(Some(Decision::AllowOnce))),
            (Status::Declined, approval(Some(Decision::DenyOnce))),
        ])
        .zip(1..)
        .map(|((status, kind), seq)| Item {
            status,
            ..item(format!("item-{seq}"), "thread", seq, kind)
        })
}
