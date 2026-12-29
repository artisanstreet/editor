use crate::conversation::controller::Conversation;
use crate::conversation::view::factory::realize::harness::{Transcript, deliver};
use crate::conversation::view::{COLUMN_MAX, GUTTER};
use artisan_api::{
    Approval, ApprovalRequest, BlobHash, Collection, Decision, EngineId, ErrorKind, Event, Item,
    ItemKind, Question, QuestionAnswer, Run, RunId, RunState, Status, TextContent, ThreadId, Usage,
};
use editor_core::{Core, CoreEvent, HostEvent, Screen};
use test_support::editor::core::StubbedHost;
use test_support::editor::forge::empty_state;
use test_support::items::{item, read_tool};

const VIEWPORT: f32 = 900.0;
const COMMAND: &str = "cargo test --package editor-conversation --lib -- conversation::view::factory::realize::tests --exact --nocapture --test-threads=1";
const CWD: &str = "in /home/sander/projects/artisanstreet/editor/crates/editor-conversation/src/conversation/view/factory/a-directory-name-without-any-spaces-that-keeps-going";
const REASON: &str = "The command runs the conversation tests against the shared target directory, which needs write access outside the sandbox the engine was started with today.";
const LIMIT: &str = "You've hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at Dec 6th, 2026 2:18 AM.";

struct Shown {
    core: Core,
    conversation: Conversation,
    _directory: tempfile::TempDir,
    transcript: Transcript,
}

fn run(thread: &ThreadId) -> Run {
    Run {
        config: None,
        id: RunId("bounded-run".into()),
        thread_id: thread.clone(),
        engine: EngineId::Codex,
        model: None,
        input_cutoff: 0,
        state: RunState::Running,
        usage: Usage::default(),
        session_id: None,
        seq: 1,
        started_at: 0,
        continuation: None,
        seat: artisan_api::Seat::Primary,
    }
}

fn show(shown: Item) -> Shown {
    let StubbedHost {
        mut core,
        forge,
        host,
        directory,
    } = StubbedHost::start(empty_state(), axum::Router::new());
    let thread = ThreadId("bounded-thread".into());
    core.navigate(Screen::Thread {
        host: host.clone(),
        thread: thread.clone(),
    });
    let mut conversation = Conversation::new(&core);
    conversation.open_thread(&mut core, host, thread.clone());
    let mut transcript = Transcript::open(&conversation, &core);
    forge.publish(Event::Run { run: run(&thread) });
    let id = shown.id.clone();
    forge.publish(Event::Item { item: shown });
    deliver(
        &mut core,
        &mut conversation,
        "the shown item",
        |event| matches!(event, CoreEvent::Host { event: HostEvent::Item(item), .. } if item.id == id),
    );
    transcript.render(&mut conversation, &core);
    Shown {
        core,
        conversation,
        _directory: directory,
        transcript,
    }
}

fn assert_wraps_inside_the_column(shown: &Shown, text: &str) {
    let right = f32::midpoint(VIEWPORT, COLUMN_MAX.min(VIEWPORT)) - GUTTER.px();
    let bounds = shown.transcript.text_bounds(text);
    assert!(!bounds.is_empty(), "{text:?} is shown");
    for rect in bounds {
        assert!(
            rect.x + rect.w <= right + 0.5,
            "{text:?} ends at {} but the column ends at {right}",
            rect.x + rect.w
        );
        assert!(
            rect.h > 30.0,
            "{text:?} is one {} px line, so it was laid out past the column",
            rect.h
        );
    }
}

#[test]
fn error_details_can_be_revealed_and_hidden_without_leaking_into_the_transcript() {
    let mut error = item(
        "limit",
        "bounded-thread",
        2,
        ItemKind::Error {
            kind: ErrorKind::Api,
            message: TextContent::Inline(LIMIT.into()),
            retryable: false,
        },
    );
    error.run_id = Some(RunId("bounded-run".into()));
    let mut shown = show(error);
    assert!(
        shown.transcript.text_bounds(LIMIT).is_empty(),
        "collapsed diagnostics must stay hidden"
    );
    let icon_width = |shown: &Shown| {
        shown
            .transcript
            .selector_bounds("status-card-icon")
            .expect("the error icon is visible")
            .w
    };
    let collapsed_width = icon_width(&shown);
    for expanded in [true, false] {
        let mut actions = shown.transcript.click("failure-details-limit");
        assert_eq!(actions.len(), 1, "a click should toggle exactly once");
        let action =
            crate::conversation::adapter::ScopedAction::new(&shown.conversation, actions.remove(0))
                .expect("the error belongs to the open conversation");
        assert!(
            action.dispatch(
                &mut shown.conversation,
                &mut crate::conversation::stored::StoredConversation::default(),
                &shown.core,
                true,
                web_time::Instant::now(),
            ),
            "the scoped toggle should update the error"
        );
        shown
            .transcript
            .render(&mut shown.conversation, &shown.core);
        assert!((icon_width(&shown) - collapsed_width).abs() < 0.5);
        if expanded {
            assert_wraps_inside_the_column(&shown, LIMIT);
        } else {
            assert!(
                shown.transcript.text_bounds(LIMIT).is_empty(),
                "collapsed diagnostics must stay hidden"
            );
        }
    }
}

