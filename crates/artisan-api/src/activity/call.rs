use crate::{ToolBody, canonical_tool_name};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::borrow::Cow;

pub const TOOL_SEARCH: &str = "ToolSearch";

#[derive(Debug)]
pub struct Target<'a> {
    server: Cow<'a, str>,
    tool: Cow<'a, str>,
    arguments: Arguments<'a>,
}

#[derive(Debug)]
enum Arguments<'a> {
    Unknown,
    Text(&'a str),
    Parsed(Value),
}

#[derive(Debug, PartialEq, Eq)]
pub enum MemoryCall {
    Check,
    Read(Vec<String>),
    Make,
    Forget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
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
    arguments: Option<Value>,
}

#[derive(serde::Deserialize)]
struct Recall {
    names: Option<Vec<String>>,
}

#[derive(serde::Deserialize)]
struct Named {
    name: String,
}

#[derive(serde::Deserialize)]
struct ToolQuery {
    query: String,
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
    #[must_use]
    pub fn other(
        name: &'a str,
        title: Option<&'a str>,
        input: Option<&'a ToolBody>,
    ) -> Option<Self> {
        let name = name.trim();
        match qualified(name) {
            Some((server, tool)) => Some(Self::mcp(server, tool, input)),
            None => is_wrapper(name).then(|| Self::wrapped(title, wrapped_call(input))),
        }
    }

    #[must_use]
    pub fn mcp(server: &'a str, tool: &'a str, input: Option<&'a ToolBody>) -> Self {
        Self {
            server: server
                .strip_prefix("claude_ai_")
                .unwrap_or(server)
                .trim()
                .into(),
            tool: tool.trim().into(),
            arguments: input
                .and_then(ToolBody::shown)
                .map_or(Arguments::Unknown, Arguments::Text),
        }
    }

    fn wrapped(title: Option<&'a str>, call: Option<WrappedCall>) -> Self {
        let titled = title
            .and_then(|title| title.trim().strip_prefix("MCP Tool "))
            .unwrap_or("")
            .trim();
        match call {
            Some(call) => Self {
                server: call.server.unwrap_or_default().trim().to_owned().into(),
                tool: call
                    .tool
                    .map_or_else(|| titled.into(), |tool| tool.trim().to_owned().into()),
                arguments: call.arguments.map_or(Arguments::Unknown, Arguments::Parsed),
            },
            None => Self::mcp("", titled, None),
        }
    }

    #[must_use]
    pub fn server(&self) -> &str {
        &self.server
    }

    #[must_use]
    pub fn tool(&self) -> &str {
        &self.tool
    }

    #[must_use]
    pub fn own(&self) -> Option<(App, &str)> {
        let tool = &*self.tool;
        match &*self.server {
            "artisan" => Some(tool.strip_prefix("browser_").map_or_else(
                || (App::Editor, canonical_tool_name(tool)),
                |tool| (App::Browser, tool),
            )),
            "artisan_browser" => Some((App::Browser, tool)),
            "computer" => Some((App::Computer, tool)),
            _ => None,
        }
    }

    #[must_use]
    pub fn memory(&self) -> Option<MemoryCall> {
        match self.own()? {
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

    #[must_use]
    pub fn memory_name(&self) -> Option<String> {
        match self.arguments.read::<Named>() {
            Some(Ok(memory)) => Some(memory.name),
            Some(Err(_)) | None => None,
        }
    }

    fn drawn_arguments(&self) -> Option<Value> {
        match self.memory()? {
            MemoryCall::Check => None,
            MemoryCall::Read(names) => Some(json!({ "names": names })),
            MemoryCall::Make | MemoryCall::Forget => {
                self.memory_name().map(|name| json!({ "name": name }))
            }
        }
    }

    pub(crate) fn drawn_input(&self) -> String {
        self.drawn_arguments()
            .map_or_else(String::new, |arguments| arguments.to_string())
    }
}

pub(crate) fn drawn_other_input(name: &str, title: Option<&str>, input: &ToolBody) -> String {
    if name == TOOL_SEARCH {
        return tool_search_query(Some(input))
            .map_or_else(String::new, |query| json!({ "query": query }).to_string());
    }
    let name = name.trim();
    if let Some((server, tool)) = qualified(name) {
        return Target::mcp(server, tool, Some(input)).drawn_input();
    }
    if !is_wrapper(name) {
        return String::new();
    }
    let Some(call) = wrapped_call(Some(input)) else {
        return String::new();
    };
    let (server, tool) = (call.server.clone(), call.tool.clone());
    let arguments = Target::wrapped(title, Some(call)).drawn_arguments();
    json!({ "server": server, "tool": tool, "arguments": arguments }).to_string()
}

#[must_use]
pub fn tool_search_query(input: Option<&ToolBody>) -> Option<String> {
    match input
        .and_then(ToolBody::shown)
        .map(serde_json::from_str::<ToolQuery>)
    {
        Some(Ok(ToolQuery { query })) => Some(query),
        Some(Err(_)) | None => None,
    }
}

fn wrapped_call(input: Option<&ToolBody>) -> Option<WrappedCall> {
    match input.and_then(ToolBody::shown).map(serde_json::from_str) {
        Some(Ok(call)) => Some(call),
        Some(Err(_)) | None => None,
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
