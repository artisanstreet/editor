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

    pub(super) fn memory_label(&self) -> String {
        match self.arguments.read::<Named>() {
            Some(Ok(memory)) => format!("memory {}", memory.name),
            Some(Err(_)) | None => "a memory".to_owned(),
        }
    }

    pub(super) fn label(&self) -> String {
        if let Some((app, tool)) = own(&self.server, &self.tool) {
            return match tool {
                "" => app.name().to_owned(),
                tool => format!("{} › {}", app.name(), action(app, tool)),
            };
        }
        match (&*self.server, &*self.tool) {
            ("", "") => "an MCP tool".to_owned(),
            ("", tool) => tool.to_owned(),
            (server, "") => server_label(server),
            (server, tool) => format!("{} › {tool}", server_label(server)),
        }
    }
}

impl App {
    const fn name(self) -> &'static str {
        match self {
            Self::Editor => "Artisan",
            Self::Browser => "Artisan Browser",
            Self::Computer => "Computer",
        }
    }
}

pub(super) fn tool_name(name: &str) -> String {
    match qualified(name) {
        Some((server, tool)) => {
            own(server, tool).map_or_else(|| tool.to_owned(), |(app, tool)| action(app, tool))
        }
        None => name.to_owned(),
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

fn action(app: App, tool: &str) -> String {
    match (app, tool) {
        (App::Editor, "recall") => "Read memories",
        (App::Editor, "remember") => "Make a memory",
        (App::Editor, "forget") => "Forget a memory",
        (App::Browser, "close") => "Close tab",
        (App::Browser, "eval") => "Run script",
        (App::Browser, "fill") => "Fill field",
        (App::Browser, "history") => "Go through history",
        (App::Browser, "navigate") => "Open page",
        (App::Browser, "press") => "Press key",
        (App::Browser, "select") => "Select option",
        (App::Browser, "snapshot") => "Read page",
        (App::Browser, "tabs") => "Read tabs",
        (App::Browser, "type") => "Type text",
        (App::Browser, "wait_for") => "Wait for page",
        (App::Computer, "clipboard") => "Use clipboard",
        (App::Computer, "input") => "Use mouse and keyboard",
        (App::Computer, "launch") => "Open app",
        (App::Computer, "window") => "Manage window",
        (App::Computer, "windows") => "Read windows",
        (App::Computer, "zoom") => "Zoom in",
        (App::Browser | App::Computer, "screenshot") => "Take screenshot",
        (App::Browser | App::Computer, "handoff") => "Hand over to you",
        (App::Editor | App::Browser | App::Computer, tool) => return sentence(tool),
    }
    .to_owned()
}

fn sentence(tool: &str) -> String {
    let words: Vec<&str> = tool
        .split('_')
        .enumerate()
        .map(|(index, word)| match (index, word) {
            (0, "list" | "get") => "read",
            (0, "grep") => "search",
            (_, "host") => "computer",
            (_, "hosts") => "computers",
            (_, "mcp") => "MCP",
            (_, word) => word,
        })
        .collect();
    capitalized(&words.join(" "))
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
