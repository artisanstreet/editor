use artisan_api::{
    Approval, ApprovalRequest, ContentRef, Decision, ElidedItem, FileChange, FileOp, Item,
    ItemKind, Output, Status, TextContent, ToolBody, ToolKind,
};

fn call(status: Status, tool: ToolKind, output: &str, approval: Option<Approval>) -> Item {
    Item {
        id: "call".into(),
        thread_id: "thread".into(),
        position: 4,
        seq: 9,
        run_id: Some("run".into()),
        parent_id: None,
        status,
        created_at: 1,
        updated_at: 2,
        kind: ItemKind::Tool {
            tool,
            title: Some("Title".into()),
            output: Some(Output {
                text: output.into(),
                omitted_bytes: 3,
            }),
            exit_code: Some(2),
            approval,
        },
    }
}

fn shell(command: &str) -> ToolKind {
    ToolKind::Shell {
        command: command.into(),
        cwd: Some("/project".into()),
        background: false,
        watch: false,
    }
}

fn encoded(item: &Item) -> String {
    serde_json::to_string(item).expect("an item always encodes")
}

#[test]
fn bodies_stored_before_elision_existed_read_and_write_the_same_bytes() {
    let reference = format!(r#"{{"id":"{}","bytes":20000,"lines":3}}"#, "a".repeat(64));
    for kind in [
        r#"{"type":"tool","tool":{"kind":"shell","command":"ls\n\"é\""},"output":{"text":"a\nb"}}"#.to_owned(),
        format!(r#"{{"type":"tool","tool":{{"kind":"shell","command":{reference}}},"output":{{"text":{reference},"omitted_bytes":4}},"exit_code":1}}"#),
        format!(r#"{{"type":"tool","tool":{{"kind":"edit","changes":[{{"path":"a","op":{{"op":"modify"}},"diff":"+a"}},{{"path":"b","op":{{"op":"add"}},"diff":{reference}}},{{"path":"c","op":{{"op":"delete"}}}}]}}}}"#),
        format!(r#"{{"type":"tool","tool":{{"kind":"mcp","server":"s","tool":"t","input":{reference}}}}}"#),
        r#"{"type":"tool","tool":{"kind":"other","name":"n","input":"{\"shown\":\"x\",\"bytes\":1}"}}"#.to_owned(),
        r#"{"type":"tool","tool":{"kind":"workflow","input":""}}"#.to_owned(),
    ] {
        let stored = format!(
            r#"{{"id":"i","thread_id":"t","position":1,"seq":1,"status":"done","created_at":0,"updated_at":0,"kind":{kind}}}"#
        );
        let item: Item = serde_json::from_str(&stored).unwrap();
        assert_eq!(item.require_full(), Ok(()));
        assert_eq!(encoded(&item), stored);
    }
}

#[test]
fn a_row_reads_back_as_elided_and_says_which_item_to_load() {
    let item = call(Status::Done, shell("make\nmake test"), "héllo", None);
    let row: Item = serde_json::from_str(&encoded(&item.for_transcript())).unwrap();
    assert_eq!(row, item.for_transcript());
    assert_eq!(row.for_transcript(), row);
    let ItemKind::Tool {
        tool: ToolKind::Shell { command, .. },
        output: Some(output),
        exit_code: Some(2),
        ..
    } = &row.kind
    else {
        panic!("the row lost its shell call: {row:?}")
    };
    assert_eq!(command.shown(), Some("make"));
    assert_eq!(command.byte_len(), 14);
    assert_eq!(output.text.shown(), Some(""));
    assert_eq!(output.text.byte_len(), 6);
    assert_eq!(output.omitted_bytes, 3);
    assert_eq!(output.text.full(), None);
    assert_eq!(
        row.require_full(),
        Err(ElidedItem {
            item: "call".into()
        })
    );
    assert_eq!(item.require_full(), Ok(()));
}

fn asked(request: ApprovalRequest, reason: &str, decision: Option<Decision>) -> Approval {
    Approval {
        request,
        reason: Some(reason.into()),
        options: vec![Decision::AllowOnce, Decision::DenyOnce],
        decision,
    }
}

fn command_request(command: &str) -> ApprovalRequest {
    ApprovalRequest::Command {
        command: command.into(),
        cwd: Some("/project".into()),
    }
}

#[test]
fn a_request_travels_whole_while_its_card_can_be_drawn_and_keeps_its_decision_after() {
    let item = |status, decision| {
        call(
            status,
            shell("rm a\nrm b"),
            "",
            Some(asked(
                command_request("rm a\nrm b"),
                "It deletes files",
                decision,
            )),
        )
    };
    for waiting in [
        item(Status::AwaitingUser, None),
        item(Status::AwaitingUser, Some(Decision::AllowOnce)),
        item(Status::Running, None),
    ] {
        assert_eq!(waiting.for_transcript(), waiting);
    }
    for (settled, expected) in [
        (
            item(Status::Done, Some(Decision::AllowOnce)),
            Some(Decision::AllowOnce),
        ),
        (
            item(Status::Running, Some(Decision::AllowOnce)),
            Some(Decision::AllowOnce),
        ),
        (
            item(Status::Declined, Some(Decision::DenyOnce)),
            Some(Decision::DenyOnce),
        ),
        (item(Status::Cancelled, None), None),
    ] {
        let row = settled.for_transcript();
        let ItemKind::Tool {
            approval: Some(approval),
            ..
        } = &row.kind
        else {
            panic!("the row lost its approval: {row:?}")
        };
        let ApprovalRequest::Command { command, .. } = &approval.request else {
            panic!("the row lost its request: {row:?}")
        };
        assert_eq!((command.shown(), command.byte_len()), (Some(""), 9));
        assert_eq!(approval.decision, expected);
    }
}

#[test]
fn reusing_a_command_row_follows_approval_visibility_across_status_changes() {
    let statuses = [
        Status::AwaitingUser,
        Status::Running,
        Status::Done,
        Status::Failed,
        Status::Declined,
        Status::Cancelled,
    ];
    for decision in [None, Some(Decision::AllowOnce), Some(Decision::DenyOnce)] {
        let items = statuses.map(|status| {
            call(
                status,
                shell("make\nmake test"),
                "building",
                Some(asked(
                    command_request("make\nmake test"),
                    "Writes files",
                    decision,
                )),
            )
        });
        for before in &items {
            for after in &items {
                assert_eq!(
                    after.can_reuse_transcript_kind(before),
                    before.transcript_view().kind == after.transcript_view().kind
                );
            }
        }
    }
}

#[test]
fn an_item_with_only_its_request_left_out_is_not_whole() {
    for (request, reason) in [
        (command_request("make"), ""),
        (
            ApprovalRequest::Action {
                description: "Use the browser".into(),
            },
            "",
        ),
        (ApprovalRequest::FileChange, "It writes outside the project"),
    ] {
        let read = ToolKind::Read {
            path: "a".into(),
            range: None,
        };
        let row = call(
            Status::Done,
            read,
            "",
            Some(asked(request, reason, Some(Decision::AllowOnce))),
        )
        .for_transcript();
        assert_eq!(
            row.require_full(),
            Err(ElidedItem {
                item: "call".into()
            }),
            "{row:?}"
        );
    }
}

#[test]
fn a_row_does_not_grow_with_what_it_leaves_out() {
    let calls = |filler: &str| -> Vec<Item> {
        let json = |name: &str| format!(r#"{{"name":"{name}","body":"{filler}"}}"#);
        [
            shell(&format!("make\n{filler}")),
            ToolKind::Edit {
                changes: vec![FileChange {
                    path: "a.rs".into(),
                    op: FileOp::Modify,
                    diff: Some(filler.into()),
                }]
                .into(),
            },
            ToolKind::Mcp {
                server: "linear".into(),
                tool: "create_issue".into(),
                input: Some(json("issue").into()),
            },
            ToolKind::Mcp {
                server: "artisan".into(),
                tool: "remember".into(),
                input: Some(json("memory").into()),
            },
            ToolKind::Other {
                name: "call_mcp_tool".into(),
                input: Some(
                    format!(
                        r#"{{"server":"artisan","tool":"remember","arguments":{}}}"#,
                        json("memory")
                    )
                    .into(),
                ),
            },
            ToolKind::Other {
                name: "Custom".into(),
                input: Some(filler.into()),
            },
            ToolKind::Workflow {
                name: Some("review".into()),
                input: Some(filler.into()),
                progress: None,
            },
        ]
        .map(|tool| call(Status::Done, tool, filler, None))
        .into_iter()
        .chain(
            [
                command_request(filler),
                ApprovalRequest::Action {
                    description: filler.into(),
                },
            ]
            .map(|request| {
                call(
                    Status::Done,
                    shell(&format!("make\n{filler}")),
                    filler,
                    Some(asked(request, filler, Some(Decision::AllowOnce))),
                )
            }),
        )
        .map(|item| item.for_transcript())
        .collect()
    };
    let short = calls(&"q".repeat(1_000));
    let long = calls(&"q".repeat(9_000));
    for (short, long) in short.iter().zip(&long) {
        let row = encoded(long);
        assert_eq!(encoded(short).len(), row.len(), "{row}");
        assert!(!row.contains("qq"), "{row}");
    }
}

#[test]
fn a_command_stored_apart_keeps_its_reference_because_its_first_line_is_unknown() {
    let source = ContentRef::from_text("make\nmake test");
    let command = ToolBody::Full(TextContent::Stored(source.clone()));
    let item = call(
        Status::Done,
        ToolKind::Shell {
            command: command.clone(),
            cwd: None,
            background: false,
            watch: false,
        },
        "",
        None,
    );
    let row = item.for_transcript();
    let ItemKind::Tool {
        tool: ToolKind::Shell { command: kept, .. },
        ..
    } = &row.kind
    else {
        panic!("the row lost its shell call: {row:?}")
    };
    assert_eq!(kept, &command);
    assert_eq!(kept.byte_len(), source.bytes);
}