#[test]
fn a_usage_limit_cannot_be_expanded() {
    let mut limit = item(
        "limit",
        "bounded-thread",
        2,
        ItemKind::Error {
            kind: ErrorKind::UsageLimit { resets_at: None },
            message: TextContent::Inline(LIMIT.into()),
            retryable: false,
        },
    );
    limit.run_id = Some(RunId("bounded-run".into()));
    let shown = show(limit);
    assert!(
        shown
            .transcript
            .texts()
            .join(" ")
            .contains("Usage limit reached")
    );
    assert!(!shown.transcript.shows_key("failure-details-limit"));
}

#[test]
fn a_long_approval_request_wraps_inside_the_column() {
    let mut asked = item("asked", "bounded-thread", 2, read_tool("src/main.rs"));
    asked.status = Status::AwaitingUser;
    asked.run_id = Some(RunId("bounded-run".into()));
    if let ItemKind::Tool { approval, .. } = &mut asked.kind {
        *approval = Some(Approval {
            request: ApprovalRequest::Command {
                command: COMMAND.into(),
                cwd: Some(CWD.trim_start_matches("in ").into()),
            },
            reason: Some(REASON.into()),
            options: vec![Decision::AllowOnce, Decision::DenyOnce],
            decision: None,
        });
    }
    let shown = show(asked);
    for text in [COMMAND, CWD, REASON] {
        assert_wraps_inside_the_column(&shown, text);
    }
}

#[test]
fn sent_attachments_follow_first_mentions_then_unmentioned_images() {
    let shown = show(item(
        "ordered",
        "bounded-thread",
        2,
        ItemKind::UserMessage {
            text: "Turn [Image 3] into [Image 1] using [Image 3]".into(),
            images: ["a", "b", "c", "d"]
                .map(|id| BlobHash(id.repeat(64)))
                .to_vec(),
            steer: false,
            from_agent: None,
            sender: None,
        },
    ));
    let positions = [2, 0, 1, 3].map(|index| {
        shown
            .transcript
            .selector_bounds(&format!("sent-image-ordered-{index}"))
            .expect("each attached image is visible")
            .x
    });
    assert!(
        positions
            .windows(2)
            .all(|pair| matches!(pair, [left, right] if left < right)),
        "{positions:?}"
    );
}

#[test]
fn a_sent_messages_attachment_sits_above_its_tailed_text_bubble() {
    let message = "Can you match the screenshot?";
    let mut shown = show(item(
        "with-image",
        "bounded-thread",
        2,
        ItemKind::UserMessage {
            text: TextContent::Inline(message.into()),
            images: vec![BlobHash("a".repeat(64))],
            steer: false,
            from_agent: None,
            sender: None,
        },
    ));
    let attachment = shown
        .transcript
        .selector_bounds("sent-image-with-image-0")
        .expect("the attachment is visible");
    let tails = shown.transcript.painted_message_tails();
    let [bubble] = tails.as_slice() else {
        panic!("expected one outgoing bubble, found {tails:?}");
    };
    assert!(
        attachment.bottom() <= bubble.y,
        "the attachment sits outside the bubble"
    );
    assert!(
        shown
            .transcript
            .texts()
            .iter()
            .any(|text| text.contains(message))
    );
}

fn asked(questions: Vec<Question>, answers: Option<Vec<Option<QuestionAnswer>>>) -> Item {
    let mut asked = item(
        "questionnaire",
        "bounded-thread",
        2,
        ItemKind::Question {
            blocking: true,
            questions: Collection::Inline(questions),
            answers: answers.map(Collection::Inline),
            answer_text: None,
        },
    );
    asked.run_id = Some(RunId("bounded-run".into()));
    asked
}

fn open_question(id: &str, text: &str) -> Question {
    Question {
        id: id.into(),
        header: None,
        text: TextContent::Inline(text.into()),
        multi_select: false,
        options: Collection::Inline(Vec::new()),
    }
}

