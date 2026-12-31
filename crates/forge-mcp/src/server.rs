use artisan_api::ThreadId;
use forge_runs::{ErrorClass, GatewayCaller, GatewayRefusal};
use serde_json::{Map, Number, Value, json};
use std::borrow::Cow;
use std::future::Future;

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const STRUCTURED_LIMIT: usize = 256 * 1024;

const ENDED_CODE: i64 = -32001;

const ENDED: &str = "This MCP address is no longer valid: the run it was issued to has ended.";

#[derive(Clone, Debug)]
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub properties: fn() -> Value,
    pub required: &'static [&'static str],
    pub output_schema: Option<fn() -> Value>,
    pub read_only: bool,
    pub destructive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Text(String),
    Image {
        mime_type: &'static str,
        data: String,
    },
}

#[derive(Debug)]
pub struct ToolResult {
    pub(crate) content: Vec<Content>,
    pub(crate) structured_content: Option<Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum StructuredError {
    #[error("encode the structured result")]
    Encode(#[source] serde_json::Error),
    #[error("response is {bytes} bytes, over 256 KiB; use a smaller limit or narrower filters")]
    TooLarge { bytes: usize },
}

impl ToolResult {
    pub(crate) fn text(text: String) -> Self {
        Self {
            content: vec![Content::Text(text)],
            structured_content: None,
        }
    }

    pub(crate) fn structured(value: Value) -> Result<Self, StructuredError> {
        let text = serde_json::to_string(&value).map_err(StructuredError::Encode)?;
        if text.len() > STRUCTURED_LIMIT {
            return Err(StructuredError::TooLarge { bytes: text.len() });
        }
        Ok(Self {
            content: vec![Content::Text(text)],
            structured_content: Some(value),
        })
    }
}

impl Content {
    fn into_json(self) -> Value {
        match self {
            Self::Text(text) => {
                Value::from_iter([("type", Value::from("text")), ("text", Value::String(text))])
            }
            Self::Image { mime_type, data } => Value::from_iter([
                ("type", Value::from("image")),
                ("mimeType", Value::from(mime_type)),
                ("data", Value::String(data)),
            ]),
        }
    }
}

#[derive(Debug)]
pub enum Failure {
    Refused(String),
    Broken,
}

impl Failure {
    pub fn classified(class: ErrorClass, error: &dyn std::error::Error) -> Self {
        match class {
            ErrorClass::NotFound | ErrorClass::Conflict | ErrorClass::BadRequest => {
                Self::Refused(diagnostics::chain(error))
            }
            ErrorClass::Internal => Self::Broken,
        }
    }
}

pub trait ToolError: std::error::Error + Send + Sync + 'static {
    fn failure(&self) -> Failure;
}

pub trait Admitted: Sync {
    type Caller: std::fmt::Display + Sync;

    fn caller(&self) -> &Self::Caller;
    fn may_call_tools(&self) -> Result<(), GatewayRefusal>;
    fn finished(&self) -> impl Future<Output = ()> + Send;
}

impl Admitted for GatewayCaller {
    type Caller = ThreadId;

    fn caller(&self) -> &ThreadId {
        &self.thread
    }

    fn may_call_tools(&self) -> Result<(), GatewayRefusal> {
        Self::may_call_tools(self)
    }

    fn finished(&self) -> impl Future<Output = ()> + Send {
        Self::finished(self)
    }
}

pub trait ToolSet: Send + Sync {
    type Error: ToolError;
    type Caller: std::fmt::Display + Sync;

