use crate::{
    command::{Call, Command, Request},
    desk::{Reply, Shown, bytes},
    peers::{ComputerCallError, Computers, Place},
    tools,
};
use artisan_api::{ImageSource, ItemId, ItemKind, Status, ThreadId};
use forge_mcp::{Content, Failure, Tool, ToolError, ToolSet};
use forge_runs::{ApprovalError, Hub, Refused};
use forge_store::NewItem;
use futures::FutureExt as _;
use serde_json::Value;

const DONE: &str = "The user said they're done. Look again before you act.";
const DECLINED: &str =
    "The user declined. Don't repeat this step without asking them what to do instead.";

#[derive(Debug, thiserror::Error)]
pub enum ComputerError {
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error("read thread {thread} to name its agent")]
    Thread {
        thread: ThreadId,
        #[source]
        source: forge_store::ReadThreadError,
    },
    #[error("run computer {tool} for thread {thread}")]
    Call {
        tool: String,
        thread: ThreadId,
        #[source]
        source: Box<ComputerCallError>,
    },
    #[error("ask the user to take over at the computer for thread {thread}")]
    Handoff {
        thread: ThreadId,
        #[source]
        source: Box<ApprovalError>,
    },
}

impl ToolError for ComputerError {
    fn failure(&self) -> Failure {
        match self {
            Self::Refused(refused) => Failure::Refused(refused.to_string()),
            Self::Call { source, .. } => Failure::Refused(diagnostics::chain(&**source)),
            Self::Handoff { source, .. } => Failure::classified(source.class(), &**source),
            Self::Thread { .. } => Failure::Broken,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ComputerMcp {
    hub: Hub,
    computers: Computers,
}

struct Asking<'a> {
    caller: &'a ThreadId,
    tool: &'a str,
    name: String,
    place: Place,
}

impl ComputerMcp {
    #[must_use]
    pub const fn new(hub: Hub, computers: Computers) -> Self {
        Self { hub, computers }
    }

    async fn agent_name(&self, thread: &ThreadId) -> Result<String, ComputerError> {
        let found =
            self.hub
                .store()
                .thread(thread)
                .await
                .map_err(|source| ComputerError::Thread {
                    thread: thread.clone(),
                    source,
                })?;
        Ok(found
            .and_then(|found| found.title)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Agent".to_owned()))
    }

    async fn run(&self, asking: &Asking<'_>, command: Command) -> Result<Reply, ComputerError> {
        self.computers
            .run(&asking.place, asking.caller, &asking.name, command)
            .await
            .map_err(|source| ComputerError::Call {
                tool: asking.tool.to_owned(),
                thread: asking.caller.clone(),
                source: Box::new(source),
            })
    }

    async fn show(&self, thread: &ThreadId, shown: &Shown) {
        let picture = match bytes(&shown.picture) {
            Ok(picture) => picture,
            Err(error) => {
                tracing::warn!(%thread, %error, "read a picture for the transcript");
                return;
            }
        };
        let blob = match self.hub.store().put_image(picture).await {
            Ok(blob) => blob.hash,
            Err(error) => {
                tracing::warn!(%thread, error = %diagnostics::chain(&error), "keep a picture for the transcript");
                return;
            }
        };
        let item = NewItem {
            id: ItemId::new(),
            thread_id: thread.clone(),
            run_id: self.hub.live_run(thread),
            parent_id: None,
            native_id: None,
            status: Status::Done,
            kind: ItemKind::Image {
                blob,
                caption: Some(shown.caption.clone().into()),
                source: ImageSource::Screen,
            },
        };
        if let Err(error) = self.hub.store().upsert_item(item).await {
            tracing::warn!(%thread, error = %diagnostics::chain(&error), "show a picture in the transcript");
        }
    }

    async fn hand_off(
        &self,
        asking: &Asking<'_>,
        message: &str,
    ) -> Result<Vec<Content>, ComputerError> {
        let card = format!(
            "Your turn on {}: {message} Allow here when you're done.",
            asking.place.words()
        );
        match self
            .hub
            .ask_user_on(
                forge_engines::COMPUTER_MCP,
                asking.caller,
                asking.tool,
                card,
            )
            .await
        {
            Ok(()) => Ok(vec![Content::Text(DONE.to_owned())]),
            Err(ApprovalError::Declined { .. }) => Ok(vec![Content::Text(DECLINED.to_owned())]),
            Err(source) => Err(ComputerError::Handoff {
                thread: asking.caller.clone(),
                source: Box::new(source),
            }),
        }
    }

    async fn answer(
        &self,
        caller: &ThreadId,
        tool: &str,
        call: Call,
    ) -> Result<Vec<Content>, ComputerError> {
        let place = self
            .computers
            .place(call.host.as_deref())
            .await
            .map_err(|source| ComputerError::Call {
                tool: tool.to_owned(),
                thread: caller.clone(),
                source: Box::new(source),
            })?;
        let asking = Asking {
            caller,
            tool,
            name: self.agent_name(caller).await?,
            place,
        };
        let command = match call.request {
            Request::Handoff { message } => return self.hand_off(&asking, &message).await,
            Request::Run(command) => command,
        };
        let lists = matches!(command, Command::Windows { .. });
        let (mut text, picture) = match self.run(&asking, command).await? {
            Reply::Named { app } => (app, None),
            Reply::Seen { text, picture } => (text, picture),
        };
        if lists && let Some(others) = self.computers.elsewhere().await {
            text.push('\n');
            text.push_str(&others);
        }
        let mut contents = vec![Content::Text(text)];
        if let Some(shown) = picture {
            self.show(caller, &shown).await;
            contents.push(Content::Image {
                mime_type: "image/jpeg",
                data: shown.picture.data,
            });
        }
        Ok(contents)
    }
}

impl ToolSet for ComputerMcp {
    type Error = ComputerError;
    type Caller = ThreadId;

    fn name(&self) -> &'static str {
        forge_engines::COMPUTER_MCP
    }

    fn title(&self) -> &'static str {
        "Artisan Computer"
    }

    fn instructions(&self) -> &'static str {
        tools::INSTRUCTIONS
    }

    fn tools(&self) -> Vec<Tool> {
        tools::list()
    }

    async fn call(
        &self,
        caller: &ThreadId,
        name: &str,
        arguments: Value,
    ) -> Result<Vec<Content>, ComputerError> {
        let stop = self
            .hub
            .run_cancellation(caller)
            .ok_or_else(|| Refused("The run that made this call has ended.".to_owned()))?;
        let call = Call::parse(name, arguments)?;
        tokio::select! {
            result = self.answer(caller, name, call).boxed() => result,
            () = stop.cancelled() => Err(Refused("The run was stopped.".to_owned()).into()),
        }
    }
}
