use artisan_api::EngineId;
use test_support::scenario::{Key, Modifiers, NamedKey, Opening, Role, Scenario};

const COMPOSER: &str = "Message";

#[track_caller]
fn assert_focus_returns_to_the_composer(editor: &test_support::scenario::Editor, after: &str) {
    let focused = editor.view(|view| view.focused());
    assert!(
        focused.as_ref().is_some_and(|focused| {
            focused.role == Role::MultilineTextInput
                && focused.label.as_deref() == Some(COMPOSER)
                && !focused.disabled
        }),
        "focus returns to the composer after {after}, not {focused:?}"
    );
}

#[test]
fn a_revisited_thread_reads_out_its_history_and_offers_the_composer() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .exchange(
            "thread-a",
            "What does the parser do?",
            "It turns text into tokens.",
        )
        .open(Opening::Thread("thread-a"));
    insta::assert_snapshot!(editor.shows("It turns text into tokens."));
}

#[test]
fn a_message_sent_from_the_composer_streams_its_reply_into_the_thread() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.type_text("Say hello");
    insta::assert_snapshot!(
        "drafted",
        editor.settle("the draft to enable Send", |view| {
            view.find(Role::Button, "Send message")
                .is_some_and(|send| !send.disabled)
        })
    );
    editor.click(Role::Button, "Send message");
    editor.settle("the sent message to leave the composer", |view| {
        view.shows("Say hello")
            && view
                .find(Role::MultilineTextInput, COMPOSER)
                .is_some_and(|composer| !composer.disabled)
    });
    assert_focus_returns_to_the_composer(&editor, "Send");
    insta::assert_snapshot!(
        "replied",
        editor.settle_on(
            "the reply to finish",
            |view| {
                view.shows("Hello from the replay.") && view.find(Role::Button, "Stop").is_none()
            },
            |view| view.part_showing(Role::List, "Hello from the replay.")
        )
    );
    assert!(
        editor.view(|view| view
            .find(Role::MultilineTextInput, COMPOSER)
            .is_some_and(|input| input.value.as_deref().is_none_or(str::is_empty))),
        "the sent draft leaves the composer"
    );
    assert_eq!(editor.engine().launches(), 1, "one message runs one turn");
}

#[test]
fn a_draft_set_by_assistive_tech_can_be_sent() {
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Greeting")
        .open(Opening::Thread("thread-a"));
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.set_value(Role::MultilineTextInput, COMPOSER, "Say hello");
    editor.settle("the set draft to enable Send", |view| {
        view.find(Role::Button, "Send message")
            .is_some_and(|send| !send.disabled)
    });
    editor.activate(Role::Button, "Send message");
    editor.settle("the reply to finish", |view| {
        view.shows("Hello from the replay.") && view.find(Role::Button, "Stop").is_none()
    });
    assert_eq!(editor.engine().launches(), 1, "the set draft runs one turn");
}

#[test]
fn stop_ends_the_turn_and_continue_picks_the_work_back_up() {
    let mut editor = Scenario::replaying(EngineId::Claude, "stop-before-acknowledgement")
        .thread("thread-a", "Parser")
        .open(Opening::Thread("thread-a"));
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.type_text("Refactor the parser");
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    insta::assert_snapshot!(
        "working",
        editor.settle("the turn to start", |view| {
            view.find(Role::Button, "Stop").is_some() && view.shows("Refactor the parser")
        })
    );
    editor.click(Role::Button, "Stop");
    insta::assert_snapshot!(
        "stopped",
        editor.settle("the turn to stop", |view| {
            view.find(Role::Button, "Continue where it stopped")
                .is_some()
                && view.shows("Stopped after")
        })
    );
    assert_focus_returns_to_the_composer(&editor, "Stop");
    editor.click(Role::Button, "Continue where it stopped");
    insta::assert_snapshot!(
        "continued",
        editor.settle("the continued turn to finish", |view| {
            view.shows("Picked the parser refactor back up.")
                && view.find(Role::Button, "Stop").is_none()
        })
    );
    assert_focus_returns_to_the_composer(&editor, "Continue");
    assert_eq!(
        editor.engine().launches(),
        2,
        "the stopped turn and its continuation each run the engine"
    );
}

