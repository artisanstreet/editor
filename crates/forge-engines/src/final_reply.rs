mod marker;

use crate::{EngineEvent, LiveKind};
use artisan_api::{ItemKind, Phase, Status};
use marker::{Piece, Scanner};
use std::collections::HashMap;

pub(crate) use marker::without_marker;

pub const FINAL_REPLY_INSTRUCTIONS: &str = include_str!("final_reply/instructions.md");

#[derive(Debug, Default)]
pub(crate) struct FinalReply {
    texts: HashMap<String, Text>,
    scopes: Scopes,
}

#[derive(Debug, Default)]
struct Scopes {
    thread: Scope,
    agents: HashMap<String, Scope>,
}

#[derive(Debug, Default)]
struct Text {
    parent: Option<String>,
    scanner: Scanner,
    body: Body,
}

#[derive(Debug)]
enum Body {
    Notes(String),
    Reply { key: String, silent: bool },
}

impl Default for Body {
    fn default() -> Self {
        Self::Notes(String::new())
    }
}

#[derive(Debug, Default)]
struct Scope {
    turn: Turn,
    shown: Vec<Shown>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Turn {
    #[default]
    Unmarked,
    Marked,
    WorkedSinceMarked,
}

#[derive(Debug)]
struct Shown {
    key: String,
    text: String,
}

impl Scopes {
    fn of(&mut self, parent: Option<&str>) -> &mut Scope {
        match parent {
            Some(agent) => self.agents.entry(agent.to_owned()).or_default(),
            None => &mut self.thread,
        }
    }
}

impl FinalReply {
    pub(crate) fn normalize(&mut self, events: Vec<EngineEvent>) -> Vec<EngineEvent> {
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            self.push(event, &mut out);
        }
        out
    }

