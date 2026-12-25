use artisan_api::{EngineId, ItemKind, TextContent};
use test_support::scenario::{Key, Modifiers, NamedKey, Opening, Role, Scenario};

#[test]
fn returning_to_daemon_restores_the_project_draft_and_keeps_old_history_separate() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("previous", "Old greeting")
        .exchange("previous", "Keep this thread", "Original answer")
        .open(Opening::Thread("previous"));
    editor.shows("Original answer");
    for pass in 0..2 {
        editor.press(Key::Char(','), Modifiers::CONTROL);
        editor.click(Role::Button, "Experiments");
        editor.click(Role::Switch, "Daemon");
        let home = editor.settle("the same project and personal chat to be ready", |view| {
            view.find(Role::Dialog, "Settings").is_none()
                && view.find(Role::Button, "Bev").is_some()
                && view.find(Role::Button, "Project").is_some()
                && !view.shows("Preparing conversations…")
        });
        assert!(!home.contains("Old greeting"));
        editor.click(Role::Button, "Project");
        let chat = editor.shows("Message");
        assert!(!chat.contains("Original answer"));
        if pass == 0 {
            editor.click(Role::MultilineTextInput, "Message");
            editor.type_text("A draft for this project");
        }
        editor.shows("A draft for this project");
        editor.press(Key::Char(','), Modifiers::CONTROL);
        editor.click(Role::Button, "Experiments");
        editor.click(Role::Switch, "Daemon");
        let previous = editor.shows("Original answer");
        assert!(!previous.contains("A draft for this project"));
    }
}

#[test]
fn discussing_a_search_result_carries_its_source_to_the_project_without_sending_it() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("notes", "Release notes")
        .exchange("notes", "What shipped?", "The typography fix.")
        .open(Opening::Thread("notes"));
    editor.shows("The typography fix.");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.click(Role::TextInput, "Search");
    editor.type_text("Release");
    editor.click(Role::Button, "Release notes");
    let detail = editor.shows("Discuss in chat");
    assert!(!detail.contains("TextInput \"Message\""));
    editor.click(Role::Button, "Discuss in chat");
    editor.settle("the source to be quoted in a new project draft", |view| {
        view.part(Role::MultilineTextInput, Some("Message"))
            .is_some_and(|part| part.contains("Release notes") && part.contains("thread notes"))
            && !view.shows("The typography fix.")
    });
}

#[test]
fn a_project_can_reopen_its_chat_after_it_leaves_the_latest_threads_page() {
    let mut scenario = Scenario::replaying(EngineId::Claude, "reply")
        .thread("daemon-project", "Project")
        .exchange(
            "daemon-project",
            "What was the first choice?",
            "First we chose blue.",
        );
    for index in 0..311 {
        let id = format!("history-{index}");
        scenario = scenario
            .thread(&id, &format!("Archived idea {index}"))
            .exchange(&id, "A later question", "A later answer");
    }
    let mut editor = scenario.open(Opening::Thread("history-310"));
    editor.shows("A later answer");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.click(Role::Button, "Project");
    editor.shows("First we chose blue.");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Let's continue");
    editor.shows("Let's continue");
}

#[test]
fn a_collapsed_sidebar_keeps_both_chats_one_click_away_and_preserves_each_draft() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("old", "Old")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.press(Key::Char('b'), Modifiers::CONTROL);
    editor.click(Role::Button, "Project");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("One project draft");
    editor.click(Role::Button, "Bev");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Personal notes");
    editor.click(Role::Button, "Project");
    let project = editor.shows("One project draft");
    assert!(!project.contains("Personal notes"));
    editor.press(Key::Char('b'), Modifiers::CONTROL);
    editor.click(Role::Button, "Bev");
    editor.shows("Personal notes");
}

#[test]
fn the_chat_activity_button_opens_the_right_activity_and_keeps_the_draft_when_returning() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("old", "Old")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.click(Role::Button, "Project");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Hold this draft");
    editor.click(Role::Button, "Activity for Project");
    editor.shows("Tell me when local tests fail");
    editor.click(Role::Button, "Assistant");
    editor.shows("Project instructions");
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.shows("Hold this draft");
    editor.click(Role::Button, "Bev");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Personal draft");
    editor.click(Role::Button, "Activity for Bev");
    editor.shows("Chat activity");
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.shows("Personal draft");
}

#[test]
fn a_project_reply_reaches_home_and_can_be_quoted_in_a_personal_draft_without_sending() {
    let mut editor = Scenario::replaying(EngineId::Claude, "daemon-reply")
        .signed_in_claude("claude-haiku-5-5")
        .thread("old", "Old")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.click(Role::Button, "Bev");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Keep this thought");
    editor.click(Role::Button, "Project");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Say hello");
    editor.click(Role::Button, "Send message");
    editor.settle("a completed reply in the project", |view| {
        view.shows("Hello from the replay.") && view.find(Role::Button, "Stop").is_none()
    });
    editor.click(Role::Button, "Home");
    editor.shows("Latest updates");
    editor.click(Role::Button, "Discuss");
    editor.settle("the quoted update in the restored personal draft", |view| {
        view.find(Role::MultilineTextInput, "Message")
            .and_then(|input| input.value)
            .is_some_and(|text| {
                text.contains("Keep this thought")
                    && text.contains("Hello from the replay.")
                    && text.contains("daemon-project/")
            })
    });
    assert_eq!(
        editor.engine().launches(),
        1,
        "discussing a project update only prepares a draft"
    );
}

