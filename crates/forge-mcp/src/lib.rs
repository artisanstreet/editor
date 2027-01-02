mod awareness;
mod daemon;
mod forge;
mod format;
mod images;
mod item;
pub mod machines;
mod memory;
mod remote;
pub mod server;
mod servers;
mod skills;
mod tools;
mod transcript;
mod usage;
mod validation;

pub use awareness::AwarenessError;
pub use forge::ForgeError;
pub use item::{ReadItemError, read as read_item_for_peer};
pub use memory::{is_tool as is_memory_tool, recall};
pub use server::{
    Admitted, Content, Failure, StructuredError, Tool, ToolError, ToolResult, ToolSet,
};
pub use tools::{CallToolError, read_for_peer};
pub use transcript::{RenderError, ResolveError};

use artisan_api::ThreadId;
use forge_runs::{Hub, Memories, Refused};
use serde_json::Value;
use std::borrow::Cow;

const INSTRUCTIONS: &str = "Artisan provides access to this workspace. \
Use search_threads and read_thread for past decisions. Search and grep cover all accessible projects on this Forge by default. \
Use scope=project for this project. Lists and file activity default to this project. \
Only the personal assistant and regular threads can broaden discovery with scope=host. Top-level and child workers \
are both discoverable; parent restricts the scope. Administrative tools change only what the user \
asked for. navigate_user is false unless navigation was requested. User questions and approvals \
can only be answered by the user; questions from agents you started are yours to answer with answer_agent. \
Use the tools listed for this session.";

const MEMORY_INSTRUCTIONS: &str = " All harnesses share memory. Call recall once at the start \
of a new task. Reuse the index for the rest of that task. Use remember for durable facts and forget for errors.";