    #[expect(
        clippy::expect_used,
        reason = "decoders emit inline text; storage happens after normalising"
    )]
    pub(crate) fn push(&mut self, event: EngineEvent, out: &mut Vec<EngineEvent>) {
        match event {
            EngineEvent::Live {
                target: LiveKind::Text { key },
                text,
                append,
            } => self.live(&key, &text, append, out),
            EngineEvent::Item {
                key,
                parent,
                status,
                kind: ItemKind::AssistantMessage { text, phase },
            } => {
                if status.is_terminal() {
                    let text = text
                        .inline()
                        .expect("invariant: decoder assistant text is inline before storage");
                    self.settle(key, parent, status, text, phase, out);
                } else {
                    self.texts.insert(
                        key.clone(),
                        Text {
                            parent: parent.clone(),
                            ..Text::default()
                        },
                    );
                    out.push(EngineEvent::Item {
                        key,
                        parent,
                        status,
                        kind: ItemKind::AssistantMessage { text, phase },
                    });
                }
            }
            EngineEvent::Status { key, status } if status.is_terminal() => {
                let key = match self.texts.remove(&key).map(|text| text.body) {
                    Some(Body::Reply { key, .. }) => key,
                    Some(Body::Notes(_)) | None => key,
                };
                out.push(EngineEvent::Status { key, status });
            }
            EngineEvent::Item {
                key,
                parent,
                status,
                kind: kind @ (ItemKind::Tool { .. } | ItemKind::Agent { .. }),
            } => {
                self.work_began(parent.as_deref());
                out.push(EngineEvent::Item {
                    key,
                    parent,
                    status,
                    kind,
                });
            }
            EngineEvent::Session { .. }
            | EngineEvent::SessionGone
            | EngineEvent::Model { .. }
            | EngineEvent::Title { .. }
            | EngineEvent::Item { .. }
            | EngineEvent::Image { .. }
            | EngineEvent::Status { .. }
            | EngineEvent::Live { .. }
            | EngineEvent::Usage(_)
            | EngineEvent::Commands(_)
            | EngineEvent::McpServers(_)
            | EngineEvent::InputAccepted { .. }
            | EngineEvent::Parked { .. } => out.push(event),
        }
    }

    pub(crate) fn work_began(&mut self, parent: Option<&str>) {
        let scope = self.scopes.of(parent);
        if scope.turn == Turn::Marked {
            scope.turn = Turn::WorkedSinceMarked;
        }
    }

    pub(crate) fn turn_ended(&mut self) {
        self.scopes.thread.turn = Turn::Unmarked;
        self.scopes.agents.clear();
    }

    pub(crate) fn keep_shown(&mut self) {
        self.scopes = Scopes::default();
    }

    fn live(&mut self, key: &str, chunk: &str, append: bool, out: &mut Vec<EngineEvent>) {
        if !self.texts.contains_key(key) {
            self.texts.insert(key.to_owned(), Text::default());
        }
        let Some(text) = self.texts.get_mut(key) else {
            unreachable!("invariant: the text {key} was just opened");
        };
        let mut replacing = !append;
        let mut rereading = false;
        if !append {
            text.scanner = Scanner::default();
            match &mut text.body {
                Body::Notes(notes) => notes.clear(),
                Body::Reply { .. } => rereading = true,
            }
        }
        let mut said = false;
        for piece in text.scanner.push(chunk) {
            match (piece, &mut text.body) {
                (Piece::Words(_), Body::Reply { .. }) if rereading => {}
                (Piece::Words(words), Body::Notes(notes)) => {
                    notes.push_str(&words);
                    out.push(live_text(key, words, !replacing));
                    replacing = false;
                    said = true;
                }
                (Piece::Words(words), Body::Reply { key, silent }) => {
                    let append = !std::mem::take(silent) && !replacing;
                    out.push(live_text(key, words, append));
                    replacing = false;
                    said = true;
                }
                (Piece::Marker, Body::Reply { .. }) => rereading = false,
                (Piece::Marker, Body::Notes(notes)) => {
                    let reply = reply_key(key, notes);
                    if reply != key {
                        out.push(message(
                            key.to_owned(),
                            text.parent.clone(),
                            Status::Done,
                            notes.trim_end().to_owned(),
                            Phase::Commentary,
                        ));
                    }
                    out.push(message(
                        reply.clone(),
                        text.parent.clone(),
                        Status::Running,
                        String::new(),
                        Phase::Final,
                    ));
                    self.scopes.of(text.parent.as_deref()).turn = Turn::Marked;
                    text.body = Body::Reply {
                        key: reply,
                        silent: true,
                    };
                    replacing = false;
                    said = true;
                }
            }
        }
        if !append && !said {
            let key = match &text.body {
                Body::Notes(_) => key,
                Body::Reply { key, .. } => key,
            };
            out.push(live_text(key, String::new(), false));
        }
    }

    fn settle(
        &mut self,
        key: String,
        parent: Option<String>,
        status: Status,
        text: &str,
        phase: Phase,
        out: &mut Vec<EngineEvent>,
    ) {
        let opened = match self.texts.remove(&key).map(|text| text.body) {
            Some(Body::Reply { key, .. }) => Some(key),
            Some(Body::Notes(_)) | None => None,
        };
        let split = opened.as_ref().is_some_and(|reply| *reply != key);
        let scope = self.scopes.of(parent.as_deref());
        let marked = marker::split(text);
        if let Some((notes, reply)) = &marked
            && !reply.trim().is_empty()
        {
            let reply_key = reply_key(&key, notes);
            if reply_key != key && !split {
                out.push(message(
                    key,
                    parent.clone(),
                    status,
                    notes.trim_end().to_owned(),
                    Phase::Commentary,
                ));
            }
            if scope.turn == Turn::Unmarked {
                scope.turn = Turn::Marked;
            }
            out.push(message(
                reply_key.clone(),
                parent.clone(),
                status,
                reply.clone(),
                Phase::Final,
            ));
            if status == Status::Done {
                let replaced = std::mem::replace(
                    &mut scope.shown,
                    vec![Shown {
                        key: reply_key,
                        text: reply.clone(),
                    }],
                );
                out.extend(replaced.into_iter().map(|shown| {
                    message(
                        shown.key,
                        parent.clone(),
                        Status::Done,
                        shown.text,
                        Phase::Commentary,
                    )
                }));
            }
            return;
        }
        let text = if let Some((notes, _)) = marked {
            scope.turn = Turn::Unmarked;
            notes.trim_end().to_owned()
        } else {
            text.to_owned()
        };
        if split && let Some(reply) = opened {
            out.push(message(
                reply,
                parent.clone(),
                status,
                String::new(),
                Phase::Final,
            ));
        }
        let phase = match scope.turn {
            Turn::WorkedSinceMarked => Phase::Commentary,
            Turn::Unmarked | Turn::Marked => phase,
        };
        if status == Status::Done && phase == Phase::Final && !text.trim().is_empty() {
            scope.shown.push(Shown {
                key: key.clone(),
                text: text.clone(),
            });
        }
        out.push(message(key, parent, status, text, phase));
    }
}

fn reply_key(key: &str, notes: &str) -> String {
    if notes.trim().is_empty() {
        key.to_owned()
    } else {
        format!("{key}:final")
    }
}

fn live_text(key: &str, text: String, append: bool) -> EngineEvent {
    EngineEvent::Live {
        target: LiveKind::Text {
            key: key.to_owned(),
        },
        text,
        append,
    }
}

fn message(
    key: String,
    parent: Option<String>,
    status: Status,
    text: String,
    phase: Phase,
) -> EngineEvent {
    EngineEvent::Item {
        key,
        parent,
        status,
        kind: ItemKind::AssistantMessage {
            text: text.into(),
            phase,
        },
    }
}

#[cfg(test)]
#[path = "../tests/final_reply/unit.rs"]
mod tests;
