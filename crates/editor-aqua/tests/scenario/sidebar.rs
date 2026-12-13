use artisan_api::EngineId;
use test_support::scenario::{Opening, Role, Scenario};

const TITLES: [&str; 3] = [
    "Run the conformance tests",
    "Review the shadow primitives",
    "Wire the settings pages",
];

#[test]
fn a_search_that_matches_nothing_leaves_no_thread_rows_behind() {
    let mut editor = TITLES
        .iter()
        .enumerate()
        .fold(
            Scenario::replaying(EngineId::Claude, "reply"),
            |scenario, (index, title)| scenario.thread(&format!("thread-{index}"), title),
        )
        .open(Opening::NewThread);
    for title in TITLES {
        editor.shows(title);
    }
    editor.click(Role::TextInput, "Search");
    editor.type_text("zzqxv");
    let settled = editor.shows("No search results found.");
    for title in TITLES {
        assert!(
            !settled.contains(title),
            "{title:?} is still listed after the search matched nothing:\n{settled}"
        );
    }
    editor.click(Role::Button, "Clear search");
    for title in TITLES {
        editor.shows(title);
    }
}

#[test]
fn navigation_and_thread_search_work_without_expanding_the_rail() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("first", "Review the layout")
        .thread("second", "Review the parser")
        .exchange("second", "Which token?", "The closing bracket.")
        .open(Opening::Thread("first"));
    editor.click(Role::Button, "Marketplace");
    editor.shows("Global prompt");
    editor.click(Role::Button, "Hide sidebar");
    editor.click(Role::Button, "Usage");
    editor.shows("The limits and spend of every engine account on your Forges.");
    editor.click(Role::Button, "Search");
    editor.settle("collapsed search to take focus", |view| {
        view.focused()
            .is_some_and(|node| node.role == Role::TextInput)
    });
    editor.type_text("parser");
    editor.settle("only matching threads remain", |view| {
        view.shows("Review the parser") && !view.shows("Review the layout")
    });
    editor.click(Role::Button, "Review the parser");
    editor.shows("The closing bracket.");
    editor.shows("Show sidebar");
}

#[test]
fn a_thread_drag_can_leave_a_partial_turn_and_drop_the_original_thread() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("first", "Review the layout")
        .thread("second", "Review the parser")
        .open(Opening::Thread("first"));
    editor.shows("Review the parser");
    editor.click(Role::TextInput, "Message");
    editor.type_text("See");
    editor.drag(
        (Role::Button, "Review the parser"),
        &[(3.0, 1.0), (12.0, 1.0), (72.0, 7.0), (208.0, 20.0)],
        Some((Role::TextInput, "Message")),
    );
    editor.settle("the dragged mention in the original draft", |view| {
        view.find(Role::Group, "Working threads").is_some()
            && view
                .find(Role::TextInput, "Message")
                .is_some_and(|field| field.value.as_deref() == Some("See @Review the parser "))
    });
}

#[test]
fn a_thread_drag_released_sideways_switches_lists_without_opening_the_row() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("first", "Review the layout")
        .thread("second", "Review the parser")
        .open(Opening::Thread("first"));
    editor.shows("Review the parser");
    editor.drag(
        (Role::Button, "Review the parser"),
        &[(-9.0, 5.0), (-32.0, 12.0), (-56.0, 17.0)],
        None,
    );
    editor.settle(
        "Settled opens with the original thread still active",
        |view| {
            view.find(Role::Group, "Settled threads").is_some()
                && view
                    .find(Role::Group, "Project / Review the layout")
                    .is_some()
        },
    );
}

#[test]
fn a_small_movement_while_clicking_still_opens_the_pressed_thread() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("first", "Review the layout")
        .thread("second", "Review the parser")
        .open(Opening::Thread("first"));
    editor.shows("Review the parser");
    editor.drag((Role::Button, "Review the parser"), &[(2.0, 2.0)], None);
    editor.settle("the pressed thread opens", |view| {
        view.find(Role::Group, "Project / Review the parser")
            .is_some()
    });
}

#[test]
fn thread_rows_share_the_same_hit_area_regardless_of_title_length() {
    let short = "Review";
    let long = "Fix artwork shifting when toggling sidebar";
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("first", long)
        .thread("second", short)
        .open(Opening::Thread("second"));
    editor.shows(long);
    let (first, second) = editor.view(|view| {
        let bounds = |title| {
            view.find(Role::Button, title)
                .and_then(|row| row.bounds)
                .expect("thread button has a hit area")
        };
        (bounds(short), bounds(long))
    });
    assert_eq!((first.x0, first.x1), (second.x0, second.x1));
}