#[test]
fn stopping_returns_a_queued_message_to_the_composer_instead_of_dropping_it() {
    let mut editor = Scenario::replaying(EngineId::Claude, "stop-with-queued-message")
        .thread("thread-a", "Parser")
        .open(Opening::Thread("thread-a"));
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.type_text("Refactor the parser");
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    editor.settle("the turn to start", |view| {
        view.find(Role::Button, "Stop").is_some()
    });
    editor.type_text("Also rename the module");
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    editor.settle(
        "Claude to work with the second message still unread",
        |view| {
            view.shows("Reading the parser before changing it.")
                && view
                    .find(Role::MultilineTextInput, COMPOSER)
                    .is_some_and(|composer| composer.value.as_deref().is_none_or(str::is_empty))
        },
    );
    editor.click(Role::Button, "Stop");
    editor.settle("the queued message to come back", |view| {
        view.shows("Stopped after")
            && !view.shows("Not sent")
            && view
                .find(Role::MultilineTextInput, COMPOSER)
                .is_some_and(|composer| composer.value.as_deref() == Some("Also rename the module"))
            && view.find(Role::Button, "Send message").is_some()
    });
    assert_eq!(
        editor.engine().launches(),
        1,
        "stopping with a queued message runs no further turn"
    );
}

#[test]
fn an_approval_answered_in_the_thread_lets_the_turn_finish() {
    let mut editor = Scenario::replaying(EngineId::OpenCode, "permission")
        .thread("thread-a", "Echo")
        .open(Opening::Thread("thread-a"));
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.type_text("Echo hello");
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    insta::assert_snapshot!(
        "asking",
        editor.settle("the command to wait for approval", |view| {
            view.find(Role::Button, "Yes").is_some()
                && view.shows("Waiting for you")
                && view.shows("OpenCode is waiting for you")
                && view.find(Role::Button, "Stop").is_some()
        })
    );
    editor.click(Role::Button, "Yes");
    insta::assert_snapshot!(
        "answered",
        editor.settle_on(
            "the approved turn to finish",
            |view| {
                view.find(Role::Button, "Yes").is_none()
                    && view.find(Role::Button, "Stop").is_none()
                    && view
                        .find(Role::Button, "Send message")
                        .is_some_and(|send| send.disabled)
                    && view
                        .find_showing(Role::List, "It printed hello.")
                        .is_some_and(|list| list.focused)
            },
            |view| view.part_showing(Role::List, "It printed hello.")
        )
    );
}

fn open_stored_reply(count: usize) -> test_support::scenario::Editor {
    let sections = (0..count)
        .map(|i| {
            let number = i + 1;
            let sentence = "The text should stay in view while adjacent paragraphs are measured. ";
            format!("### Measurement {number}\n\nCheck {number} for legibility. Return to the same line after the view moves. {}", sentence.repeat(i % 4))
        })
        .collect::<Vec<_>>();
    open_sections(&sections)
}

fn open_sections(sections: &[String]) -> test_support::scenario::Editor {
    let count = sections.len();
    let mut editor = Scenario::replaying(EngineId::Claude, "reply")
        .thread("thread-a", "Reading")
        .exchange("thread-a", "Show the results", &sections.join("\n\n"))
        .exchange("thread-a", "Compare sample 39", "Final measurement.")
        .open(Opening::Thread("thread-a"));
    editor.shows(&format!("Measurement {count}"));
    editor
}

fn above_bottom(view: test_support::scenario::View<'_>) -> f64 {
    let scroll = view
        .find_showing(Role::List, "Measurement")
        .expect("readable sections remain in view")
        .scroll
        .expect("the reply is scrollable");
    scroll.y_max - scroll.y
}

fn check_movement(last: &std::cell::Cell<f64>, actual: f64, expected: f64) {
    let previous = last.replace(actual);
    assert!(
        (previous.min(expected) - 0.05..=previous.max(expected) + 0.05).contains(&actual),
        "scrolling toward {expected} px jumped from {previous} to {actual}"
    );
}

fn scroll_stored_reply(editor: &mut test_support::scenario::Editor, distance: f32) -> f64 {
    scroll_stored_steps(editor, &[distance])
}

