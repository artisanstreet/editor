use crate::command::ReplyShape;
use forge_mcp::Content;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize, Serialize)]
struct Page {
    tab: String,
    url: String,
    title: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Listing {
    tab: String,
    url: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    lent: bool,
    running: bool,
    waiting: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Tabs {
    tabs: Vec<Listing>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Opened {
    #[serde(flatten)]
    page: Page,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    loading: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Acted {
    #[serde(flatten)]
    page: Page,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    navigated: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Closed {
    closed: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Snapshot {
    #[serde(flatten)]
    page: Page,
    outline: String,
    truncated: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Screenshot {
    #[serde(flatten)]
    page: Page,
    png: String,
    width: u32,
    height: u32,
    #[serde(default)]
    cropped: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Waited {
    #[serde(flatten)]
    page: Page,
    found: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Located {
    pub(crate) url: String,
    pub(crate) document: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Evaluated {
    #[serde(flatten)]
    page: Page,
    value: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum HandoffOutcome {
    Continued,
    Closed,
    TakenBack,
    Timeout,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct HandedOff {
    #[serde(flatten)]
    page: Page,
    outcome: HandoffOutcome,
}

#[derive(Debug)]
pub(crate) enum Reply {
    Tabs(Tabs),
    Opened(Opened),
    Page(Acted),
    Closed(Closed),
    Snapshot(Snapshot),
    Screenshot(Screenshot),
    Eval(Evaluated),
    Located(Located),
    Waited(Waited),
    Handoff(HandedOff),
}

#[derive(Debug, thiserror::Error)]
#[error(
    "the extension's {shape:?} reply doesn't fit its shape: {category} error at line {line}, column {column}"
)]
pub struct ReplyShapeError {
    shape: ReplyShape,
    category: &'static str,
    line: usize,
    column: usize,
}

impl Reply {
    pub(crate) fn decode(shape: ReplyShape, value: Value) -> Result<Self, ReplyShapeError> {
        let wrap = |source: serde_json::Error| ReplyShapeError {
            shape,
            category: match source.classify() {
                serde_json::error::Category::Io => "io",
                serde_json::error::Category::Syntax => "syntax",
                serde_json::error::Category::Data => "data",
                serde_json::error::Category::Eof => "eof",
            },
            line: source.line(),
            column: source.column(),
        };
        Ok(match shape {
            ReplyShape::Tabs => Self::Tabs(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Opened => Self::Opened(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Page => Self::Page(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Closed => Self::Closed(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Snapshot => Self::Snapshot(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Screenshot => {
                Self::Screenshot(serde_json::from_value(value).map_err(wrap)?)
            }
            ReplyShape::Eval => Self::Eval(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Located => Self::Located(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Waited => Self::Waited(serde_json::from_value(value).map_err(wrap)?),
            ReplyShape::Handoff => Self::Handoff(serde_json::from_value(value).map_err(wrap)?),
        })
    }

    pub(crate) const fn handed_back(&self) -> bool {
        matches!(
            self,
            Self::Handoff(HandedOff {
                outcome: HandoffOutcome::Continued,
                ..
            })
        )
    }

    pub(crate) fn into_contents(self) -> Vec<Content> {
        match self {
            Self::Tabs(tabs) if tabs.tabs.is_empty() => vec![Content::Text(
                "No tabs yet. navigate opens one in the background.".to_owned(),
            )],
            Self::Tabs(tabs) => vec![json(&serde_json::json!({ "tabs": tabs.tabs }))],
            Self::Opened(opened) => vec![json(&opened)],
            Self::Page(acted) => vec![json(&acted)],
            Self::Closed(closed) => vec![Content::Text(format!("Closed {}.", closed.closed))],
            Self::Snapshot(snapshot) => {
                let mut text = format!(
                    "tab: {}\nurl: {}\ntitle: {}\n\n{}",
                    snapshot.page.tab, snapshot.page.url, snapshot.page.title, snapshot.outline
                );
                if snapshot.truncated {
                    text.push_str("\n\n(truncated: raise max_items for more)");
                }
                vec![Content::Text(text)]
            }
            Self::Screenshot(shot) => vec![
                json(&serde_json::json!({
                    "tab": shot.page.tab,
                    "url": shot.page.url,
                    "title": shot.page.title,
                    "width": shot.width,
                    "height": shot.height,
                    "cropped": shot.cropped,
                })),
                Content::Image {
                    mime_type: "image/png",
                    data: shot.png,
                },
            ],
            Self::Eval(evaluated) => vec![json(&evaluated)],
            Self::Located(located) => vec![json(&located)],
            Self::Waited(waited) => vec![json(&waited)],
            Self::Handoff(handed) => vec![json(&handed)],
        }
    }
}

fn json(value: &impl Serialize) -> Content {
    Content::Text(
        serde_json::to_string(value).expect("invariant: browser replies always serialize to JSON"),
    )
}
