use artisan_api::EngineId;
use test_support::scenario::{Key, Modifiers, Opening, Role, Scenario};

#[test]
fn a_thread_forge_does_not_have_says_so_without_an_empty_state_or_a_retry() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("missing"));
    let settled = editor.settle("the missing thread", |view| {
        view.shows("This thread isn't on this Forge.")
    });
    assert!(
        !settled.contains("No messages yet."),
        "a missing thread isn't shown as an empty one:\n{settled}"
    );
    assert!(
        !settled.contains("Try again"),
        "nothing can bring a missing thread back:\n{settled}"
    );
    insta::assert_snapshot!(settled);
}

#[test]
fn a_thread_on_a_stopped_forge_turns_read_only_while_another_forge_is_live() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .forge("Studio")
        .thread("thread-b", "Studio work")
        .open(Opening::Thread("thread-a"));
    editor.shows("No messages yet.");
    editor.stop_forge();
    let settled = editor.settle("the thread to turn read-only", |view| {
        view.shows("Until then this thread is read-only.")
            && view.shows("Forge isn't running.")
            && view.shows("Forge is unavailable")
            && view.find(Role::TextInput, "Message").is_none()
    });
    assert!(
        settled.contains("Studio work"),
        "the live Forge's threads stay listed:\n{settled}"
    );
    assert_eq!(editor.engine().launches(), 0, "nothing reached the engine");
}

#[test]
fn a_window_with_no_forge_left_tells_assistive_tech_why() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.shows("No messages yet.");
    editor.stop_forge();
    let settled = editor.settle("the loading screen to explain", |view| {
        !view.shows("No messages yet.")
            && (view.shows("We'll reconnect as soon as it's back online.")
                || view.shows("We're doing everything we can to get it back online.")
                || view.shows("We're starting it back up for you."))
    });
    assert!(
        !settled.contains("read-only"),
        "the loading screen replaces the whole workspace:\n{settled}"
    );
}

#[test]
fn the_loading_screen_closes_a_command_palette_left_open_over_the_workspace() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.shows("No messages yet.");
    editor.press(Key::Char('k'), Modifiers::CONTROL);
    editor.settle("the palette to open", |view| {
        view.part(Role::Dialog, Some("Search threads and commands"))
            .is_some()
    });
    editor.stop_forge();
    let settled = editor.settle("the loading screen to replace the palette", |view| {
        view.part(Role::Dialog, Some("Search threads and commands"))
            .is_none()
            && (view.shows("We'll reconnect as soon as it's back online.")
                || view.shows("We're doing everything we can to get it back online.")
                || view.shows("We're starting it back up for you."))
    });
    assert!(
        !settled.contains("Search threads and commands"),
        "no palette floats over the loading screen:\n{settled}"
    );
}

#[test]
fn a_transcript_page_forge_fails_to_send_shows_one_problem_in_the_thread_with_a_retry() {
    const HEADLINE: &str = "Couldn't load earlier messages. Forge couldn't be reached.";
    let mut scenario =
        Scenario::replaying(EngineId::Claude, "reply").thread("thread-a", "Greeting");
    for turn in 1..=150 {
        scenario = scenario.exchange(
            "thread-a",
            &format!("Question {turn}"),
            &format!("Answer {turn}"),
        );
    }
    let mut editor = scenario
        .forge("Studio")
        .thread("thread-b", "Studio work")
        .open(Opening::Thread("thread-a"));
    editor.shows("Answer 150");
    editor.stop_forge();
    editor.settle("the thread to turn read-only", |view| {
        view.find_showing(Role::Label, "Until then this thread is read-only.")
            .is_some()
            && view.find_showing(Role::List, "Answer").is_some()
    });
    for _ in 0..80 {
        if editor.view(|view| view.shows(HEADLINE)) {
            break;
        }
        editor.wheel(Role::List, "Answer", -400.0);
    }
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
            view.find_showing(Role::Label, "Until then this thread is read-only.")
                .and_then(|found| found.bounds)
        })
        .expect("the read-only note stands in for the composer");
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