fn scroll_stored_steps(editor: &mut test_support::scenario::Editor, distances: &[f32]) -> f64 {
    let initial = editor.view(|view| above_bottom(*view));
    let mut expected = initial;
    let last = std::cell::Cell::new(initial);
    for &distance in distances {
        expected -= f64::from(distance);
        editor.wheel(Role::List, "Measurement", distance);
        check_movement(&last, editor.view(|view| above_bottom(*view)), expected);
    }
    editor.settle(
        &format!("the section {expected} px above the end"),
        |view| {
            let actual = above_bottom(*view);
            check_movement(&last, actual, expected);
            (actual - expected).abs() < 0.05 && !view.shows("Loading content")
        },
    );
    editor.view(|view| above_bottom(*view))
}

#[test]
fn scrolling_through_a_stored_reply_uses_the_height_of_the_text_that_arrives() {
    let mut editor = open_stored_reply(250);
    let mut expected = 0.0;
    for distance in [-117.0, -1581.0, -1769.0, -1489.0, 1489.0, 1769.0, 1581.0] {
        let actual = scroll_stored_reply(&mut editor, distance);
        expected -= f64::from(distance);
        assert!(
            (actual - expected).abs() < 0.05,
            "after {distance} expected {expected} px above the bottom, got {actual}"
        );
    }
    assert!(editor.view(|view| view.shows("Compare sample 39")));
}

#[test]
fn more_wheel_input_while_loading_a_stored_reply_preserves_the_combined_distance() {
    let mut editor = open_stored_reply(100);
    let start = scroll_stored_reply(&mut editor, -117.0);
    let steps = [-1581.0, -1769.0, -1489.0, -6789.0, -137.0];
    let far = scroll_stored_steps(&mut editor, &steps);
    assert!((far - start - 11765.0).abs() < 0.05);
    let returned = scroll_stored_steps(&mut editor, &[137.0, 6789.0, 1489.0, 1769.0, 1581.0]);
    assert!((returned - start).abs() < 0.05);
    assert!(editor.view(|view| view.shows("Compare sample 39")));
}

#[test]
fn reversing_direction_while_loading_a_stored_reply_discards_the_previous_movement() {
    let mut editor = open_stored_reply(250);
    scroll_stored_reply(&mut editor, -117.0);
    editor.wheel(Role::List, "Measurement", -6789.0);
    let paused = editor.view(|view| above_bottom(*view));
    let final_position = scroll_stored_reply(&mut editor, 73.0);
    assert!((final_position - (paused - 73.0)).abs() < 0.05);
}

#[test]
fn a_fling_longer_than_a_stored_reply_estimate_keeps_its_full_distance() {
    let mut editor = open_stored_reply(100);
    scroll_stored_reply(&mut editor, -117.0);
    scroll_stored_reply(&mut editor, -6789.0);
    let returned = scroll_stored_reply(&mut editor, 6789.0);
    assert!((returned - 117.0).abs() < 0.05);
    assert!(editor.view(|view| view.shows("Compare sample 39")));
}

#[test]
fn scrolling_across_the_window_of_a_stored_reply_preserves_the_visible_headings() {
    let sections = (1..=670)
        .map(|number| {
            format!("### Measurement {number}\n\nA single short line for section {number}.")
        })
        .collect::<Vec<_>>();
    let mut editor = open_sections(&sections);
    scroll_stored_reply(&mut editor, -117.0);
    let heading = |view: &test_support::scenario::View<'_>, number: u16| {
        view.find(Role::Heading, &format!("Measurement {number}"))
            .and_then(|found| found.bounds)
            .map(|bounds| bounds.y0)
    };
    let start = editor.view(|view| heading(view, 669)).unwrap();
    let height = start - editor.view(|view| heading(view, 668)).unwrap();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the measured height of 41 short sections fits the wheel's pixel range"
    )]
    let distance = height.mul_add(41.0, 1.0) as f32;
    let last = std::cell::Cell::new(0.0);
    for step in 1..=20_u16 {
        let index = step.min(20 - step);
        let number = 669 - 41 * index;
        let delta = if step <= 10 { -distance } else { distance };
        editor.wheel(Role::List, "Measurement", delta);
        let expected = start + f64::from(index);
        let position = |view: &test_support::scenario::View<'_>| {
            let clip = view
                .find_showing(Role::List, "Measurement")
                .and_then(|list| list.bounds)
                .expect("the transcript stays on screen");
            let mut offsets = view.all(Role::Heading).into_iter().filter_map(|heading| {
                let bounds = heading
                    .bounds
                    .filter(|bounds| bounds.y1 > clip.y0 && bounds.y0 < clip.y1)?;
                let section = heading
                    .label?
                    .strip_prefix("Measurement ")?
                    .parse::<u16>()
                    .expect("a numbered heading");
                Some((669.0 - f64::from(section)).mul_add(height, bounds.y0 - start))
            });
            let offset = offsets
                .next()
                .expect("a section stays visible during the scroll");
            for other in offsets {
                assert!(
                    (other - offset).abs() < 0.05,
                    "visible headings disagree on the distance scrolled by {} px",
                    other - offset
                );
            }
            offset
        };
        let target = f64::from(distance) * f64::from(index);
        check_movement(&last, editor.view(position), target);
        editor.settle(
            &format!("section {number} to line up at {expected}"),
            |view| {
                check_movement(&last, position(view), target);
                heading(view, number).is_some_and(|top| (top - expected).abs() < 0.05)
                    && !view.shows("Loading content")
            },
        );
    }
}

