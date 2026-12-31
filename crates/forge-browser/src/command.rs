use forge_runs::Refused;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

const SNAPSHOT_ITEMS: u32 = 400;
const SNAPSHOT_ITEMS_MAX: u32 = 4000;
const WAIT_DEFAULT_MS: u64 = 10_000;
const WAIT_MAX_MS: u64 = 60_000;
const HANDOFF_DEFAULT_MS: u64 = 300_000;
const HANDOFF_MAX_MS: u64 = 540_000;
const ANSWER_MARGIN: Duration = Duration::from_secs(15);
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Tab(String);

impl std::fmt::Display for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Ref(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HistoryAction {
    Back,
    Forward,
    Reload,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum ScrollTarget {
    Into {
        #[serde(rename = "ref")]
        target: Ref,
    },
    By {
        dy: i32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum WaitCondition {
    Text {
        text: String,
    },
    Url {
        url: String,
    },
    Element {
        #[serde(rename = "ref")]
        target: Ref,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Guardrails {
    #[serde(skip_serializing_if = "Option::is_none")]
    allowed_origins: Option<Vec<String>>,
    read_only: bool,
    keep_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Command {
    Tabs,
    Navigate {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        tab: Option<Tab>,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(flatten)]
        guardrails: Guardrails,
    },
    History {
        tab: Tab,
        action: HistoryAction,
    },
    Close {
        tab: Tab,
    },
    Snapshot {
        tab: Tab,
        max_items: u32,
    },
    Click {
        tab: Tab,
        #[serde(rename = "ref")]
        target: Ref,
        button: Button,
        count: u8,
    },
    Hover {
        tab: Tab,
        #[serde(rename = "ref")]
        target: Ref,
    },
    Fill {
        tab: Tab,
        #[serde(rename = "ref")]
        target: Ref,
        text: String,
        submit: bool,
    },
    Type {
        tab: Tab,
        text: String,
    },
    Press {
        tab: Tab,
        key: String,
    },
    Select {
        tab: Tab,
        #[serde(rename = "ref")]
        target: Ref,
        values: Vec<String>,
    },
    Scroll {
        tab: Tab,
        #[serde(flatten)]
        target: ScrollTarget,
    },
    WaitFor {
        tab: Tab,
        #[serde(flatten)]
        condition: WaitCondition,
        gone: bool,
        timeout_ms: u64,
    },
    Screenshot {
        tab: Tab,
        full_page: bool,
        #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
        target: Option<Ref>,
    },
    Locate {
        tab: Tab,
    },
    Eval {
        tab: Tab,
        expression: String,
        document: String,
    },
    Handoff {
        tab: Tab,
        message: String,
        timeout_ms: u64,
    },
}

#[derive(Deserialize)]
struct TabArgs {
    tab: String,
}

#[derive(Deserialize)]
struct NavigateArgs {
    url: String,
    tab: Option<String>,
    name: Option<String>,
    allowed_origins: Option<Vec<String>>,
    #[serde(default)]
    read_only: bool,
    #[serde(default)]
    keep_open: bool,
}

#[derive(Deserialize)]
struct HistoryArgs {
    tab: String,
    action: HistoryAction,
}

#[derive(Deserialize)]
struct SnapshotArgs {
    tab: String,
    max_items: Option<u32>,
}

#[derive(Deserialize)]
struct ClickArgs {
    tab: String,
    #[serde(rename = "ref")]
    target: String,
    #[serde(default)]
    button: Button,
    count: Option<u8>,
}

#[derive(Deserialize)]
struct RefArgs {
    tab: String,
    #[serde(rename = "ref")]
    target: String,
}

#[derive(Deserialize)]
struct FillArgs {
    tab: String,
    #[serde(rename = "ref")]
    target: String,
    text: String,
    #[serde(default)]
    submit: bool,
}

#[derive(Deserialize)]
struct TextArgs {
    tab: String,
    text: String,
}

#[derive(Deserialize)]
struct KeyArgs {
    tab: String,
    key: String,
}

#[derive(Deserialize)]
struct SelectArgs {
    tab: String,
    #[serde(rename = "ref")]
    target: String,
    values: Vec<String>,
}

#[derive(Deserialize)]
struct ScrollArgs {
    tab: String,
    #[serde(rename = "ref")]
    target: Option<String>,
    dy: Option<i32>,
}

#[derive(Deserialize)]
struct WaitArgs {
    tab: String,
    text: Option<String>,
    url: Option<String>,
    #[serde(rename = "ref")]
    target: Option<String>,
    #[serde(default)]
    gone: bool,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
struct ScreenshotArgs {
    tab: String,
    #[serde(default)]
    full_page: bool,
    #[serde(rename = "ref")]
    target: Option<String>,
}

#[derive(Deserialize)]
struct EvalArgs {
    tab: String,
    expression: String,
}

#[derive(Deserialize)]
struct HandoffArgs {
    tab: String,
    message: String,
    timeout_ms: Option<u64>,
}

fn args<T: serde::de::DeserializeOwned>(tool: &str, arguments: Value) -> Result<T, Refused> {
    serde_json::from_value(arguments)
        .map_err(|error| Refused(format!("{tool} arguments don't fit its schema: {error}")))
}

fn tab(text: &str) -> Result<Tab, Refused> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(Refused(
            "tab is empty; pass a tab id from navigate or tabs, or a name you gave a tab".into(),
        ));
    }
    Ok(Tab(trimmed.to_owned()))
}

fn element(text: &str) -> Result<Ref, Refused> {
    let trimmed = text.trim().trim_start_matches("ref=");
    let digits = trimmed.strip_prefix('e').unwrap_or("");
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(Refused(format!(
            "{text:?} isn't a ref; refs look like e12 and come from the latest snapshot"
        )));
    }
    Ok(Ref(trimmed.to_owned()))
}

fn web_url(text: &str) -> Result<String, Refused> {
    let url = text.trim();
    let refused = || {
        Refused(format!(
            "{url:?} isn't a web address; only http and https pages can be opened"
        ))
    };
    if url == "about:blank" {
        return Ok(url.to_owned());
    }
    if url.is_empty() || url.contains(char::is_whitespace) {
        return Err(refused());
    }
    if let Some((scheme, _)) = url.split_once("://")
        && !scheme.contains(['/', '?', '#'])
    {
        return if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            Ok(url.to_owned())
        } else {
            Err(refused())
        };
    }
    let authority = url.split(['/', '?', '#']).next().unwrap_or(url);
    let host = match authority.rsplit_once(':') {
        Some((host, port))
            if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            host
        }
        Some(_)
            if authority
                .strip_prefix('[')
                .and_then(|host| host.strip_suffix(']'))
                .is_some_and(|ip| ip.parse::<std::net::Ipv6Addr>().is_ok()) =>
        {
            authority
        }
        Some(_) => return Err(refused()),
        None => authority,
    };
    let loopback = matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    );
    Ok(format!(
        "{}://{url}",
        if loopback { "http" } else { "https" }
    ))
}

fn origin(text: &str) -> Result<String, Refused> {
    let unreadable = || {
        Refused(format!(
            "{text:?} isn't an origin like https://example.com, example.com or *.example.com"
        ))
    };
    let trimmed = text.trim().trim_end_matches('/').to_ascii_lowercase();
    let (scheme, authority) = match trimmed.split_once("://") {
        Some((scheme, authority)) if scheme == "http" || scheme == "https" => {
            (Some(scheme), authority)
        }
        Some(_) => return Err(unreadable()),
        None => (None, trimmed.as_str()),
    };
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _port)| host);
    if host.is_empty()
        || authority.contains(['/', '?', '#', '@', '\\'])
        || authority.contains(char::is_whitespace)
    {
        return Err(unreadable());
    }
    let authority = match (scheme, authority.rsplit_once(':')) {
        (Some("https"), Some((host, "443"))) | (Some("http"), Some((host, "80"))) => host,
        _ => authority,
    };
    Ok(scheme.map_or_else(
        || authority.to_owned(),
        |scheme| format!("{scheme}://{authority}"),
    ))
}