    fn name(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn instructions(&self) -> &'static str;
    fn instructions_for(
        &self,
        _caller: &Self::Caller,
    ) -> impl Future<Output = Result<Cow<'static, str>, Self::Error>> + Send {
        async { Ok(self.instructions().into()) }
    }
    fn tools(&self) -> Vec<Tool>;
    fn tools_for(&self, _caller: &Self::Caller) -> Vec<Tool> {
        self.tools()
    }
    fn listed_tools(
        &self,
        caller: &Self::Caller,
    ) -> impl Future<Output = Result<Vec<Tool>, Self::Error>> + Send {
        async { Ok(self.tools_for(caller)) }
    }
    fn call(
        &self,
        caller: &Self::Caller,
        name: &str,
        arguments: Value,
    ) -> impl Future<Output = Result<Vec<Content>, Self::Error>> + Send;

    fn canonical_name<'a>(&self, name: &'a str) -> &'a str {
        name
    }

    fn call_result(
        &self,
        caller: &Self::Caller,
        name: &str,
        arguments: Value,
    ) -> impl Future<Output = Result<ToolResult, Self::Error>> + Send {
        async move {
            Ok(ToolResult {
                content: self.call(caller, name, arguments).await?,
                structured_content: None,
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RequestId {
    Number(Number),
    Text(String),
}

impl RequestId {
    fn to_json(&self) -> Value {
        match self {
            Self::Number(number) => Value::Number(number.clone()),
            Self::Text(text) => Value::String(text.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Invalid {
    NotAnObject,
    Version,
    Id,
    Method,
    Params,
}

impl Invalid {
    const fn message(self) -> &'static str {
        match self {
            Self::NotAnObject => "A JSON-RPC message is an object.",
            Self::Version => "A JSON-RPC message has jsonrpc \"2.0\".",
            Self::Id => "A JSON-RPC id is a string or a number.",
            Self::Method => "A JSON-RPC request has a method name.",
            Self::Params => "JSON-RPC params are an object or an array.",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Envelope<'a> {
    Request {
        id: RequestId,
        method: &'a str,
        params: &'a Value,
    },
    Notification,
    Response,
    Invalid {
        id: Option<RequestId>,
        reason: Invalid,
    },
}

impl<'a> Envelope<'a> {
    fn parse(message: &'a Value) -> Self {
        let Some(object) = message.as_object() else {
            return Self::Invalid {
                id: None,
                reason: Invalid::NotAnObject,
            };
        };
        let id = match object.get("id") {
            None => None,
            Some(Value::Number(number)) => Some(RequestId::Number(number.clone())),
            Some(Value::String(text)) => Some(RequestId::Text(text.clone())),
            Some(Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_)) => {
                return Self::Invalid {
                    id: None,
                    reason: Invalid::Id,
                };
            }
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Self::Invalid {
                id,
                reason: Invalid::Version,
            };
        }
        Self::classify(object, id)
    }

    fn classify(object: &'a Map<String, Value>, id: Option<RequestId>) -> Self {
        let method = match object.get("method") {
            Some(Value::String(method)) => method.as_str(),
            None if id.is_some()
                && (object.contains_key("result") || object.contains_key("error")) =>
            {
                return Self::Response;
            }
            Some(_) | None => {
                return Self::Invalid {
                    id,
                    reason: Invalid::Method,
                };
            }
        };
        let params = match object.get("params") {
            None => &Value::Null,
            Some(params @ (Value::Object(_) | Value::Array(_))) => params,
            Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
                return Self::Invalid {
                    id,
                    reason: Invalid::Params,
                };
            }
        };
        match id {
            Some(id) => Self::Request { id, method, params },
            None => Self::Notification,
        }
    }
}

fn error_reply(id: Option<&RequestId>, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id.map_or(Value::Null, RequestId::to_json),
        "error": { "code": code, "message": message },
    })
}

pub async fn handle<T: ToolSet, A: Admitted<Caller = T::Caller>>(
    set: &T,
    caller: &A,
    body: Value,
) -> Option<Value> {
    match body {
        Value::Array(messages) if messages.is_empty() => Some(error_reply(
            None,
            -32600,
            "A JSON-RPC batch holds at least one message.",
        )),
        Value::Array(messages) => {
            let mut replies = Vec::new();
            for message in messages {
                if let Some(reply) = one(set, caller, message).await {
                    replies.push(reply);
                }
            }
            (!replies.is_empty()).then_some(Value::Array(replies))
        }
        message @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => one(set, caller, message).await,
    }
}

#[must_use]
pub fn refuse(refusal: &GatewayRefusal, body: &Value) -> Option<Value> {
    let answer = |message: &Value| match Envelope::parse(message) {
        Envelope::Request { id, .. } => Some(error_reply(
            Some(&id),
            ENDED_CODE,
            &format!("Artisan refused this call: {refusal}."),
        )),
        Envelope::Notification | Envelope::Response => None,
        Envelope::Invalid { id, reason } => {
            Some(error_reply(id.as_ref(), -32600, reason.message()))
        }
    };
    match body {
        Value::Array(messages) if messages.is_empty() => Some(error_reply(
            None,
            -32600,
            "A JSON-RPC batch holds at least one message.",
        )),
        Value::Array(messages) => {
            let replies: Vec<Value> = messages.iter().filter_map(answer).collect();
            (!replies.is_empty()).then_some(Value::Array(replies))
        }
        message @ (Value::Null
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Object(_)) => answer(message),
    }
}

enum Method<'a> {
    Initialize(&'a Value),
    Ping,
    ListTools,
    CallTool(Value),
    Unknown(&'a str),
}

async fn one<T: ToolSet, A: Admitted<Caller = T::Caller>>(
    set: &T,
    caller: &A,
    mut message: Value,
) -> Option<Value> {
    let (id, method, params) = match Envelope::parse(&message) {
        Envelope::Request { id, method, params } => (id, method, params),
        Envelope::Notification | Envelope::Response => return None,
        Envelope::Invalid { id, reason } => {
            return Some(error_reply(id.as_ref(), -32600, reason.message()));
        }
    };
    let method = match method {
        "initialize" => Method::Initialize(params),
        "ping" => Method::Ping,
        "tools/list" => Method::ListTools,
        "tools/call" => {
            Method::CallTool(message.get_mut("params").map_or(Value::Null, Value::take))
        }
        name => Method::Unknown(name),
    };
    let result = if matches!(method, Method::CallTool(_))
        && let Err(refusal) = caller.may_call_tools()
    {
        Err((ENDED_CODE, format!("Artisan refused this call: {refusal}.")))
    } else {
        tokio::select! {
            biased;
            () = caller.finished() => Err((ENDED_CODE, ENDED.to_owned())),
            result = dispatch(set, caller.caller(), method) => result,
        }
    };
    Some(match result {
        Ok(result) => Value::from_iter([
            ("jsonrpc", Value::from("2.0")),
            ("id", id.to_json()),
            ("result", result),
        ]),
        Err((code, message)) => error_reply(Some(&id), code, &message),
    })
}

async fn dispatch<T: ToolSet>(
    set: &T,
    caller: &T::Caller,
    method: Method<'_>,
) -> Result<Value, (i64, String)> {
    match method {
        Method::Initialize(params) => {
            let instructions = set.instructions_for(caller).await.map_err(|error| {
                tracing::error!(caller = %caller, server = set.name(), "write MCP instructions: {}", diagnostics::chain(&error));
                (-32603, "Forge couldn't prepare the instructions for this conversation.".to_owned())
            })?;
            Ok(initialize(set, params, &instructions))
        }
        Method::Ping => Ok(json!({})),
        Method::ListTools => {
            let tools = set.listed_tools(caller).await.map_err(|error| {
                tracing::error!(caller = %caller, server = set.name(), "list MCP tools: {}", diagnostics::chain(&error));
                (-32603, "Forge couldn't list the tools for this conversation.".to_owned())
            })?;
            Ok(Value::from_iter([("tools", Value::Array(list(&tools)))]))
        }
        Method::CallTool(params) => call(set, caller, params).await,
        Method::Unknown(name) => Err((-32601, format!("Unknown method {name}"))),
    }
}

async fn call<T: ToolSet>(
    set: &T,
    caller: &T::Caller,
    mut params: Value,
) -> Result<Value, (i64, String)> {
    let arguments = params.get_mut("arguments").map(Value::take);
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "tools/call needs a tool name".to_owned()))?;
    let canonical = set.canonical_name(name);
    let tools = set.tools_for(caller);
    let hint = if set.name() == "artisan"
        && name == "thread_send"
        && tools.iter().any(|tool| tool.name == "message_thread")
    {
        "Use message_agent for your own child agent and message_thread for another thread."
    } else {
        "Refresh tools/list to see which tools are available to this thread."
    };
    let tool = tools
        .into_iter()
        .find(|tool| tool.name == canonical)
        .ok_or_else(|| (-32602, format!("Unknown tool {name}. {hint}")))?;
    let arguments = arguments
        .filter(|arguments| !arguments.is_null())
        .unwrap_or_else(|| json!({}));
    if name == canonical
        && let Err(message) =
            crate::validation::validate(&input_schema(&tool), &arguments, "arguments", 0)
    {
        return Ok(
            json!({"content":[{"type":"text","text":message}],"structuredContent":{"error":{"code":"invalid_arguments","message":message,"retryable":false}},"isError":true}),
        );
    }
    let (result, is_error) = match set.call_result(caller, name, arguments).await {
        Ok(result) => (result, false),
        Err(error) => (failed(set.name(), caller, name, &error), true),
    };
    let content = result.content.into_iter().map(Content::into_json).collect();
    let mut response = Value::from_iter([
        ("content", Value::Array(content)),
        ("isError", Value::Bool(is_error)),
    ]);
    if let Some(structured) = result.structured_content {
        response["structuredContent"] = structured;
    }
    Ok(response)
}

fn failed<E: ToolError>(
    server: &str,
    caller: &impl std::fmt::Display,
    tool: &str,
    error: &E,
) -> ToolResult {
    let (text, details) = match error.failure() {
        Failure::Refused(text) => {
            let details = json!({"code":"tool_failed","message":text,"retryable":false});
            (text, details)
        }
        Failure::Broken => {
            let chain = diagnostics::chain(error);
            let spans = diagnostics::Spans::capture();
            tracing::error!(caller = %caller, server, tool, %spans, "MCP tool failed: {chain}");
            let text = format!("Forge couldn't do that: {chain}");
            let details = json!({"code":"tool_failed","message":text,"retryable":false});
            (text, details)
        }
    };
    ToolResult {
        content: vec![Content::Text(text)],
        structured_content: Some(json!({ "error": details })),
    }
}

fn input_schema(tool: &Tool) -> Value {
    Value::from_iter([
        ("type", Value::from("object")),
        ("properties", (tool.properties)()),
        ("required", json!(tool.required)),
        ("additionalProperties", Value::Bool(false)),
    ])
}

#[must_use]
fn list(tools: &[Tool]) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            let mut entry = Value::from_iter([
                ("name", Value::from(tool.name)),
                ("description", Value::from(tool.description)),
                ("inputSchema", input_schema(tool)),
                ("annotations", json!({
                    "readOnlyHint": tool.read_only,
                    "destructiveHint": tool.destructive,
                    "openWorldHint": matches!(tool.name, "install_harness" | "add_mcp_server" | "sign_in_mcp_server"),
                    "idempotentHint": tool.read_only,
                })),
            ]);
            if let Some(schema) = tool.output_schema { entry["outputSchema"] = schema(); }
            entry
        })
        .collect()
}

fn initialize<T: ToolSet>(set: &T, params: &Value, instructions: &str) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|asked| PROTOCOL_VERSIONS.contains(asked))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": set.name(), "title": set.title(), "version": env!("CARGO_PKG_VERSION") },
        "instructions": instructions,
    })
}
