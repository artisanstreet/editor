use crate::command::Command;
use artisan_api::{BrowserId, ThreadId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PROTOCOL: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallId(pub(crate) u64);

impl Serialize for CallId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for CallId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map(Self)
            .map_err(|error: std::num::ParseIntError| {
                serde::de::Error::custom(format!(
                    "call id {text:?} was never sent by Forge: {error}"
                ))
            })
    }
}

impl std::fmt::Display for CallId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct PairRequest {
    pub(crate) share: String,
    pub(crate) identity: String,
    pub(crate) code_proof: String,
    pub(crate) product: String,
    #[serde(default)]
    pub(crate) replaces: Option<BrowserId>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct HelloRequest {
    pub(crate) browser: BrowserId,
    pub(crate) share: String,
    pub(crate) product: String,
}

#[derive(Deserialize)]
struct Versioned {
    protocol: u32,
}

pub(crate) enum Introduction {
    Pair(PairRequest),
    Hello(HelloRequest),
    OtherProtocol,
    Unreadable,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum IntroductionFrame {
    Pair(PairRequest),
    Hello(HelloRequest),
}

impl Introduction {
    pub(crate) fn parse(text: &str) -> Self {
        match serde_json::from_str::<Versioned>(text) {
            Ok(Versioned { protocol: PROTOCOL }) => {}
            Ok(Versioned { .. }) => return Self::OtherProtocol,
            Err(error) => return Self::unreadable(&error),
        }
        match serde_json::from_str::<IntroductionFrame>(text) {
            Ok(IntroductionFrame::Pair(request)) => Self::Pair(request),
            Ok(IntroductionFrame::Hello(request)) => Self::Hello(request),
            Err(error) => Self::unreadable(&error),
        }
    }

    fn unreadable(error: &serde_json::Error) -> Self {
        tracing::info!(
            category = category(error),
            "unreadable introduction from a browser"
        );
        Self::Unreadable
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ProveFrame {
    Prove { signature: String },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Ping,
    Result {
        id: CallId,
        ok: Option<Value>,
        error: Option<Failure>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FailureKind {
    NoTab,
    NotYours,
    TakenBack,
    ReadOnly,
    BlockedOrigin,
    StaleRef,
    NoRef,
    Timeout,
    Detached,
    Navigation,
    Navigated,
    Obstructed,
    Page,
    Invalid,
    Browser,
    #[serde(other)]
    Unknown,
}

impl std::fmt::Display for FailureKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoTab => "no_tab",
            Self::NotYours => "not_yours",
            Self::TakenBack => "taken_back",
            Self::ReadOnly => "read_only",
            Self::BlockedOrigin => "blocked_origin",
            Self::StaleRef => "stale_ref",
            Self::NoRef => "no_ref",
            Self::Timeout => "timeout",
            Self::Detached => "detached",
            Self::Navigation => "navigation",
            Self::Navigated => "navigated",
            Self::Obstructed => "obstructed",
            Self::Page => "page",
            Self::Invalid => "invalid",
            Self::Browser => "browser",
            Self::Unknown => "unknown",
        })
    }
}

impl FailureKind {
    const fn next_step(self) -> &'static str {
        match self {
            Self::Page => " Check the current page with snapshot before reusing a selector.",
            Self::ReadOnly => {
                " This restriction lasts for the life of the tab. Read it with snapshot or screenshot."
            }
            Self::Timeout => " Check the result with a fresh snapshot before repeating the action.",
            Self::NoTab
            | Self::NotYours
            | Self::TakenBack
            | Self::BlockedOrigin
            | Self::StaleRef
            | Self::NoRef
            | Self::Detached
            | Self::Navigation
            | Self::Navigated
            | Self::Obstructed
            | Self::Invalid
            | Self::Browser
            | Self::Unknown => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{kind}: {message}{next}", next = .kind.next_step())]
pub struct Failure {
    kind: FailureKind,
    message: String,
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Ok(Value),
    Failed(Failure),
}

#[derive(Debug)]
pub(crate) enum FromBrowser {
    Ping,
    Answer { id: CallId, outcome: Outcome },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FrameError {
    #[error("the browser sent a frame that isn't one Forge reads")]
    Shape(#[source] serde_json::Error),
    #[error("the browser's answer to call {id} isn't one Forge reads")]
    Garbled {
        id: CallId,
        #[source]
        source: serde_json::Error,
    },
    #[error("the browser answered call {id} with both a result and an error, or neither")]
    Answer { id: CallId },
}

impl FrameError {
    pub(crate) const fn call(&self) -> Option<CallId> {
        match self {
            Self::Shape(_) => None,
            Self::Garbled { id, .. } | Self::Answer { id } => Some(*id),
        }
    }

    pub(crate) fn category(&self) -> &'static str {
        match self {
            Self::Shape(source) | Self::Garbled { source, .. } => category(source),
            Self::Answer { .. } => "answer",
        }
    }

    pub(crate) fn unreadable(id: CallId) -> Outcome {
        Outcome::Failed(Failure {
            kind: FailureKind::Browser,
            message: format!("the browser's answer to call {id} couldn't be read"),
        })
    }
}

pub(crate) fn category(error: &serde_json::Error) -> &'static str {
    match error.classify() {
        serde_json::error::Category::Io => "io",
        serde_json::error::Category::Syntax => "syntax",
        serde_json::error::Category::Data => "data",
        serde_json::error::Category::Eof => "eof",
    }
}

#[derive(Deserialize)]
struct AnswerId {
    #[serde(rename = "type")]
    kind: String,
    id: CallId,
}

impl FromBrowser {
    pub(crate) fn parse(text: &str) -> Result<Self, FrameError> {
        Ok(
            match serde_json::from_str::<Frame>(text).map_err(
                |source| match serde_json::from_str::<AnswerId>(text) {
                    Ok(answer) if answer.kind == "result" => FrameError::Garbled {
                        id: answer.id,
                        source,
                    },
                    Ok(_) | Err(_) => FrameError::Shape(source),
                },
            )? {
                Frame::Ping => Self::Ping,
                Frame::Result { id, ok, error } => Self::Answer {
                    id,
                    outcome: match (ok, error) {
                        (Some(value), None) => Outcome::Ok(value),
                        (None, Some(failure)) => Outcome::Failed(failure),
                        (Some(_), Some(_)) | (None, None) => {
                            return Err(FrameError::Answer { id });
                        }
                    },
                },
            },
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Refusal {
    BadCode,
    ExpiredCode,
    Unpaired,
    BadKey,
    Malformed,
    Outdated,
    Replaced,
}

#[derive(Debug, Serialize)]
pub(crate) struct ThreadRef<'a> {
    pub(crate) id: &'a ThreadId,
    pub(crate) title: &'a str,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ToBrowser<'a> {
    Paired {
        browser: &'a BrowserId,
        forge: &'a str,
        share: &'a str,
        proof: &'a str,
    },
    Challenge {
        share: &'a str,
        signature: &'a str,
    },
    Welcome {
        forge_version: &'a str,
    },
    Refused {
        reason: Refusal,
        message: &'a str,
    },
    Pong,
    Call {
        id: CallId,
        thread: ThreadRef<'a>,
        command: &'a Command,
    },
    Cancel {
        id: CallId,
    },
}

impl ToBrowser<'_> {
    pub(crate) fn encode(&self) -> String {
        serde_json::to_string(self).expect("invariant: frames to the browser always serialize")
    }
}