#[test]
fn a_screen_reader_scrolls_back_through_the_transcript_and_it_stays_there() {
    use test_support::scenario::{Action, ActionData, Found};
    let mut scenario = Scenario::replaying(EngineId::Claude, "reply").thread("thread-a", "Long");
    for turn in 0..24 {
        scenario = scenario.exchange(
            "thread-a",
            &format!("Question {turn}"),
            &format!("Answer {turn}, long enough to fill a line of the transcript on its own."),
        );
    }
    let mut editor = scenario.open(Opening::Thread("thread-a"));
    editor.shows("Answer 23");
    let transcript =
        |view: &test_support::scenario::View<'_>| -> Option<Found> { view.scrollable(Role::List) };
    let at_end = editor
        .view(transcript)
        .expect("the transcript is a scrollable list");
    let scroll = at_end
        .scroll
        .expect("a scrollable list has a scroll position");
    let page = at_end.bounds.expect("the transcript has bounds").height() * 0.875;
    let expected = scroll.y_max - scroll.y + page;
    editor.assist(&at_end, Action::ScrollUp, None);
    editor.settle(
        "the transcript to stay where the screen reader scrolled it",
        |view| {
            transcript(view)
                .and_then(|list| list.scroll)
                .is_some_and(|scroll| (scroll.y_max - scroll.y - expected).abs() < 0.05)
        },
    );
    let paged = editor
        .view(transcript)
        .expect("the transcript is still a list");
    editor.assist(
        &paged,
        Action::SetScrollOffset,
        Some(ActionData::SetScrollOffset(test_support::scenario::Point {
            x: 0.0,
            y: 0.0,
        })),
    );
    editor.settle("the transcript to stay at its start", |view| {
        view.shows("Question 0")
            && transcript(view)
                .and_then(|list| list.scroll)
                .is_some_and(|scroll| scroll.y < 0.05)
    });
}

type Driven = test_support::scenario::Editor;

fn queue(editor: &mut Driven) {
    editor.press(Key::Named(NamedKey::Enter), Modifiers::SHIFT);
    editor.settle("the message to join the queue", |view| {
        view.find(Role::Button, "Remove queued message").is_some()
            && view
                .find(Role::MultilineTextInput, COMPOSER)
                .is_some_and(|composer| {
                    !composer.disabled && composer.value.as_deref().is_none_or(str::is_empty)
                })
    });
}

fn queue_leads_with(editor: &mut Driven, above: &str, below: &str) {
    editor.settle("the queue to take its new order", |view| {
        let top = |label: &str| {
            view.find(Role::Button, label)
                .and_then(|row| row.bounds)
                .map(|bounds| bounds.y0)
        };
        top(above)
            .zip(top(below))
            .is_some_and(|(above, below)| above < below)
    });
}

fn working_on_the_parser() -> (Driven, test_support::replay::Gate) {
    let mut editor = Scenario::replaying(EngineId::Claude, "queued-messages")
        .thread("thread-a", "Parser")
        .open(Opening::Thread("thread-a"));
    let first_turn = editor.engine().gate("first-turn");
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.type_text("Refactor the parser");
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    editor.settle("the turn to work", |view| {
        view.shows("Refactored the parser.") && view.find(Role::Button, "Stop").is_some()
    });
    (editor, first_turn)
}

