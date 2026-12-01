use crate::command::Command;
use artisan_api::{BrowserId, ThreadId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const PROTOCOL: u32 = 1;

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
    pub(crate) protocol: u32,
    pub(crate) nonce: String,
    pub(crate) code_proof: String,
    pub(crate) name: String,
    pub(crate) product: String,
    #[serde(default)]
    pub(crate) replaces: Option<BrowserId>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Pair(PairRequest),
    Hello {
        protocol: u32,
        browser: BrowserId,
        nonce: String,
        product: String,
    },
    Prove {
        proof: String,
    },
    Ping,
    Result {
        id: CallId,
        ok: Option<Value>,
        error: Option<Failure>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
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

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, thiserror::Error)]
#[error("{kind}: {message}")]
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
    Pair(PairRequest),
    Hello {
        protocol: u32,
        browser: BrowserId,
        nonce: String,
        product: String,
    },
    Prove {
        proof: String,
    },
    Ping,
    Answer {
        id: CallId,
        outcome: Outcome,
    },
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
            Self::Shape(source) | Self::Garbled { source, .. } => match source.classify() {
                serde_json::error::Category::Io => "io",
                serde_json::error::Category::Syntax => "syntax",
                serde_json::error::Category::Data => "data",
                serde_json::error::Category::Eof => "eof",
            },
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
                Frame::Pair(request) => Self::Pair(request),
                Frame::Hello {
                    protocol,
                    browser,
                    nonce,
                    product,
                } => Self::Hello {
                    protocol,
                    browser,
                    nonce,
                    product,
                },
                Frame::Prove { proof } => Self::Prove { proof },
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
        key: &'a str,
        forge_version: &'a str,
        proof: &'a str,
    },
    Challenge {
        nonce: &'a str,
        proof: &'a str,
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