#[test]
fn questions_stay_in_the_composer_until_they_are_answered() {
    let prompt = "Which version should I use?";
    for (status, answers) in [
        (Status::AwaitingUser, None),
        (Status::Declined, None),
        (Status::Done, Some(vec![None])),
    ] {
        let mut pending = asked(vec![open_question("version", prompt)], answers);
        pending.status = status;
        let shown = show(pending);
        assert!(
            shown
                .transcript
                .texts()
                .iter()
                .all(|text| !text.contains(prompt)),
            "an unanswered question appeared in the transcript for {status:?}",
        );
    }
}

#[test]
fn an_answered_question_shows_each_question_above_its_answer() {
    let version = "Which version should I use?";
    let colour = "Which colours should the chart use?";
    let naming = "What should the file be called?";
    let mut chart = open_question("colour", colour);
    chart.multi_select = true;
    chart.options = Collection::Inline(
        [("clay", "Clay"), ("ink", "Ink"), ("sand", "Sand")]
            .into_iter()
            .map(|(id, label)| artisan_api::QuestionOption {
                id: id.into(),
                label: label.into(),
                description: None,
            })
            .collect(),
    );
    let mut answered = asked(
        vec![
            open_question("version", version),
            chart,
            open_question("naming", naming),
        ],
        Some(vec![
            Some(QuestionAnswer::Text {
                text: "Use the wider version.".into(),
            }),
            Some(QuestionAnswer::Choices {
                ids: Collection::Inline(vec!["clay".into(), "sand".into()]),
            }),
            None,
        ]),
    );
    answered.status = Status::Done;
    let shown = show(answered);
    let top = |text: &str| {
        shown
            .transcript
            .text_bounds(text)
            .first()
            .unwrap_or_else(|| panic!("{text:?} is shown"))
            .y
    };
    let order = [
        version,
        "Use the wider version.",
        colour,
        "Clay, Sand",
        naming,
        "Skipped",
    ]
    .map(top);
    assert!(
        order.is_sorted(),
        "each question sits above its answer: {order:?}"
    );
}

#[test]
fn a_cancelled_user_message_and_its_attachment_are_absent_from_the_transcript() {
    let draft = "Try the wider spacing.";
    let mut unsent = item(
        "cancelled-input",
        "bounded-thread",
        2,
        ItemKind::UserMessage {
            text: TextContent::Inline(draft.into()),
            images: vec![BlobHash("a".repeat(64))],
            steer: false,
            from_agent: None,
            sender: None,
        },
    );
    unsent.status = Status::Cancelled;
    let shown = show(unsent);
    assert!(
        shown
            .transcript
            .texts()
            .iter()
            .all(|text| !text.contains(draft))
    );
    assert!(
        !shown
            .transcript
            .shows_selector("sent-image-cancelled-input-0")
    );
}

#[test]
fn a_refusal_explains_the_policy_without_exposing_the_engine_diagnostic() {
    let reason = "The model’s safeguards flagged this request because it could help someone carry out a cyberattack.";
    let mut refusal = item(
        "refusal",
        "bounded-thread",
        2,
        ItemKind::Error {
            kind: ErrorKind::Refusal,
            message: format!("{reason}\n\nBlocked by policy").into(),
            retryable: false,
        },
    );
    refusal.run_id = Some(RunId("bounded-run".into()));
    let shown = show(refusal);
    let text = shown.transcript.texts().join(" ");
    assert!(
        text.contains("ChatGPT refused this request"),
        "the title identifies the engine that refused the turn"
    );
    assert!(
        text.contains(reason),
        "the reader should see why the request was refused"
    );
    assert!(
        !text.contains("Blocked by policy"),
        "raw diagnostics belong behind Details"
    );
}

#[test]
fn a_flagged_message_names_the_engine_and_the_reason() {
    let mut notice = item(
        "flag",
        "bounded-thread",
        2,
        ItemKind::Notice {
            kind: artisan_api::NoticeKind::Reroute {
                model: "gpt-5.6".into(),
                from: Some("gpt-6.2".into()),
                reason: Some("high risk cyber activity".into()),
            },
            text: "Stopped before gpt-5.6 could answer instead of gpt-6.2.".into(),
        },
    );
    notice.run_id = Some(RunId("bounded-run".into()));
    let shown = show(notice);
    let words = shown.transcript.texts().join(" ");
    assert!(words.contains("ChatGPT flagged this request"), "{words}");
    assert!(
        words.contains("Your message was flagged for high risk cyber activity."),
        "{words}"
    );
    assert!(!words.contains("gpt-5.6"), "{words}");
    assert!(
        !shown.transcript.shows_key("failure-details-flag"),
        "a flagged message has nothing to expand"
    );
}