#[derive(Debug, thiserror::Error)]
pub enum ArtisanError {
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error("check that thread {thread} still exists")]
    Caller {
        thread: ThreadId,
        #[source]
        source: forge_store::ReadThreadError,
    },
    #[error(transparent)]
    Awareness(#[from] AwarenessError),
    #[error(transparent)]
    Item(#[from] ReadItemError),
    #[error(transparent)]
    Tool(#[from] CallToolError),
    #[error(transparent)]
    Structured(#[from] StructuredError),
    #[error("check whether agents may use memories")]
    Memories(#[from] forge_store::ReadSettingError),
    #[error("{field} is required")]
    Missing { field: &'static str },
}

impl ToolError for ArtisanError {
    fn failure(&self) -> Failure {
        match self {
            Self::Refused(refused) => Failure::Refused(refused.to_string()),
            Self::Awareness(error) => error.failure(),
            Self::Item(error) => error.failure(),
            Self::Tool(error) => error.failure(),
            Self::Caller { .. }
            | Self::Memories(_)
            | Self::Structured(_)
            | Self::Missing { .. } => Failure::Broken,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ArtisanMcp {
    hub: Hub,
    machines: machines::Machines,
}

impl ArtisanMcp {
    #[must_use]
    pub const fn new(hub: Hub, machines: machines::Machines) -> Self {
        Self { hub, machines }
    }

    async fn calling_thread(&self, caller: &ThreadId) -> Result<artisan_api::Thread, ArtisanError> {
        let found =
            self.hub
                .store()
                .thread(caller)
                .await
                .map_err(|source| ArtisanError::Caller {
                    thread: caller.clone(),
                    source,
                })?;
        found.ok_or_else(|| {
            Refused("The thread this MCP address was issued to no longer exists.".to_owned()).into()
        })
    }

    async fn invoke(
        &self,
        caller: &ThreadId,
        name: &str,
        mut arguments: Value,
    ) -> Result<ToolResult, ArtisanError> {
        let thread = self.calling_thread(caller).await?;
        let canonical = artisan_api::canonical_tool_name(name);
        let project =
            match daemon::scope::restrict(&self.hub, &thread, canonical, &mut arguments).await? {
                daemon::scope::Access::Unrestricted => None,
                daemon::scope::Access::Project(project) => Some(project),
                daemon::scope::Access::ReadItem(item) => {
                    let page = item::call_loaded(&self.hub, *item, arguments).await?;
                    return Ok(ToolResult::structured(page)?);
                }
            };
        if canonical == "read_thread_item" {
            let page = item::call(&self.hub, &self.machines, arguments).await?;
            return Ok(ToolResult::structured(page)?);
        }
        if let Some(value) =
            daemon::call(&self.hub, &self.machines, &thread, name, &mut arguments).await?
        {
            return Ok(ToolResult::structured(value)?);
        }
        if let Some(value) =
            awareness::call(&self.hub, &thread, project, name, &mut arguments).await?
        {
            return Ok(ToolResult::structured(value)?);
        }
        if canonical == "read_agent" && name != "agent_read" {
            let agent = arguments
                .get("agent")
                .and_then(Value::as_str)
                .ok_or(ArtisanError::Missing { field: "agent" })?;
            let target = awareness::resolve_agent(&self.hub, agent, project).await?;
            arguments
                .as_object_mut()
                .expect("invariant: arguments with an agent field are an object")
                .remove("agent");
            arguments["thread"] = serde_json::json!(target);
            let text = tools::call(&self.hub, &thread, "read_thread", arguments).await?;
            return Ok(ToolResult::text(text));
        }
        if let Some(text) =
            remote::call(&self.hub, &self.machines, caller, canonical, &mut arguments).await?
        {
            return Ok(ToolResult::text(text));
        }
        if let Some(text) = memory::call(&self.hub, &thread, canonical, &mut arguments).await? {
            return Ok(ToolResult::text(text));
        }
        if let Some(text) = skills::call(&self.hub, canonical, &mut arguments).await? {
            return Ok(ToolResult::text(text));
        }
        if let Some(text) = usage::call(&self.hub, canonical, &mut arguments).await? {
            return Ok(ToolResult::text(text));
        }
        let text = tools::call(&self.hub, &thread, canonical, arguments).await?;
        Ok(ToolResult::text(text))
    }
}

impl ToolSet for ArtisanMcp {
    type Error = ArtisanError;
    type Caller = ThreadId;

    fn name(&self) -> &'static str {
        "artisan"
    }

    fn title(&self) -> &'static str {
        "Artisan"
    }

    fn instructions(&self) -> &'static str {
        INSTRUCTIONS
    }

    async fn instructions_for(&self, _caller: &ThreadId) -> Result<Cow<'static, str>, Self::Error> {
        let memories = match self.hub.memories().await? {
            Memories::On => MEMORY_INSTRUCTIONS,
            Memories::Off => "",
        };
        let statuses = artisan_api::EngineId::ALL.map(|engine| self.hub.engines().status(engine));
        let plans = usage::plan_sizes(&statuses).unwrap_or_default();
        Ok(format!("{INSTRUCTIONS}{memories}{plans}").into())
    }

    fn tools(&self) -> Vec<Tool> {
        static TOOLS: std::sync::LazyLock<Box<[Tool]>> = std::sync::LazyLock::new(|| {
            let core = awareness::tools();
            let mut tools = tools::tools();
            tools.retain(|tool| !core.iter().any(|new| new.name == tool.name));
            core.into_iter()
                .chain(memory::tools())
                .chain(tools)
                .chain(skills::tools())
                .chain(usage::tools())
                .collect()
        });
        TOOLS.to_vec()
    }

    fn tools_for(&self, caller: &ThreadId) -> Vec<Tool> {
        let mut tools = self.tools();
        if caller.is_daemon() {
            let role = if *caller == artisan_api::ProjectId::scratch().conversation() {
                artisan_api::daemon::Role::Personal
            } else {
                artisan_api::daemon::Role::Project
            };
            tools.extend(daemon::tools());
            tools.retain(|tool| {
                daemon::scope::visible(role, artisan_api::canonical_tool_name(tool.name))
            });
        }
        tools
    }

    async fn listed_tools(&self, caller: &ThreadId) -> Result<Vec<Tool>, Self::Error> {
        let mut tools = self.tools_for(caller);
        if !caller.is_daemon() && self.calling_thread(caller).await?.is_drone() {
            tools.retain(|tool| {
                daemon::scope::visible(
                    artisan_api::daemon::Role::Drone,
                    artisan_api::canonical_tool_name(tool.name),
                )
            });
        }
        match self.hub.memories().await? {
            Memories::On => {}
            Memories::Off => tools.retain(|tool| !memory::is_tool(tool.name)),
        }
        Ok(tools)
    }

    async fn call(
        &self,
        caller: &ThreadId,
        name: &str,
        arguments: Value,
    ) -> Result<Vec<Content>, ArtisanError> {
        Ok(self.invoke(caller, name, arguments).await?.content)
    }

    fn canonical_name<'a>(&self, name: &'a str) -> &'a str {
        artisan_api::canonical_tool_name(name)
    }

    async fn call_result(
        &self,
        caller: &ThreadId,
        name: &str,
        arguments: Value,
    ) -> Result<ToolResult, ArtisanError> {
        self.invoke(caller, name, arguments).await
    }
}
