use crate::broker::CallError;
use crate::command::{Command, Request, Tab};
use crate::peers::{PeerCallError, PeerFailure, Peers, Place};
use crate::reply::{Reply, ReplyShapeError};
use crate::tools;
use artisan_api::{Decision, ThreadId};
use forge_mcp::{Content, Failure, Tool, ToolError, ToolSet};
use forge_runs::{ApprovalError, Hub, Refused};
use futures::FutureExt as _;
use serde_json::Value;
use std::time::Duration;

fn script_card(tab: &Tab, url: &str, script: &str) -> String {
    let longest_run = script
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    format!(
        "Run this script in your browser, signed in as you, on {url} (tab {tab}). It won't run if the tab moves to another page first.\n{fence}js\n{script}\n{fence}"
    )
}

const EDITOR_CARD_OUTLASTS_BROWSER: Duration = Duration::from_secs(15);
const DONE_IN_EDITOR: &str =
    "The user said they're done in the Artisan Editor. Take a new snapshot before acting.";
const DECLINED_IN_EDITOR: &str = "The user declined to take over in the Artisan Editor. Don't repeat this step without asking them what to do instead.";

#[derive(Debug, thiserror::Error)]
pub enum BrowserError {
    #[error(transparent)]
    Refused(#[from] Refused),
    #[error("read thread {thread} to name its tab group")]
    Thread {
        thread: ThreadId,
        #[source]
        source: forge_store::ReadThreadError,
    },
    #[error("run browser {tool} for thread {thread}")]
    Call {
        tool: String,
        thread: ThreadId,
        #[source]
        source: CallError,
    },
    #[error("run browser {tool} for thread {thread} on another computer")]
    Elsewhere {
        tool: String,
        thread: ThreadId,
        #[source]
        source: Box<PeerCallError>,
    },
    #[error("read the browser's {tool} result for thread {thread}")]
    Reply {
        tool: String,
        thread: ThreadId,
        #[source]
        source: ReplyShapeError,
    },
    #[error("ask approval to run a script in the browser for thread {thread}")]
    Approval {
        thread: ThreadId,
        #[source]
        source: Box<ApprovalError>,
    },
    #[error("ask the user to take over in the browser for thread {thread}")]
    Handoff {
        thread: ThreadId,
        #[source]
        source: Box<ApprovalError>,
    },
}

fn timeout(details: &str) -> Failure {
    Failure::Refused(format!(
        "{}. Use tabs to check for a pending call or handoff. If you only need page text, use snapshot.",
        details.trim_end_matches('.')
    ))
}

impl ToolError for BrowserError {
    fn failure(&self) -> Failure {
        match self {
            Self::Refused(refused) => Failure::Refused(refused.to_string()),
            Self::Call { source, .. } => match source {
                CallError::NonePaired
                | CallError::Updating
                | CallError::Offline
                | CallError::Away { .. }
                | CallError::Gone { .. }
                | CallError::Load(_) => Failure::Refused(source.to_string()),
                CallError::Failed { failure, .. } => Failure::Refused(failure.to_string()),
                CallError::TimedOut { .. } => timeout(&diagnostics::chain(self)),
                CallError::Disconnected { .. } => Failure::Refused(diagnostics::chain(self)),
            },
            Self::Elsewhere { source, .. }
                if matches!(
                    **source,
                    PeerCallError::TimedOut { .. }
                        | PeerCallError::Failed {
                            failure: PeerFailure::TimedOut { .. },
                            ..
                        }
                ) =>
            {
                timeout(&diagnostics::chain(&**source))
            }
            Self::Elsewhere { source, .. } => Failure::Refused(diagnostics::chain(&**source)),
            Self::Handoff { source, .. } | Self::Approval { source, .. } => {
                Failure::classified(source.class(), &**source)
            }
            Self::Thread { .. } | Self::Reply { .. } => Failure::Broken,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BrowserMcp {
    hub: Hub,
    peers: Peers,
}

impl BrowserMcp {
    #[must_use]
    pub const fn new(hub: Hub, peers: Peers) -> Self {
        Self { hub, peers }
    }

    async fn thread_title(&self, thread: &ThreadId) -> Result<String, BrowserError> {
        let found =
            self.hub
                .store()
                .thread(thread)
                .await
                .map_err(|source| BrowserError::Thread {
                    thread: thread.clone(),
                    source,
                })?;
        Ok(found
            .and_then(|found| found.title)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "Agent".to_owned()))
    }

    async fn answer(
        &self,
        caller: &ThreadId,
        tool: &str,
        title: &str,
        command: &Command,
    ) -> Result<Reply, BrowserError> {
        self.answer_in(caller, tool, title, None, command).await
    }

    async fn answer_in(
        &self,
        caller: &ThreadId,
        tool: &str,
        title: &str,
        wanted: Option<&str>,
        command: &Command,
    ) -> Result<Reply, BrowserError> {
        let value = match self.peers.place(caller, wanted).await? {
            Place::Here(chosen) => self
                .peers
                .broker()
                .call(caller, title, chosen.as_ref(), command)
                .await
                .map_err(|source| BrowserError::Call {
                    tool: tool.to_owned(),
                    thread: caller.clone(),
                    source,
                })?,
            Place::There(peer) => self
                .peers
                .call(caller, title, &peer, command)
                .boxed()
                .await
                .map_err(|source| BrowserError::Elsewhere {
                    tool: tool.to_owned(),
                    thread: caller.clone(),
                    source: Box::new(source),
                })?,
        };
        Reply::decode(command.shape(), value).map_err(|source| BrowserError::Reply {
            tool: tool.to_owned(),
            thread: caller.clone(),
            source,
        })
    }

    async fn hand_off(
        &self,
        caller: &ThreadId,
        tool: &str,
        title: &str,
        command: &Command,
        message: &str,
    ) -> Result<Vec<Content>, BrowserError> {
        let (settle, settled) = tokio::sync::oneshot::channel();
        let asked = self.hub.ask_user_alongside(
            forge_engines::BROWSER_MCP,
            caller,
            tool,
            format!("Your turn in the browser: {message} Continue on the card in the tab, or allow here when you're done."),
            command.answer_within().saturating_add(EDITOR_CARD_OUTLASTS_BROWSER),
            async move {
                match settled.await {
                    Ok(decision) => decision,
                    Err(_handoff_withdrawn) => Decision::Cancelled,
                }
            },
        );
        tokio::pin!(asked);
        let handing = self.answer(caller, tool, title, command);
        let handoff_failed = |source| BrowserError::Handoff {
            thread: caller.clone(),
            source: Box::new(source),
        };
        tokio::select! {
            biased;
            answered = &mut asked => match answered {
                Ok(()) => Ok(vec![Content::Text(DONE_IN_EDITOR.to_owned())]),
                Err(ApprovalError::Declined { .. }) => Ok(vec![Content::Text(DECLINED_IN_EDITOR.to_owned())]),
                Err(source) => Err(handoff_failed(source)),
            },
            reply = handing => {
                let decision = match &reply {
                    Ok(reply) if reply.handed_back() => Decision::AllowOnce,
                    Ok(_) | Err(_) => Decision::Cancelled,
                };
                if settle.send(decision).is_err() {
                    tracing::debug!(thread = %caller, "the Editor card was answered while the browser answered too");
                }
                let handed_back = reply.as_ref().is_ok_and(Reply::handed_back);
                let editor = asked.await;
                if handed_back {
                    if let Err(error) = &editor {
                        tracing::debug!(thread = %caller, "the Editor card settled after the page handed back: {}", diagnostics::chain(error));
                    }
                    return Ok(reply?.into_contents());
                }
                match editor {
                    Ok(()) if !handed_back => Ok(vec![Content::Text(DONE_IN_EDITOR.to_owned())]),
                    Err(ApprovalError::Declined { .. }) => {
                        Ok(vec![Content::Text(DECLINED_IN_EDITOR.to_owned())])
                    }
                    Ok(()) | Err(ApprovalError::Unanswered { .. }) => Ok(reply?.into_contents()),
                    Err(source) => Err(handoff_failed(source)),
                }
            }
        }
    }

    async fn run(
        &self,
        caller: &ThreadId,
        tool: &str,
        request: Request,
    ) -> Result<Vec<Content>, BrowserError> {
        let title = self.thread_title(caller).await?;
        match request {
            Request::Run { command, browser } => match command.handoff_message() {
                None => {
                    let mut contents = self
                        .answer_in(caller, tool, &title, browser.as_deref(), &command)
                        .await?
                        .into_contents();
                    if command == Command::Tabs {
                        contents.extend(self.browsers(caller));
                    }
                    Ok(contents)
                }
                Some(message) => self.hand_off(caller, tool, &title, &command, message).await,
            },
            Request::Eval { tab, expression } => {
                self.evaluate(caller, tool, &title, tab, expression).await
            }
        }
    }

    fn browsers(&self, caller: &ThreadId) -> Option<Content> {
        let browsers = self.peers.everywhere(caller);
        (browsers.len() > 1).then(|| {
            Content::Text(
                serde_json::to_string(&serde_json::json!({ "browsers": browsers }))
                    .expect("invariant: listed browsers always serialize to JSON"),
            )
        })
    }

    async fn evaluate(
        &self,
        caller: &ThreadId,
        tool: &str,
        title: &str,
        tab: Tab,
        expression: String,
    ) -> Result<Vec<Content>, BrowserError> {
        let located = match self
            .answer(caller, tool, title, &Command::Locate { tab: tab.clone() })
            .await?
        {
            Reply::Located(located) => located,
            Reply::Tabs(_)
            | Reply::Opened(_)
            | Reply::Page(_)
            | Reply::Closed(_)
            | Reply::Snapshot(_)
            | Reply::Screenshot(_)
            | Reply::Eval(_)
            | Reply::Waited(_)
            | Reply::Handoff(_) => {
                unreachable!("invariant: locate for thread {caller} decodes as Located")
            }
        };
        self.hub
            .ask_approval_on(
                forge_engines::BROWSER_MCP,
                caller,
                tool,
                script_card(&tab, &located.url, &expression),
            )
            .await
            .map_err(|source| BrowserError::Approval {
                thread: caller.clone(),
                source: Box::new(source),
            })?;
        let bound = Command::Eval {
            tab,
            expression,
            document: located.document,
        };
        Ok(self
            .answer(caller, tool, title, &bound)
            .await?
            .into_contents())
    }
}

impl ToolSet for BrowserMcp {
    type Error = BrowserError;

    fn name(&self) -> &'static str {
        forge_engines::BROWSER_MCP
    }

    fn title(&self) -> &'static str {
        "Artisan Browser"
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
    ) -> Result<Vec<Content>, BrowserError> {
        let stop = self
            .hub
            .run_cancellation(caller)
            .ok_or_else(|| Refused("The run that made this call has ended.".to_owned()))?;
        let request = Request::parse(name, arguments)?;
        tokio::select! {
            result = self.run(caller, name, request).boxed() => result,
            () = stop.cancelled() => Err(Refused("The run was stopped.".to_owned()).into()),
        }
    }
}
