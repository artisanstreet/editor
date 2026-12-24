use artisan_api::{TextContent, canonical_tool_name};
use serde::de::DeserializeOwned;
use std::borrow::Cow;

#[derive(Debug)]
pub(super) struct Target<'a> {
    server: Cow<'a, str>,
    tool: Cow<'a, str>,
    arguments: Arguments<'a>,
}

#[derive(Debug)]
enum Arguments<'a> {
    Unknown,
    Text(&'a str),
    Parsed(serde_json::Value),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum MemoryCall {
    Check,
    Read(Vec<String>),
    Make,
    Forget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum App {
    Editor,
    Browser,
    Computer,
}

#[derive(serde::Deserialize)]
struct WrappedCall {
    #[serde(alias = "ServerName", alias = "serverName", alias = "server_name")]
    server: Option<String>,
    #[serde(alias = "ToolName", alias = "toolName", alias = "tool_name")]
    tool: Option<String>,
    #[serde(alias = "Arguments")]
    arguments: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct Recall {
    names: Option<Vec<String>>,
}

#[derive(serde::Deserialize)]
struct Named {
    name: String,
}

impl Arguments<'_> {
    fn read<T: DeserializeOwned>(&self) -> Option<serde_json::Result<T>> {
        match self {
            Self::Unknown => None,
            Self::Text(text) => Some(serde_json::from_str(text)),
            Self::Parsed(value) => Some(T::deserialize(value)),
        }
    }
}

impl<'a> Target<'a> {
    pub(super) fn other(
        name: &'a str,
        title: Option<&'a str>,
        input: Option<&'a TextContent>,
    ) -> Option<Self> {
        let name = name.trim();
        match qualified(name) {
            Some((server, tool)) => Some(Self::mcp(server, tool, input)),
            None => is_wrapper(name).then(|| Self::wrapped(title, input)),
        }
    }

    pub(super) fn mcp(server: &'a str, tool: &'a str, input: Option<&'a TextContent>) -> Self {
        Self {
            server: server
                .strip_prefix("claude_ai_")
                .unwrap_or(server)
                .trim()
                .into(),
            tool: tool.trim().into(),
            arguments: input
                .and_then(TextContent::inline)
                .map_or(Arguments::Unknown, Arguments::Text),
        }
    }

    fn wrapped(title: Option<&'a str>, input: Option<&'a TextContent>) -> Self {
        let titled = title
            .and_then(|title| title.trim().strip_prefix("MCP Tool "))
            .unwrap_or("")
            .trim();
        match input
            .and_then(TextContent::inline)
            .map(serde_json::from_str::<WrappedCall>)
        {
            Some(Ok(call)) => Self {
                server: call.server.unwrap_or_default().trim().to_owned().into(),
                tool: call
                    .tool
                    .map_or_else(|| titled.into(), |tool| tool.trim().to_owned().into()),
                arguments: call.arguments.map_or(Arguments::Unknown, Arguments::Parsed),
            },
            Some(Err(_)) | None => Self::mcp("", titled, None),
        }
    }

    pub(super) fn memory(&self) -> Option<MemoryCall> {
        match own(&self.server, &self.tool)? {
            (App::Editor, "recall") => Some(match self.arguments.read::<Recall>() {
                Some(Ok(Recall { names: Some(names) })) if !names.is_empty() => {
                    MemoryCall::Read(names)
                }
                Some(Ok(_) | Err(_)) | None => MemoryCall::Check,
            }),
            (App::Editor, "remember") => Some(MemoryCall::Make),
            (App::Editor, "forget") => Some(MemoryCall::Forget),
            (App::Editor | App::Browser | App::Computer, _) => None,
        }
    }

    pub(super) fn words(&self) -> (Cow<'static, str>, String) {
        match self.memory() {
            Some(MemoryCall::Check) => return ("Checking".into(), "memory".to_owned()),
            Some(MemoryCall::Read(names)) => {
                return (
                    "Reading".into(),
                    match names.as_slice() {
                        [name] => format!("memory {name}"),
                        names => format!("memories {}", names.join(", ")),
                    },
                );
            }
            Some(MemoryCall::Make) => return ("Making".into(), self.memory_label()),
            Some(MemoryCall::Forget) => return ("Forgetting".into(), self.memory_label()),
            None => {}
        }
        if let Some((app, tool)) = own(&self.server, &self.tool) {
            return match app {
                App::Editor => editor_words(tool),
                App::Browser => browser_words(tool),
                App::Computer => computer_words(tool),
            };
        }
        let object = match (&*self.server, &*self.tool) {
            ("", "") => "an MCP tool".to_owned(),
            ("", tool) => tool.to_owned(),
            (server, "") => server_label(server),
            (server, tool) => format!("{tool} in {}", server_label(server)),
        };
        ("Calling".into(), object)
    }

    fn memory_label(&self) -> String {
        match self.arguments.read::<Named>() {
            Some(Ok(memory)) => format!("memory {}", memory.name),
            Some(Err(_)) | None => "a memory".to_owned(),
        }
    }
}

fn is_wrapper(name: &str) -> bool {
    matches!(
        name,
        "call_mcp_tool" | "CallMcpTool" | "CallMCPTool" | "callMcpTool"
    ) || name.eq_ignore_ascii_case("call mcp tool")
}

fn qualified(name: &str) -> Option<(&str, &str)> {
    if let Some(rest) = name.strip_prefix("mcp__") {
        return rest.split_once("__");
    }
    let rest = name.strip_prefix("mcp_")?;
    ["artisan", "computer"].into_iter().find_map(|server| {
        let tool = rest.strip_prefix(server)?.strip_prefix('_')?;
        Some((server, tool))
    })
}

fn own<'a>(server: &str, tool: &'a str) -> Option<(App, &'a str)> {
    match server {
        "artisan" => Some(tool.strip_prefix("browser_").map_or_else(
            || (App::Editor, canonical_tool_name(tool)),
            |tool| (App::Browser, tool),
        )),
        "artisan_browser" => Some((App::Browser, tool)),
        "computer" => Some((App::Computer, tool)),
        _ => None,
    }
}

fn browser_words(tool: &str) -> (Cow<'static, str>, String) {
    let (verb, object) = match tool {
        "click" => ("Clicking", "on the page"),
        "close" => ("Closing", "a tab"),
        "eval" => ("Running", "a script on the page"),
        "fill" => ("Filling", "in a field"),
        "handoff" => ("Waiting", "for you in the browser"),
        "history" => ("Going", "through the tab's history"),
        "hover" => ("Pointing", "at the page"),
        "navigate" => ("Opening", "a page"),
        "press" => ("Pressing", "a key"),
        "screenshot" => ("Taking", "a screenshot of the page"),
        "scroll" => ("Scrolling", "the page"),
        "select" => ("Choosing", "an option"),
        "snapshot" => ("Reading", "the page"),
        "tabs" => ("Reading", "the open tabs"),
        "type" => ("Typing", "on the page"),
        "wait_for" => ("Waiting", "for the page"),
        _ => ("Using", "the browser"),
    };
    (verb.into(), object.to_owned())
}

fn computer_words(tool: &str) -> (Cow<'static, str>, String) {
    let (verb, object) = match tool {
        "act" => ("Using", "an app"),
        "clipboard" => ("Using", "the clipboard"),
        "handoff" => ("Waiting", "for you at the computer"),
        "input" => ("Using", "the mouse and keyboard"),
        "launch" | "open" => ("Opening", "an app"),
        "look" => ("Looking", "at a window"),
        "screen" => ("Looking", "at the screen"),
        "screenshot" => ("Taking", "a screenshot"),
        "window" => ("Arranging", "a window"),
        "windows" => ("Reading", "the open windows"),
        "zoom" => ("Zooming", "in on the screen"),
        _ => ("Using", "the computer"),
    };
    (verb.into(), object.to_owned())
}

fn editor_words(tool: &str) -> (Cow<'static, str>, String) {
    let (verb, rest) = tool.split_once('_').unwrap_or((tool, ""));
    let object: Vec<&str> = rest
        .split('_')
        .map(|word| match word {
            "host" => "computer",
            "hosts" => "computers",
            "mcp" => "MCP",
            word => word,
        })
        .collect();
    let verb = match verb {
        "" => return ("Using".into(), "Artisan".to_owned()),
        "list" | "get" => "Reading".into(),
        "grep" => "Searching".into(),
        "set" => "Setting".into(),
        "cancel" => "Cancelling".into(),
        verb => format!("{}ing", capitalized(verb.strip_suffix('e').unwrap_or(verb))).into(),
    };
    (verb, object.join(" "))
}

fn server_label(server: &str) -> String {
    if server.eq_ignore_ascii_case("github") {
        return "GitHub".to_owned();
    }
    capitalized(server)
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}