#[test]
fn a_queued_message_is_edited_in_place_or_removed() {
    let (mut editor, _first_turn) = working_on_the_parser();
    editor.type_text("Add a test for it");
    queue(&mut editor);
    editor.click(Role::Button, "Add a test for it");
    editor.settle("the queued message to open for editing", |view| {
        view.focused()
            .is_some_and(|field| field.value.as_deref() == Some("Add a test for it"))
    });
    editor.type_text(" and run it");
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    editor.settle("escape to keep the message as it was", |view| {
        view.find(Role::Button, "Add a test for it").is_some()
    });
    editor.click(Role::Button, "Add a test for it");
    editor.settle("the queued message to open again", |view| {
        view.focused()
            .is_some_and(|field| field.value.as_deref() == Some("Add a test for it"))
    });
    editor.type_text(" and run it");
    editor.press(Key::Named(NamedKey::Enter), Modifiers::NONE);
    editor.settle("the edit to be saved in place", |view| {
        view.find(Role::Button, "Add a test for it and run it")
            .is_some()
    });
    editor.click(Role::Button, "Add a test for it and run it");
    editor.settle("the edited message to open", |view| {
        view.focused()
            .is_some_and(|field| field.value.as_deref() == Some("Add a test for it and run it"))
    });
    editor.type_text(" twice");
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.settle("clicking away to save the edit", |view| {
        view.find(Role::Button, "Add a test for it and run it twice")
            .is_some()
    });
    editor.click(Role::Button, "Remove queued message");
    editor.settle("the queued message to go", |view| {
        !view.shows("Add a test for it and run it twice")
    });
    let stop_edge = |editor: &mut test_support::scenario::Editor| {
        editor.settle("the stop button to show", |view| {
            view.find(Role::Button, "Stop").is_some()
        });
        editor.view(|view| {
            view.find(Role::Button, "Stop")
                .and_then(|stop| stop.bounds)
                .map(|bounds| bounds.x1)
                .expect("the stop button has bounds")
        })
    };
    let resting = stop_edge(&mut editor);
    editor.click(Role::MultilineTextInput, COMPOSER);
    editor.type_text(&"Check every parser error message ".repeat(6));
    queue(&mut editor);
    let beside_long_message = stop_edge(&mut editor);
    assert!(
        (resting - beside_long_message).abs() < 0.5,
        "a long queued message leaves the composer in place, it moved from {resting} to {beside_long_message}"
    );
    editor.click(Role::Button, "Remove queued message");
    editor.settle("the long queued message to go", |view| {
        view.find(Role::Button, "Remove queued message").is_none()
    });
}

#[test]
fn queued_messages_run_one_per_turn_in_the_order_they_are_dragged_into() {
    let (mut editor, first_turn) = working_on_the_parser();
    editor.type_text("Rename the module");
    queue(&mut editor);
    editor.type_text("Add a test for it");
    queue(&mut editor);
    editor.drag(
        (Role::Button, "Add a test for it"),
        &[(0.0, -12.0), (0.0, -30.0), (0.0, -42.0)],
        None,
    );
    queue_leads_with(&mut editor, "Add a test for it", "Rename the module");
    editor.finger(
        (Role::Button, "Rename the module"),
        &[(0.0, -12.0), (0.0, -30.0), (0.0, -42.0)],
    );
    queue_leads_with(&mut editor, "Rename the module", "Add a test for it");
    editor.press(Key::Named(NamedKey::Down), Modifiers::ALT);
    queue_leads_with(&mut editor, "Add a test for it", "Rename the module");
    editor.finger((Role::Button, "Rename the module"), &[]);
    editor.settle("a tap to open the message", |view| {
        view.focused()
            .is_some_and(|field| field.value.as_deref() == Some("Rename the module"))
    });
    editor.press(Key::Named(NamedKey::Escape), Modifiers::NONE);
    assert_eq!(
        editor.engine().launches(),
        1,
        "queued messages wait while the turn works"
    );
    drop(first_turn);
    editor.settle("both queued messages to run in their new order", |view| {
        view.shows("Added the test.")
            && view.shows("Renamed the module.")
            && view.find(Role::Button, "Stop").is_none()
            && view.find(Role::Button, "Remove queued message").is_none()
    });
    assert_eq!(
        editor.engine().launches(),
        3,
        "each queued message runs a turn of its own"
    );
}
