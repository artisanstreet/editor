use artisan_api::EngineId;
use test_support::scenario::{Key, Modifiers, NamedKey, Opening, Role, Scenario};

#[test]
fn the_model_picker_says_why_no_engine_can_run_and_offers_the_fix() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.click(Role::ComboBox, "No model");
    insta::assert_snapshot!(
        "claude",
        editor.settle_part("the picker to open", Role::Menu, None, |view| {
            view.find(Role::Button, "Open settings for Claude Code")
                .is_some()
        })
    );
    editor.click(Role::Button, "ChatGPT");
    insta::assert_snapshot!(
        "codex",
        editor.settle_part("the ChatGPT tab", Role::Menu, None, |view| {
            view.focused().is_some_and(|focused| {
                focused.role == Role::Button && focused.label.as_deref() == Some("ChatGPT")
            })
        })
    );
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.settle("the picker to close", |view| {
        view.all(Role::Menu).is_empty() && view.find(Role::ComboBox, "No model").is_some()
    });
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.click(Role::Button, "Project");
    editor.settle(
        "the project to use the assistant's model settings",
        |view| {
            view.find(Role::MultilineTextInput, "Message").is_some()
                && view.find(Role::ComboBox, "No model").is_none()
        },
    );
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::Button, "Experiments");
    editor.click(Role::Switch, "Daemon");
    editor.click(Role::ComboBox, "No model");
    editor.click(Role::Button, "Open settings for ChatGPT");
    editor.shows("Accounts");
}

#[test]
fn a_forge_without_threads_opens_on_an_empty_new_thread_page() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply").open(Opening::NewThread);
    insta::assert_snapshot!(editor.settle("the new thread page", |view| {
        view.find(Role::ComboBox, "Project").is_some()
    }));
}