#[test]
fn home_offers_setup_before_the_first_send_and_can_resume_a_project() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("previous", "Old")
        .open(Opening::Thread("previous"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    let page = editor.shows("Recent projects");
    editor.click(Role::Button, "Set up models");
    if page.contains("Sign in to Claude Code") {
        editor.shows("Accounts");
    } else {
        editor.shows("Model routing");
    }
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.click(Role::Button, "Open");
    editor.shows("Activity for Project");
    assert_eq!(
        editor.engine().launches(),
        0,
        "exploring setup and projects uses no model calls"
    );
}

#[test]
fn a_restarted_forge_reopens_saved_activity_and_the_same_chat_without_replaying_work() {
    let mut editor = Scenario::replaying(EngineId::Claude, "daemon-reply")
        .signed_in_claude("claude-haiku-5-5")
        .thread("old", "Old")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.settle("the project conversation to be ready", |view| {
        view.shows("Message Bev") && !view.shows("Preparing conversations…")
    });
    editor.activate(Role::Button, "Project");
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Say hello");
    editor.click(Role::Button, "Send message");
    editor.settle("a completed reply in the project", |view| {
        view.shows("Hello from the replay.") && view.find(Role::Button, "Stop").is_none()
    });
    editor.click(Role::Button, "Home");
    editor.shows("Latest updates");
    editor.stop_forge();
    editor.settle("the editor to lose the only connection", |view| {
        view.find(Role::ProgressIndicator, "Artisan").is_some()
    });
    editor.start_forge_again();
    editor.settle("the saved briefing and both conversations", |view| {
        view.shows("Hello from the replay.")
            && view.find(Role::Button, "Bev").is_some()
            && view.find(Role::Button, "Project").is_some()
    });
    editor.click(Role::Button, "Project");
    editor.click(Role::Button, "Activity for Project");
    editor.shows("Finished, Claude Code");
    editor.activate(Role::Button, "Open");
    editor.settle("the original messages in the same project", |view| {
        view.shows("Hello from the replay.")
            && view.shows("Say hello")
            && view.find(Role::MultilineTextInput, "Message").is_some()
            && view.find(Role::Dialog, "Settings").is_none()
    });
    assert_eq!(editor.engine().launches(), 1);
}

#[test]
fn adding_a_computer_with_empty_conversations_keeps_the_personal_and_project_history() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("new", "On this computer")
        .exchange("new", "Greet me", "Welcome here.")
        .forge("Studio")
        .thread_in(artisan_api::ProjectId::scratch(), "daemon-scratch", "Bev")
        .exchange("daemon-scratch", "Any news?", "We shipped the editor.")
        .thread("daemon-project", "Project")
        .exchange("daemon-project", "Next step?", "Finish the timeline.")
        .open(Opening::Thread("new"));
    editor.shows("Welcome here.");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.settle("both chats ready", |view| {
        view.shows("Message Bev") && !view.shows("Preparing conversations…")
    });
    editor.click(Role::Button, "Bev");
    editor.shows("We shipped the editor.");
    editor.click(Role::Button, "Project");
    editor.shows("Finish the timeline.");
    editor.stop_forge();
    editor.shows("Finish the timeline.");
    editor.start_forge_again();
    editor.click(Role::Button, "Bev");
    editor.shows("We shipped the editor.");
    assert_eq!(editor.engine().launches(), 0);
}

#[test]
fn global_activity_opens_the_project_result_on_the_computer_that_ran_it() {
    let mut editor = Scenario::replaying(EngineId::Claude, "daemon-reply")
        .signed_in_claude("claude-haiku-5-5")
        .thread("old", "Old")
        .thread("daemon-project", "Project")
        .exchange("daemon-project", "What’s next?", "Verify on Forge.")
        .forge("Studio")
        .thread_in(artisan_api::ProjectId::scratch(), "daemon-scratch", "Bev")
        .exchange("daemon-scratch", "What’s here?", "Welcome to Studio.")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.settle("both computers ready", |view| {
        view.shows("Message Bev") && !view.shows("Preparing conversations…")
    });
    editor.click(Role::Button, "Project");
    editor.shows("Verify on Forge.");
    editor.click(Role::Button, "Activity for Project");
    editor.activate(Role::Button, "Watch");
    editor.shows("Project · Tests");
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.click(Role::MultilineTextInput, "Message");
    editor.type_text("Say hello");
    editor.click(Role::Button, "Send message");
    editor.settle("the project's result", |view| {
        view.shows("Hello from the replay.") && view.find(Role::Button, "Stop").is_none()
    });
    editor.click(Role::Button, "Bev");
    editor.shows("Welcome to Studio.");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Activity");
    editor.shows("Finished, Claude Code");
    editor.shows("Project · Tests · Forge");
    editor.activate(Role::Button, "Remove");
    editor.settle("the watch to be removed from Forge", |view| {
        view.find(Role::Button, "Remove").is_none()
            && !view.shows("Project · Tests · Forge")
            && view.shows("Finished, Claude Code")
    });
    editor.activate(Role::Button, "Open");
    editor.settle(
        "the project transcript on the computer with the result",
        |view| {
            view.shows("Hello from the replay.")
                && view.shows("Say hello")
                && view.find(Role::Dialog, "Settings").is_none()
        },
    );
    assert_eq!(editor.engine().launches(), 1);
}

