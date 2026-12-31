use super::{FINAL_REPLY_INSTRUCTIONS, FinalReply, message};
use crate::{EngineEvent, LiveKind};
use artisan_api::{ItemKind, Phase, Status};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
struct Screen {
    items: BTreeMap<String, (String, Phase, Status)>,
}

impl Screen {
    fn apply(&mut self, events: Vec<EngineEvent>) {
        for event in events {
            match event {
                EngineEvent::Item {
                    key,
                    status,
                    kind: ItemKind::AssistantMessage { text, phase },
                    ..
                } => {
                    let settled = text.inline().unwrap().to_owned();
                    let shown = match self.items.remove(&key) {
                        Some((live, ..)) if !status.is_terminal() => live,
                        Some(_) | None => settled,
                    };
                    self.items.insert(key, (shown, phase, status));
                }
                EngineEvent::Live {
                    target: LiveKind::Text { key },
                    text,
                    append,
                } => {
                    let (shown, ..) = self.items.get_mut(&key).unwrap();
                    if !append {
                        shown.clear();
                    }
                    shown.push_str(&text);
                }
                EngineEvent::Status { key, status } => {
                    self.items.get_mut(&key).unwrap().2 = status;
                }
                EngineEvent::Session { .. }
                | EngineEvent::SessionGone
                | EngineEvent::Model { .. }
                | EngineEvent::Title { .. }
                | EngineEvent::Item { .. }
                | EngineEvent::Image { .. }
                | EngineEvent::Live { .. }
                | EngineEvent::Usage(_)
                | EngineEvent::Commands(_)
                | EngineEvent::McpServers(_)
                | EngineEvent::InputAccepted { .. }
                | EngineEvent::Superseded { .. }
                | EngineEvent::Parked { .. } => panic!("the filter only sends messages here"),
            }
        }
    }

    fn texts(&self) -> Vec<(&str, Phase, Status)> {
        self.items
            .values()
            .map(|(text, phase, status)| (text.as_str(), *phase, *status))
            .collect()
    }
}

fn opened(filter: &mut FinalReply, screen: &mut Screen) {
    screen.apply(filter.normalize(vec![message(
        "m".to_owned(),
        None,
        Status::Running,
        String::new(),
        Phase::Commentary,
    )]));
}

fn streamed(filter: &mut FinalReply, screen: &mut Screen, chunk: &str) {
    screen.apply(filter.normalize(vec![EngineEvent::Live {
        target: LiveKind::Text {
            key: "m".to_owned(),
        },
        text: chunk.to_owned(),
        append: true,
    }]));
}

fn settled(filter: &mut FinalReply, screen: &mut Screen, text: &str, phase: Phase) {
    screen.apply(filter.normalize(vec![message(
        "m".to_owned(),
        None,
        Status::Done,
        text.to_owned(),
        phase,
    )]));
}

#[test]
fn the_reply_is_final_while_it_streams_and_no_piece_of_the_marker_shows() {
    let text = "[[artisan:final]]\n\nFixed it.\n[[a link]] stays.";
    let mut filter = FinalReply::default();
    let mut screen = Screen::default();
    opened(&mut filter, &mut screen);
    for character in text.chars() {
        streamed(&mut filter, &mut screen, &character.to_string());
        let (shown, phase, _) = screen.texts()[0];
        assert!(
            "Fixed it.\n[[a link]] stays.".starts_with(shown),
            "the marker leaked: {shown:?}"
        );
        assert!(shown.is_empty() || phase == Phase::Final, "{shown:?}");
    }
    settled(&mut filter, &mut screen, text, Phase::Commentary);
    assert_eq!(
        screen.texts(),
        [("Fixed it.\n[[a link]] stays.", Phase::Final, Status::Done)]
    );
}

#[test]
fn notes_written_before_the_marker_are_collapsed_apart_from_the_reply() {
    let text = "The tests pass.\n\n[[artisan:final]]\nFixed it.";
    let mut filter = FinalReply::default();
    let mut screen = Screen::default();
    opened(&mut filter, &mut screen);
    streamed(&mut filter, &mut screen, "The tests pass.\n\n[[artisan:fi");
    streamed(&mut filter, &mut screen, "nal]]\nFixed");
    assert_eq!(
        screen.texts(),
        [
            ("The tests pass.", Phase::Commentary, Status::Done),
            ("Fixed", Phase::Final, Status::Running),
        ]
    );
    settled(&mut filter, &mut screen, text, Phase::Final);
    assert_eq!(
        screen.texts(),
        [
            ("The tests pass.", Phase::Commentary, Status::Done),
            ("Fixed it.", Phase::Final, Status::Done),
        ]
    );
}

#[test]
fn stopping_mid_reply_stops_the_reply_and_not_the_notes_before_it() {
    let mut filter = FinalReply::default();
    let mut screen = Screen::default();
    opened(&mut filter, &mut screen);
    streamed(
        &mut filter,
        &mut screen,
        "Checked.\n[[artisan:final]]\nHalf a rep",
    );
    screen.apply(filter.normalize(vec![EngineEvent::Status {
        key: "m".to_owned(),
        status: Status::Cancelled,
    }]));
    assert_eq!(
        screen.texts(),
        [
            ("Checked.", Phase::Commentary, Status::Done),
            ("Half a rep", Phase::Final, Status::Cancelled),
        ]
    );
}

#[test]
fn a_marker_quoted_in_code_is_ordinary_text() {
    for text in [
        "Write `[[artisan:final]]` first.",
        "Like this:\n```text\n[[artisan:final]]\nDone.\n```\nThat's all.",
        "~~~~\n~~~\n[[artisan:final]]\n~~~~",
        "Like this:\n\n    [[artisan:final]]",
    ] {
        let mut filter = FinalReply::default();
        let mut screen = Screen::default();
        opened(&mut filter, &mut screen);
        streamed(&mut filter, &mut screen, text);
        settled(&mut filter, &mut screen, text, Phase::Final);
        assert_eq!(screen.texts(), [(text, Phase::Final, Status::Done)]);
    }
}

#[test]
fn a_marker_with_nothing_after_it_does_not_hide_the_message() {
    let mut filter = FinalReply::default();
    let mut screen = Screen::default();
    opened(&mut filter, &mut screen);
    let text = "Fixed it.\n\n[[artisan:final]]";
    streamed(&mut filter, &mut screen, text);
    settled(&mut filter, &mut screen, text, Phase::Final);
    assert_eq!(
        screen.texts(),
        [
            ("Fixed it.", Phase::Final, Status::Done),
            ("", Phase::Final, Status::Done),
        ]
    );
}

#[test]
fn the_marker_the_instructions_teach_is_the_one_that_is_understood() {
    let marker = FINAL_REPLY_INSTRUCTIONS
        .lines()
        .find(|line| line.starts_with("[["))
        .unwrap();
    let mut filter = FinalReply::default();
    let mut screen = Screen::default();
    opened(&mut filter, &mut screen);
    settled(
        &mut filter,
        &mut screen,
        &format!("{marker}\nFixed it."),
        Phase::Commentary,
    );
    assert_eq!(screen.texts(), [("Fixed it.", Phase::Final, Status::Done)]);
}