fn bounded(value: Option<u64>, default: u64, max: u64, field: &str) -> Result<u64, Refused> {
    match value {
        None => Ok(default),
        Some(0) => Err(Refused(format!("{field} must be above 0"))),
        Some(ms) if ms > max => Err(Refused(format!("{field} can be at most {max}"))),
        Some(ms) => Ok(ms),
    }
}

#[derive(Debug)]
pub(crate) enum Request {
    Run {
        command: Command,
        browser: Option<String>,
    },
    Eval {
        tab: Tab,
        expression: String,
    },
}

#[derive(Deserialize)]
struct BrowserArgs {
    browser: Option<String>,
}

impl Request {
    pub(crate) fn parse(tool: &str, arguments: Value) -> Result<Self, Refused> {
        match tool {
            "eval" => {
                let a: EvalArgs = args(tool, arguments)?;
                Ok(Self::Eval {
                    tab: tab(&a.tab)?,
                    expression: a.expression,
                })
            }
            "tabs" | "navigate" => {
                let BrowserArgs { browser } = args(tool, arguments.clone())?;
                Ok(Self::Run {
                    command: Command::parse(tool, arguments)?,
                    browser: browser.filter(|name| !name.trim().is_empty()),
                })
            }
            other => Ok(Self::Run {
                command: Command::parse(other, arguments)?,
                browser: None,
            }),
        }
    }
}