#[test]
fn a_low_disk_card_says_how_much_is_left_and_offers_no_details() {
    let path = "/home/user/projects/editor";
    let mut notice = item(
        "disk",
        "bounded-thread",
        2,
        ItemKind::Notice {
            kind: artisan_api::NoticeKind::DiskLow {
                free_bytes: 10_307_921_510,
            },
            text: path.into(),
        },
    );
    notice.run_id = Some(RunId("bounded-run".into()));
    let shown = show(notice);
    let words = shown.transcript.texts().join(" ");
    assert!(words.contains("9.6 GiB"));
    assert!(!words.contains(path));
    assert!(
        shown
            .transcript
            .selector_bounds("failure-details-disk")
            .is_none()
    );
}

#[test]
fn an_mcp_card_lists_only_the_servers_that_settings_can_open() {
    use artisan_api::{McpServerIssue, McpServerOrigin, McpServerProblem};
    let linear = McpServerIssue {
        name: "linear".into(),
        origin: McpServerOrigin::Artisan,
        problem: McpServerProblem::NeedsSignIn,
    };
    let docs = McpServerIssue {
        name: "Claude Docs".into(),
        origin: McpServerOrigin::Connector,
        problem: McpServerProblem::NoAnswer,
    };
    for (servers, in_settings) in [(vec![linear, docs.clone()], true), (vec![docs], false)] {
        let mut notice = item(
            "mcp",
            "bounded-thread",
            2,
            ItemKind::Notice {
                kind: artisan_api::NoticeKind::McpServers { servers },
                text: String::new().into(),
            },
        );
        notice.run_id = Some(RunId("bounded-run".into()));
        let mut shown = show(notice);
        let words = shown.transcript.texts().join(" ");
        assert!(!words.contains("Claude Docs"), "{words}");
        assert_eq!(words.contains("need"), in_settings, "{words}");
        assert_eq!(words.contains("linear"), in_settings, "{words}");
        assert_eq!(words.contains("Open MCP settings"), in_settings);
        if in_settings {
            let action = crate::conversation::adapter::ScopedAction::new(
                &shown.conversation,
                shown.transcript.click("mcp-settings-mcp").remove(0),
            )
            .unwrap();
            assert_eq!(
                action.screen_to_open(),
                Some(Screen::Settings(editor_core::SettingsPage::Extensions))
            );
        }
    }
}

#[test]
fn a_signed_out_turn_offers_that_engines_sign_in() {
    let mut failed = item(
        "signed-out",
        "bounded-thread",
        2,
        ItemKind::Error {
            kind: ErrorKind::SignedOut,
            message: "Not logged in · Please run /login".into(),
            retryable: false,
        },
    );
    failed.run_id = Some(RunId("bounded-run".into()));
    let mut shown = show(failed);
    let words = shown.transcript.texts().join(" ");
    assert!(words.contains("isn’t signed in"), "{words}");
    assert!(!words.contains("/login"), "{words}");
    let action = crate::conversation::adapter::ScopedAction::new(
        &shown.conversation,
        shown
            .transcript
            .click("engine-sign-in-signed-out")
            .remove(0),
    )
    .unwrap();
    assert!(
        matches!(
            action.screen_to_open(),
            Some(Screen::Settings(editor_core::SettingsPage::Engine(_)))
        ),
        "{:?}",
        action.screen_to_open()
    );
}

#[test]
fn provider_warnings_keep_private_diagnostics_out_of_the_summary() {
    for (message, visible) in [
        ("The model uses its default reasoning level.", true),
        ("Authorization: Bearer hidden", false),
        ("{\"reason\":\"internal error\"}", false),
    ] {
        let mut notice = item(
            "warning",
            "bounded-thread",
            2,
            ItemKind::Notice {
                kind: artisan_api::NoticeKind::ProviderWarning,
                text: message.into(),
            },
        );
        notice.run_id = Some(RunId("bounded-run".into()));
        let shown = show(notice);
        let words = shown.transcript.texts().join(" ");
        assert!(words.contains("Provider warning"));
        assert_eq!(words.contains(message), visible);
    }
}

#[test]
fn a_command_chain_shows_only_its_count() {
    let mut tool = item(
        "build",
        "bounded-thread",
        2,
        ItemKind::Tool {
            tool: artisan_api::ToolKind::Shell {
                command: "cargo build".into(),
                cwd: None,
                background: false,
                watch: false,
            },
            title: None,
            output: Some(artisan_api::Output {
                text: "private compiler output".into(),
                omitted_bytes: 0,
            }),
            exit_code: Some(1),
            approval: None,
        },
    );
    tool.status = Status::Failed;
    tool.run_id = Some(RunId("bounded-run".into()));
    let shown = show(tool);
    let words = shown.transcript.texts().join(" ");
    assert!(words.contains("Ran a command"), "{words}");
    for hidden in ["cargo build", "ailed", "private compiler output"] {
        assert!(!words.contains(hidden), "{words}");
    }
}

