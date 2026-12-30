use crate::{
    command::{Call, Command, Request, WindowId},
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
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
};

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
    #[error("ask approval to use the computer for thread {thread}")]
    Approval {
        thread: ThreadId,
        #[source]
        source: Box<ApprovalError>,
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
            Self::Approval { source, .. } | Self::Handoff { source, .. } => {
                Failure::classified(source.class(), &**source)
            }
            Self::Thread { .. } => Failure::Broken,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Subject {
    App(String),
    Open { app: String, with: Vec<String> },
    Screen,
    Clipboard,
}

impl Subject {
    fn card(&self, place: &Place) -> String {
        let place = place.words();
        match self {
            Self::App(app) => format!("Let this thread see and use {app} on {place}."),
            Self::Open { app, with } if with.is_empty() => {
                format!("Let this thread open {app} on {place}, then see and use it.")
            }
            Self::Open { app, with } => format!(
                "Let this thread open {app} on {place} with {}, then see and use it.",
                with.iter()
                    .map(|item| format!("`{}`", item.replace('`', "'")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Screen => format!("Let this thread see everything on the screen of {place}."),
            Self::Clipboard => {
                format!("Let this thread read and replace the clipboard on {place}.")
            }
        }
    }
}

type Allowed = HashSet<(ThreadId, String, Subject)>;

#[derive(Clone, Debug)]
pub struct ComputerMcp {
    hub: Hub,
    computers: Computers,
    allowed: Arc<Mutex<Allowed>>,
}

struct Asking<'a> {
    caller: &'a ThreadId,
    tool: &'a str,
    name: String,
    place: Place,
}

impl ComputerMcp {
    #[must_use]
    pub fn new(hub: Hub, computers: Computers) -> Self {
        Self {
            hub,
            computers,
            allowed: Arc::default(),
        }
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

    async fn named(&self, asking: &Asking<'_>, command: Command) -> Result<String, ComputerError> {
        match self.run(asking, command).await? {
            Reply::Named { app } => Ok(app),
            Reply::Seen { .. } => Err(Refused(format!(
                "{} runs a different version of Artisan. Ask the user to update it.",
                asking.place.words()
            ))
            .into()),
        }
    }

    async fn allow(&self, asking: &Asking<'_>, subject: Subject) -> Result<(), ComputerError> {
        let key = |subject: &Subject| {
            (
                asking.caller.clone(),
                asking.place.key().to_owned(),
                subject.clone(),
            )
        };
        let known = |subject: &Subject| {
            self.allowed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&key(subject))
        };
        if known(&subject) {
            return Ok(());
        }
        if let Subject::Open { app, with } = &subject
            && with.is_empty()
            && known(&Subject::App(app.clone()))
        {
            return Ok(());
        }
        self.hub
            .ask_approval_on(
                forge_engines::COMPUTER_MCP,
                asking.caller,
                asking.tool,
                subject.card(&asking.place),
            )
            .await
            .map_err(|source| ComputerError::Approval {
                thread: asking.caller.clone(),
                source: Box::new(source),
            })?;
        if self.asks_first(asking.caller).await? {
            let mut allowed = self.allowed.lock().unwrap_or_else(PoisonError::into_inner);
            if let Subject::Open { app, .. } = &subject {
                allowed.insert(key(&Subject::App(app.clone())));
            }
            if !matches!(&subject, Subject::Open { .. }) {
                allowed.insert(key(&subject));
            }
        }
        Ok(())
    }

    async fn asks_first(&self, thread: &ThreadId) -> Result<bool, ComputerError> {
        Ok(self
            .hub
            .store()
            .thread(thread)
            .await
            .map_err(|source| ComputerError::Thread {
                thread: thread.clone(),
                source,
            })?
            .is_some_and(|thread| thread.config.permissions != artisan_api::Permissions::Full))
    }

    async fn allow_window(
        &self,
        asking: &Asking<'_>,
        window: WindowId,
    ) -> Result<(), ComputerError> {
        let app = self.named(asking, Command::Name { window }).await?;
        self.allow(asking, Subject::App(app)).await
    }

    async fn permit(&self, asking: &Asking<'_>, command: &Command) -> Result<(), ComputerError> {
        match command {
            Command::Windows { .. } | Command::Find { .. } | Command::Name { .. } => Ok(()),
            Command::Open { app, with } => {
                let app = self
                    .named(asking, Command::Find { app: app.clone() })
                    .await?;
                self.allow(
                    asking,
                    Subject::Open {
                        app,
                        with: with.clone(),
                    },
                )
                .await
            }
            Command::Look { window, .. } | Command::Act { window, .. } => {
                self.allow_window(asking, *window).await
            }
            Command::Screen { .. } => self.allow(asking, Subject::Screen).await,
            Command::Clipboard(_) => self.allow(asking, Subject::Clipboard).await,
        }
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
        self.permit(&asking, &command).await?;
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