#[test]
fn turning_daemon_off_while_a_computer_is_away_sticks_when_it_reconnects() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("old", "First computer")
        .forge("Studio")
        .thread("other", "Studio work")
        .open(Opening::Thread("old"));
    editor.shows("Message");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.settle("the assistant to finish loading", |view| {
        view.shows("Message Bev") && !view.shows("Preparing conversations…")
    });
    editor.stop_forge();
    editor.shows("Forge on Forge is unavailable");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Studio work");
    editor.start_forge_again();
    editor.settle("both ordinary thread lists to return", |view| {
        view.find_showing(Role::List, "First computer").is_some()
            && view.find_showing(Role::List, "Studio work").is_some()
            && view.find(Role::Button, "Bev").is_none()
    });
    assert_eq!(editor.engine().launches(), 0);
}

#[test]
fn archiving_a_short_name_survives_restarting_the_forge() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .project_name("studio/fish-money")
        .thread("old", "Old")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.right_click(Role::Button, "fish-money");
    editor.click(Role::MenuItem, "Archive Project");
    editor.click(Role::MenuItem, "Archive");
    editor.settle("archived project to leave the sidebar", |v| {
        v.find(Role::Button, "fish-money").is_none()
    });
    editor.stop_forge();
    editor.settle("the connection to close", |v| {
        v.find(Role::ProgressIndicator, "Artisan").is_some()
    });
    editor.start_forge_again();
    editor.settle("personal chat to reconnect", |v| {
        v.shows("Message Bev") && !v.shows("Preparing conversations…")
    });
    assert!(editor.view(|v| v.find(Role::Button, "fish-money").is_none()));
}

#[test]
fn chat_activity_only_describes_personal_actions() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("old", "Old")
        .exchange("old", "Other question", "Unrelated answer")
        .thread_in(artisan_api::ProjectId::scratch(), "daemon-scratch", "Bev")
        .item(
            "daemon-scratch",
            test_support::items::read_tool("private-path"),
        )
        .item(
            "daemon-scratch",
            ItemKind::Agent {
                name: None,
                description: TextContent::Inline("private instruction".to_owned()),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: true,
                result: Some(TextContent::Inline("private output".to_owned())),
                label: None,
                engine: Some(EngineId::Claude),
                thread: None,
                machine: None,
            },
        )
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.click(Role::Button, "Bev");
    editor.click(Role::Button, "Activity for Bev");
    editor.shows("Read a file");
    editor.shows("Delegated work finished");
    let dialog = editor
        .view(|v| v.part_showing(Role::Dialog, "Read a file"))
        .unwrap();
    assert!(!dialog.contains("private") && !dialog.contains("Sent a reply"));
}

#[test]
fn a_long_project_title_keeps_the_assistant_inside_the_window() {
    let title = "Review the spring release checklist and verify the navigation changes on desktop and mobile";
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .project_name(title)
        .thread("old", "Old")
        .open(Opening::Thread("old"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.shows("Message Bev");
    editor.click(Role::Button, title);
    for (width, height) in [(2576., 1448.), (1600., 900.)] {
        editor.resize(width, height);
        editor.settle("assistant fits", |v| {
            v.find(Role::Button, "Customize Bev")
                .and_then(|b| b.bounds)
                .is_some_and(|r| r.x1 <= width && r.x0 > width - 400.)
        });
    }
}

#[test]
fn embedded_video_tracks_the_padded_chat_width_after_resize() {
    let film = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evidence/daemon-chat/chat.mp4")
        .canonicalize()
        .unwrap();
    let response = format!("Preview\n\n[Film]({})\n\nReady", film.display());
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("daemon-project", "Project")
        .exchange("daemon-project", "Review", &response)
        .open(Opening::Thread("daemon-project"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    for width in [1600., 510., 1600.] {
        editor.resize(width, 1000.);
        editor.settle("video within the message", |view| {
            view.all(Role::Button).into_iter().any(|b| {
                b.label
                    .as_deref()
                    .is_some_and(|name| name.starts_with("Play "))
                    && b.bounds.is_some_and(|r| {
                        let w = r.x1 - r.x0;
                        let h = r.y1 - r.y0;
                        w > 400.
                            && w <= 544.
                            && r.x1 <= width - 28.
                            && (w / h - 1620. / 426.).abs() < 0.05
                            && (width < 600. || w > 540.)
                    })
            })
        });
    }
}