#[test]
fn a_declined_plan_keeps_the_proposal_without_a_second_decision_row() {
    let mut plan = item(
        "plan",
        "bounded-thread",
        2,
        ItemKind::Plan {
            proposal: Some("Check the layout.".into()),
            steps: Collection::Inline(Vec::new()),
            approval: Some(Approval {
                request: ApprovalRequest::Action {
                    description: "Start work".into(),
                },
                options: vec![Decision::AllowOnce, Decision::DenyOnce],
                decision: Some(Decision::DenyOnce),
                reason: None,
            }),
        },
    );
    plan.run_id = Some(RunId("bounded-run".into()));
    plan.status = Status::Declined;
    let shown = show(plan);
    let words = shown.transcript.texts().join(" ");
    assert!(words.contains("Check the layout."), "{words}");
    assert!(!words.contains("declined") && !words.contains("Start work"));
}

#[test]
fn plan_approval_only_answers_for_the_current_plan() {
    use crate::conversation::adapter::Action;
    let mut plan = item(
        "review",
        "bounded-thread",
        2,
        ItemKind::Plan {
            proposal: Some("Update the layout.".into()),
            steps: Collection::Inline(Vec::new()),
            approval: Some(Approval {
                request: ApprovalRequest::Action {
                    description: "Start work on this plan.".into(),
                },
                reason: None,
                options: vec![
                    Decision::AllowOnce,
                    Decision::AllowAlways,
                    Decision::DenyOnce,
                ],
                decision: None,
            }),
        },
    );
    plan.run_id = Some(RunId("bounded-run".into()));
    plan.status = Status::AwaitingUser;
    let mut shown = show(plan);
    let words = shown.transcript.texts().join(" ");
    assert!(
        words.contains("Update the layout.") && words.contains("Approve this plan?"),
        "{words}"
    );
    assert!(
        !words.contains("Start work") && !words.contains("Always allow"),
        "{words}"
    );
    for (index, expected) in [Decision::AllowOnce, Decision::DenyOnce]
        .into_iter()
        .enumerate()
    {
        let actions = shown.transcript.click(&format!("approve-review-{index}"));
        assert!(
            matches!(actions.as_slice(), [Action::Answer { id, answer: artisan_api::Answer::Approval { decision } }] if id.as_str() == "review" && *decision == expected)
        );
    }
}

#[test]
fn tool_approvals_ask_once_and_never_grant_persistent_access() {
    use crate::conversation::adapter::Action;
    for (request, reason, expected) in [
        (
            ApprovalRequest::Command {
                command: "cargo test".into(),
                cwd: None,
            },
            "Run this command.",
            "Run this command?",
        ),
        (
            ApprovalRequest::FileChange,
            "Apply these changes",
            "Apply these changes?",
        ),
        (
            ApprovalRequest::Action {
                description: "Read the build cache".into(),
            },
            "Read the build cache.",
            "Read the build cache?",
        ),
    ] {
        let mut asked = item("review", "bounded-thread", 2, read_tool("src/main.rs"));
        asked.status = Status::AwaitingUser;
        asked.run_id = Some(RunId("bounded-run".into()));
        if let ItemKind::Tool { approval, .. } = &mut asked.kind {
            *approval = Some(Approval {
                request,
                reason: Some(reason.into()),
                options: vec![
                    Decision::AllowAlways,
                    Decision::DenyOnce,
                    Decision::DenyAlways,
                    Decision::AllowOnce,
                    Decision::Cancelled,
                ],
                decision: None,
            });
        }
        let mut shown = show(asked);
        let words = shown.transcript.texts();
        assert_eq!(
            words
                .iter()
                .filter(|word| word.as_str() == expected)
                .count(),
            1,
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word == reason
                || word == "Always allow"
                || word == "Always deny"
                || word == "Cancel"),
            "{words:?}"
        );
        for (index, expected) in [Decision::AllowOnce, Decision::DenyOnce]
            .into_iter()
            .enumerate()
        {
            let actions = shown.transcript.click(&format!("approve-review-{index}"));
            assert!(
                matches!(actions.as_slice(), [Action::Answer { id, answer: artisan_api::Answer::Approval { decision } }] if id.as_str() == "review" && *decision == expected)
            );
        }
    }
}
