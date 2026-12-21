use artisan_api::{EngineId, ItemKind, Sender, SenderMachine, TextContent, ThreadId};
use test_support::scenario::{Key, Modifiers, NamedKey, Opening, Role, Scenario};

#[test]
fn switching_forge_from_the_palette_retargets_the_composer_and_keeps_both_threads() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .forge("Studio")
        .thread("thread-b", "Studio work")
        .open(Opening::Thread("thread-a"));
    editor.shows("Message");
    editor.press(Key::Char('k'), Modifiers::CONTROL);
    editor.type_text("Studio");
    insta::assert_snapshot!(
        "offered",
        editor.settle_part(
            "the palette to offer the other Forge",
            Role::Dialog,
            Some("Search threads and commands"),
            |view| {
                view.find(Role::Button, "Switch to Studio").is_some()
                    && view.find(Role::Button, "Studio work").is_some()
                    && !view.shows("Searching threads")
            }
        )
    );
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    insta::assert_snapshot!(
        "switched",
        editor.settle_part(
            "the composer to switch to Studio with both threads still listed",
            Role::List,
            None,
            |view| {
                view.find(Role::Dialog, "Search threads and commands")
                    .is_none()
                    && view.find(Role::ComboBox, "Studio").is_some()
                    && view.find_showing(Role::List, "Studio work").is_some()
                    && view.find_showing(Role::List, "Greeting").is_some()
            }
        )
    );
}

#[test]
fn an_agent_on_another_machine_opens_its_thread_there_and_names_who_sent_it() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .item(
            "thread-a",
            test_support::items::user_message("Port the parser on the Studio"),
        )
        .item(
            "thread-a",
            ItemKind::Agent {
                name: Some("Claude Code".to_owned()),
                description: TextContent::Inline("Port the parser".to_owned()),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: false,
                result: None,
                label: None,
                engine: Some(EngineId::Claude),
                thread: Some(ThreadId::from("thread-b")),
                machine: Some(SenderMachine {
                    id: "mch_scenario1".to_owned(),
                    label: "Studio".to_owned(),
                }),
            },
        )
        .forge("Studio")
        .thread("thread-b", "Port the parser")
        .item(
            "thread-b",
            ItemKind::UserMessage {
                text: TextContent::Inline("Port the parser to the new grammar".to_owned()),
                images: Vec::new(),
                steer: false,
                from_agent: None,
                sender: Some(Sender {
                    thread: ThreadId::from("thread-a"),
                    engine: EngineId::Claude,
                    title: Some("Greeting".to_owned()),
                    machine: Some(SenderMachine {
                        id: editor_aqua::qualification::sign_in::MACHINE_ID.to_owned(),
                        label: "Forge".to_owned(),
                    }),
                }),
            },
        )
        .open(Opening::Thread("thread-a"));
    editor.settle("the delegated work", |view| {
        view.find(Role::Button, "Delegated a task").is_some()
    });
    editor.click(Role::Button, "Delegated a task");
    insta::assert_snapshot!(
        "delegated",
        editor.settle("the agent row to name its machine", |view| {
            view.shows("on Studio")
        })
    );
    editor.click(Role::Button, "Open agent");
    insta::assert_snapshot!(
        "opened",
        editor.settle("the agent's thread on the other machine", |view| {
            view.shows("From \u{201c}Greeting\u{201d} on Forge")
                && view
                    .find_showing(Role::List, "Port the parser to the new grammar")
                    .is_some_and(|list| list.focused)
        })
    );
}

#[test]
fn an_agent_on_this_machine_opens_its_own_thread_with_a_composer() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .item(
            "thread-a",
            test_support::items::user_message("Have an agent port the parser"),
        )
        .item(
            "thread-a",
            ItemKind::Agent {
                name: Some("Claude Code".to_owned()),
                description: TextContent::Inline("Port the parser".to_owned()),
                prompt: None,
                agent_id: None,
                context_used: None,
                model: None,
                background: false,
                result: None,
                label: None,
                engine: Some(EngineId::Claude),
                thread: Some(ThreadId::from("thread-b")),
                machine: None,
            },
        )
        .thread("thread-b", "Port the parser")
        .item(
            "thread-b",
            test_support::items::user_message("Port the parser to the new grammar"),
        )
        .open(Opening::Thread("thread-a"));
    editor.settle("the delegated work", |view| {
        view.find(Role::Button, "Delegated a task").is_some()
    });
    editor.click(Role::Button, "Delegated a task");
    editor.settle("the agent row", |view| {
        view.find(Role::Button, "Open agent").is_some()
    });
    editor.click(Role::Button, "Open agent");
    editor.settle("the agent's own thread, ready for a message", |view| {
        view.find_showing(Role::List, "Port the parser to the new grammar")
            .is_some()
            && view
                .find(Role::MultilineTextInput, "Message")
                .is_some_and(|field| !field.disabled)
    });
}
