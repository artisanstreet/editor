use artisan_api::EngineId;
use test_support::scenario::{Key, Modifiers, Opening, Role, Scenario};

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
            editor.click(Role::TextInput, "Message");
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
        view.part(Role::TextInput, Some("Message"))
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
    editor.click(Role::TextInput, "Message");
    editor.type_text("Let's continue");
    editor.shows("Let's continue");
}
