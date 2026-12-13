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
