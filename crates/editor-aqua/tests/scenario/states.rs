use artisan_api::EngineId;
use test_support::scenario::{Key, Modifiers, Opening, Role, Scenario, View};
use test_support::wait::{LIVENESS, wait_until};

#[test]
fn a_thread_forge_does_not_have_says_so_without_an_empty_state_or_a_retry() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("missing"));
    let settled = editor.settle("the missing thread", |view| {
        view.shows("This thread isn't on this Forge.")
    });
    assert!(
        !settled.contains("Try again"),
        "nothing can bring a missing thread back:\n{settled}"
    );
    insta::assert_snapshot!(settled);
}

#[test]
fn a_lost_forge_drops_out_of_the_workspace_and_its_thread_comes_back_with_it() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .forge("Studio")
        .thread("thread-b", "Studio work")
        .open(Opening::Thread("thread-a"));
    editor.shows("Message");
    editor.stop_forge();
    let settled = editor.settle("the workspace to move to Studio", |view| {
        view.shows("Forge is unavailable")
            && view.find_showing(Role::List, "Greeting").is_none()
            && view.find_showing(Role::List, "Studio work").is_some()
            && view.find(Role::MultilineTextInput, "Message").is_some()
            && view.find(Role::ProgressIndicator, "Artisan").is_none()
    });
    assert!(!settled.contains("Greeting"), "{settled}");
    assert_eq!(editor.engine().launches(), 0, "nothing reached the engine");
    editor.start_forge_again();
    editor.settle("the thread to come back with its Forge", |view| {
        view.find(Role::Group, "Project / Greeting").is_some()
            && view.find_showing(Role::List, "Studio work").is_some()
            && !view.shows("Forge is unavailable")
    });
}

fn loading_screen_explains_outage(view: View<'_>) -> bool {
    view.find(Role::ProgressIndicator, "Artisan").is_some()
        && [
            "We'll reconnect as soon as it's back online.",
            "We're doing everything we can to get it back online.",
            "Forge is restarting Artisan Editor",
        ]
        .into_iter()
        .any(|message| view.find_showing(Role::Label, message).is_some())
}

#[test]
fn a_window_with_no_forge_left_tells_assistive_tech_why() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.shows("Message");
    editor.stop_forge();
    let settled = editor.settle("the loading screen to explain", |view| {
        view.find(Role::MultilineTextInput, "Message").is_none()
            && loading_screen_explains_outage(*view)
    });
    assert!(
        !settled.contains("Greeting"),
        "the loading screen replaces the whole workspace:\n{settled}"
    );
}

#[test]
fn the_loading_screen_closes_a_command_palette_left_open_over_the_workspace() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.shows("Message");
    editor.press(Key::Char('k'), Modifiers::CONTROL);
    editor.settle("the palette to open", |view| {
        view.part(Role::Dialog, Some("Search threads and commands"))
            .is_some()
    });
    editor.stop_forge();
    let settled = editor.settle("the loading screen to replace the palette", |view| {
        view.part(Role::Dialog, Some("Search threads and commands"))
            .is_none()
            && loading_screen_explains_outage(*view)
    });
    assert!(
        !settled.contains("Search threads and commands"),
        "no palette floats over the loading screen:\n{settled}"
    );
}

#[test]
fn a_transcript_page_forge_fails_to_send_shows_one_problem_in_the_thread_with_a_retry() {
    const HEADLINE: &str = "Couldn't load earlier messages. Forge on Forge ran into a problem.";
    let mut scenario =
        Scenario::replaying(EngineId::Claude, "reply").thread("thread-a", "Greeting");
    for turn in 1..=150 {
        scenario = scenario.exchange(
            "thread-a",
            &format!("Question {turn}"),
            &format!("Answer {turn}"),
        );
    }
    let mut editor = scenario.open(Opening::Thread("thread-a"));
    editor.shows("Answer 150");
    editor.damage_items("thread-a");
    wait_until("the reader to reach the earlier page", LIVENESS, || {
        editor.wheel(Role::List, "Answer", -400.0);
        editor.view(|view| view.shows(HEADLINE))
    });
    let settled = editor.settle("the earlier page to fail", |view| {
        view.shows(HEADLINE) && view.find(Role::Button, "Try again").is_some()
    });
    for raw in [
        "reach Forge",
        "error sending request",
        "https://",
        "/transcript",
    ] {
        assert!(
            !settled.contains(raw),
            "the technical chain is not painted ({raw}):\n{settled}"
        );
    }
    assert_eq!(
        settled.matches(HEADLINE).count(),
        1,
        "the failure shows once:\n{settled}"
    );
    let problem = editor
        .view(|view| {
            view.find(Role::Label, HEADLINE)
                .and_then(|found| found.bounds)
        })
        .expect("the problem headline is laid out");
    let transcript = editor
        .view(|view| {
            view.find_showing(Role::List, "Answer")
                .and_then(|found| found.bounds)
        })
        .expect("the transcript is laid out");
    let composer = editor
        .view(|view| {
            view.find(Role::MultilineTextInput, "Message")
                .and_then(|found| found.bounds)
        })
        .expect("the composer is laid out");
    assert!(
        editor.view(|view| view.part_showing(Role::List, HEADLINE).is_none()),
        "the problem is not painted into the transcript's rows"
    );
    assert!(
        problem.x0 >= transcript.x0 && problem.x1 <= transcript.x1,
        "the problem stays in the thread's column: {problem:?} in {transcript:?}"
    );
    assert!(
        problem.y1 <= composer.y0
            && problem.y0 > transcript.y0 + (transcript.y1 - transcript.y0) / 2.0,
        "the problem sits in the thread's flow just above the composer, not over the top of the transcript: {problem:?} above {composer:?}"
    );
    insta::assert_snapshot!(
        settled
            .lines()
            .skip_while(|line| !line.contains(HEADLINE))
            .collect::<Vec<_>>()
            .join("\n")
    );
}
