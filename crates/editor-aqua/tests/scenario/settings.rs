use artisan_api::EngineId;
use test_support::scenario::{Key, Modifiers, NamedKey, Opening, Role, Scenario};

#[test]
fn the_account_menu_switches_between_light_and_dark() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::RadioButton, "Light");
    editor.settle("Light theme to be selected", |view| {
        view.part(Role::RadioButton, Some("Light"))
            .is_some_and(|part| part.contains("[checked"))
    });

    for next in ["Dark", "Light"] {
        editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
        editor.settle("settings to close", |view| {
            view.find(Role::Dialog, "Settings").is_none()
        });
        editor.click(Role::Button, "Test");
        editor.click(Role::MenuItem, "Theme");
        editor.click(Role::MenuItem, "Settings");
        editor.settle(&format!("{next} theme to be selected"), |view| {
            view.part(Role::RadioButton, Some(next))
                .is_some_and(|part| part.contains("[checked"))
        });
    }
}

#[test]
fn settings_move_between_pages_and_close_back_to_the_thread() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.shows("Message");
    editor.press(Key::Char(','), Modifiers::CONTROL);
    drop(editor.settle_part(
        "settings to open on General",
        Role::Dialog,
        Some("Settings"),
        |view| view.shows("Interface & Models"),
    ));
    editor.click(Role::TextInput, "Search settings…");
    editor.type_text("curated models");
    drop(editor.settle_part(
        "settings search to find the matching control",
        Role::Dialog,
        Some("Settings"),
        |view| {
            view.find(Role::Switch, "Curated models").is_some() && !view.shows("Higher contrast")
        },
    ));
    editor.click(Role::Button, "General");
    drop(editor.settle_part(
        "the General button to clear search without changing pages",
        Role::Dialog,
        Some("Settings"),
        |view| view.find(Role::Switch, "Higher contrast").is_some(),
    ));
    editor.click(Role::Button, "Computers");
    drop(editor.settle_part(
        "the Computers page",
        Role::Dialog,
        Some("Settings"),
        |view| view.shows("Connected directly"),
    ));
    editor.wheel(Role::Button, "Computers", 200.0);
    editor.click(Role::Button, "Claude Code");
    drop(editor.settle_part(
        "the Claude Code page",
        Role::Dialog,
        Some("Settings"),
        |view| view.shows("Accounts"),
    ));
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    insta::assert_snapshot!(
        "closed",
        editor.settle("settings to close", |view| {
            view.find(Role::Dialog, "Settings").is_none()
        })
    );
}

#[test]
fn searching_settings_shows_the_controls_themselves_and_escape_returns_to_the_page() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.press(Key::Char(','), Modifiers::CONTROL);
    editor.click(Role::TextInput, "Search settings…");
    editor.type_text("comp");
    drop(editor.settle_part(
        "the Computers page in the results",
        Role::Dialog,
        Some("Settings"),
        |view| {
            view.find(Role::Switch, "Artisan Datagram Relay").is_some()
                && view.shows("Connected directly")
                && !view.shows("Suggest next message")
        },
    ));
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    drop(editor.settle_part(
        "Escape to clear the search and keep settings open",
        Role::Dialog,
        Some("Settings"),
        |view| view.shows("Interface & Models") && !view.shows("Connected directly"),
    ));
    editor.type_text("suggest");
    drop(editor.settle_part(
        "the setting with its switch",
        Role::Dialog,
        Some("Settings"),
        |view| view.find(Role::Switch, "Suggest next message").is_some(),
    ));
    editor.click(Role::Button, "Open Threads");
    drop(editor.settle_part(
        "the heading to open the page it names",
        Role::Dialog,
        Some("Settings"),
        |view| view.shows("Recovery & Continuation"),
    ));
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.settle("settings to close once nothing is searched", |view| {
        view.find(Role::Dialog, "Settings").is_none()
    });
}