impl Command {
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per browser tool turns its arguments into a command"
    )]
    pub(crate) fn parse(tool: &str, arguments: Value) -> Result<Self, Refused> {
        match tool {
            "tabs" => Ok(Self::Tabs),
            "navigate" => {
                let a: NavigateArgs = args(tool, arguments)?;
                let allowed_origins = a
                    .allowed_origins
                    .map(|origins| origins.iter().map(|text| origin(text)).collect())
                    .transpose()?;
                if allowed_origins.as_ref().is_some_and(Vec::is_empty) {
                    return Err(Refused(
                        "allowed_origins is empty; leave it out to allow every site".into(),
                    ));
                }
                let name = a
                    .name
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty());
                if name.as_deref().is_some_and(|name| {
                    name.strip_prefix('t').is_some_and(|rest| {
                        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                    })
                }) {
                    return Err(Refused(
                        "names like t123 are tab ids; give the tab a word for a name".into(),
                    ));
                }
                Ok(Self::Navigate {
                    url: web_url(&a.url)?,
                    tab: a.tab.as_deref().map(tab).transpose()?,
                    name,
                    guardrails: Guardrails {
                        allowed_origins,
                        read_only: a.read_only,
                        keep_open: a.keep_open,
                    },
                })
            }
            "history" => {
                let a: HistoryArgs = args(tool, arguments)?;
                Ok(Self::History {
                    tab: tab(&a.tab)?,
                    action: a.action,
                })
            }
            "close" => Ok(Self::Close {
                tab: tab(&args::<TabArgs>(tool, arguments)?.tab)?,
            }),
            "snapshot" => {
                let a: SnapshotArgs = args(tool, arguments)?;
                Ok(Self::Snapshot {
                    tab: tab(&a.tab)?,
                    max_items: match a.max_items {
                        None => SNAPSHOT_ITEMS,
                        Some(0) => return Err(Refused("max_items must be above 0".into())),
                        Some(items) => items.min(SNAPSHOT_ITEMS_MAX),
                    },
                })
            }
            "click" => {
                let a: ClickArgs = args(tool, arguments)?;
                let count = a.count.unwrap_or(1);
                if !(1..=3).contains(&count) {
                    return Err(Refused("count must be 1, 2 or 3".into()));
                }
                Ok(Self::Click {
                    tab: tab(&a.tab)?,
                    target: element(&a.target)?,
                    button: a.button,
                    count,
                })
            }
            "hover" => {
                let a: RefArgs = args(tool, arguments)?;
                Ok(Self::Hover {
                    tab: tab(&a.tab)?,
                    target: element(&a.target)?,
                })
            }
            "fill" => {
                let a: FillArgs = args(tool, arguments)?;
                Ok(Self::Fill {
                    tab: tab(&a.tab)?,
                    target: element(&a.target)?,
                    text: a.text,
                    submit: a.submit,
                })
            }
            "type" => {
                let a: TextArgs = args(tool, arguments)?;
                Ok(Self::Type {
                    tab: tab(&a.tab)?,
                    text: a.text,
                })
            }
            "press" => {
                let a: KeyArgs = args(tool, arguments)?;
                if a.key.trim().is_empty() {
                    return Err(Refused(
                        "key is empty; pass a key like Enter or ctrl+a".into(),
                    ));
                }
                Ok(Self::Press {
                    tab: tab(&a.tab)?,
                    key: a.key.trim().to_owned(),
                })
            }
            "select" => {
                let a: SelectArgs = args(tool, arguments)?;
                if a.values.is_empty() {
                    return Err(Refused(
                        "values is empty; pass the options to select".into(),
                    ));
                }
                Ok(Self::Select {
                    tab: tab(&a.tab)?,
                    target: element(&a.target)?,
                    values: a.values,
                })
            }
            "scroll" => {
                let a: ScrollArgs = args(tool, arguments)?;
                let target = match (a.target, a.dy) {
                    (Some(target), None) => ScrollTarget::Into {
                        target: element(&target)?,
                    },
                    (None, Some(dy)) => ScrollTarget::By { dy },
                    (Some(_), Some(_)) | (None, None) => {
                        return Err(Refused(
                            "pass either ref (scroll it into view) or dy (pixels down)".into(),
                        ));
                    }
                };
                Ok(Self::Scroll {
                    tab: tab(&a.tab)?,
                    target,
                })
            }
            "wait_for" => {
                let a: WaitArgs = args(tool, arguments)?;
                let condition = match (a.text, a.url, a.target) {
                    (Some(text), None, None) => WaitCondition::Text { text },
                    (None, Some(url), None) => WaitCondition::Url { url },
                    (None, None, Some(target)) => WaitCondition::Element {
                        target: element(&target)?,
                    },
                    _ => {
                        return Err(Refused(
                            "pass exactly one of text, url or ref to wait for".into(),
                        ));
                    }
                };
                Ok(Self::WaitFor {
                    tab: tab(&a.tab)?,
                    condition,
                    gone: a.gone,
                    timeout_ms: bounded(a.timeout_ms, WAIT_DEFAULT_MS, WAIT_MAX_MS, "timeout_ms")?,
                })
            }
            "screenshot" => {
                let a: ScreenshotArgs = args(tool, arguments)?;
                Ok(Self::Screenshot {
                    tab: tab(&a.tab)?,
                    full_page: a.full_page,
                    target: a.target.as_deref().map(element).transpose()?,
                })
            }
            "handoff" => {
                let a: HandoffArgs = args(tool, arguments)?;
                if a.message.trim().is_empty() {
                    return Err(Refused(
                        "message is empty; tell the user what to do in the tab".into(),
                    ));
                }
                Ok(Self::Handoff {
                    tab: tab(&a.tab)?,
                    message: a.message.trim().to_owned(),
                    timeout_ms: bounded(
                        a.timeout_ms,
                        HANDOFF_DEFAULT_MS,
                        HANDOFF_MAX_MS,
                        "timeout_ms",
                    )?,
                })
            }
            other => Err(Refused(format!("There is no browser tool {other}."))),
        }
    }

    pub(crate) const fn answer_within(&self) -> Duration {
        match self {
            Self::WaitFor { timeout_ms, .. } | Self::Handoff { timeout_ms, .. } => {
                Duration::from_millis(*timeout_ms).saturating_add(ANSWER_MARGIN)
            }
            Self::Tabs
            | Self::Navigate { .. }
            | Self::History { .. }
            | Self::Close { .. }
            | Self::Snapshot { .. }
            | Self::Click { .. }
            | Self::Hover { .. }
            | Self::Fill { .. }
            | Self::Type { .. }
            | Self::Press { .. }
            | Self::Select { .. }
            | Self::Scroll { .. }
            | Self::Screenshot { .. }
            | Self::Locate { .. }
            | Self::Eval { .. } => ANSWER_WITHIN,
        }
    }

    pub(crate) fn handoff_message(&self) -> Option<&str> {
        match self {
            Self::Handoff { message, .. } => Some(message),
            Self::Tabs
            | Self::Navigate { .. }
            | Self::History { .. }
            | Self::Close { .. }
            | Self::Snapshot { .. }
            | Self::Click { .. }
            | Self::Hover { .. }
            | Self::Fill { .. }
            | Self::Type { .. }
            | Self::Press { .. }
            | Self::Select { .. }
            | Self::Scroll { .. }
            | Self::WaitFor { .. }
            | Self::Screenshot { .. }
            | Self::Locate { .. }
            | Self::Eval { .. } => None,
        }
    }

    pub(crate) const fn shape(&self) -> ReplyShape {
        match self {
            Self::Tabs => ReplyShape::Tabs,
            Self::Close { .. } => ReplyShape::Closed,
            Self::Snapshot { .. } => ReplyShape::Snapshot,
            Self::Screenshot { .. } => ReplyShape::Screenshot,
            Self::Eval { .. } => ReplyShape::Eval,
            Self::Locate { .. } => ReplyShape::Located,
            Self::WaitFor { .. } => ReplyShape::Waited,
            Self::Handoff { .. } => ReplyShape::Handoff,
            Self::Navigate { .. } => ReplyShape::Opened,
            Self::History { .. }
            | Self::Click { .. }
            | Self::Hover { .. }
            | Self::Fill { .. }
            | Self::Type { .. }
            | Self::Press { .. }
            | Self::Select { .. }
            | Self::Scroll { .. } => ReplyShape::Page,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplyShape {
    Tabs,
    Opened,
    Page,
    Closed,
    Snapshot,
    Screenshot,
    Eval,
    Located,
    Waited,
    Handoff,
}
