use crate::Hub;
use crate::Refused;
use crate::error::{self, ErrorClass};
use artisan_api::{
    Approval, ApprovalRequest, Decision, ItemId, ItemKind, Permissions, Status, ThreadId, ToolKind,
};
use forge_store::{NewItem, ReadThreadError, UpsertItemError};
use std::time::Duration;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const ANSWER_WITHIN: Duration = Duration::from_mins(9);

#[derive(Debug)]
struct OwnApproval {
    thread: ThreadId,
    permission: bool,
    answer: oneshot::Sender<Decision>,
}

#[derive(Debug, thiserror::Error)]
pub enum ApprovalError {
    #[error("read the thread's access to ask approval for {tool}")]
    ReadThread {
        tool: String,
        #[source]
        source: ReadThreadError,
    },
    #[error("show the approval card for {tool}")]
    ShowCard {
        tool: String,
        #[source]
        source: UpsertItemError,
    },
    #[error("settle the approval card for {tool}")]
    SettleCard {
        tool: String,
        #[source]
        source: UpsertItemError,
    },
    #[error("approval card {item} for {tool} in thread {thread} went unanswered")]
    Unanswered {
        thread: ThreadId,
        item: ItemId,
        tool: String,
        #[source]
        refused: Refused,
    },
    #[error("the user declined approval card {item} for {tool} in thread {thread}")]
    Declined {
        thread: ThreadId,
        item: ItemId,
        tool: String,
        #[source]
        refused: Refused,
    },
}

impl ApprovalError {
    #[must_use]
    pub fn class(&self) -> ErrorClass {
        match self {
            Self::ReadThread { .. } => ErrorClass::Internal,
            Self::ShowCard { source, .. } | Self::SettleCard { source, .. } => {
                error::write(&source.cause)
            }
            Self::Unanswered { .. } | Self::Declined { .. } => ErrorClass::Conflict,
        }
    }
}

impl Hub {
    pub async fn ask_approval(
        &self,
        thread: &ThreadId,
        tool: &str,
        description: String,
    ) -> Result<(), ApprovalError> {
        self.ask_approval_on(forge_engines::ARTISAN_MCP, thread, tool, description)
            .await
    }

    pub async fn ask_user(
        &self,
        thread: &ThreadId,
        tool: &str,
        description: String,
    ) -> Result<(), ApprovalError> {
        self.ask_user_on(forge_engines::ARTISAN_MCP, thread, tool, description)
            .await
    }

    pub async fn ask_approval_on(
        &self,
        server: &str,
        thread: &ThreadId,
        tool: &str,
        description: String,
    ) -> Result<(), ApprovalError> {
        self.show_card(
            server,
            thread,
            tool,
            description,
            true,
            ANSWER_WITHIN,
            std::future::pending(),
        )
        .await
    }

    pub async fn ask_user_on(
        &self,
        server: &str,
        thread: &ThreadId,
        tool: &str,
        description: String,
    ) -> Result<(), ApprovalError> {
        self.show_card(
            server,
            thread,
            tool,
            description,
            false,
            ANSWER_WITHIN,
            std::future::pending(),
        )
        .await
    }

    pub async fn ask_user_alongside(
        &self,
        server: &str,
        thread: &ThreadId,
        tool: &str,
        description: String,
        within: Duration,
        answered_elsewhere: impl Future<Output = Decision>,
    ) -> Result<(), ApprovalError> {
        self.show_card(
            server,
            thread,
            tool,
            description,
            false,
            within,
            answered_elsewhere,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "every way of asking shares one card lifecycle"
    )]
    async fn show_card(
        &self,
        server: &str,
        thread: &ThreadId,
        tool: &str,
        description: String,
        permission: bool,
        within: Duration,
        answered_elsewhere: impl Future<Output = Decision>,
    ) -> Result<(), ApprovalError> {
        let store = self.store();
        let id = ItemId::new();
        let (answer, answered) = oneshot::channel();
        let (run_id, stopped) = self.lock().get(thread).map_or_else(
            || (None, CancellationToken::new()),
            |run| (Some(run.id.clone()), run.cancel.child_token()),
        );
        let mut waiting = Waiting::register(
            self,
            id.clone(),
            OwnApproval {
                thread: thread.clone(),
                permission,
                answer,
            },
        );
        if permission
            && store
                .thread(thread)
                .await
                .map_err(|source| ApprovalError::ReadThread {
                    tool: tool.to_owned(),
                    source,
                })?
                .is_some_and(|thread| thread.config.permissions == Permissions::Full)
        {
            return Ok(());
        }
        let card = |status, decision| NewItem {
            id: id.clone(),
            thread_id: thread.clone(),
            run_id: run_id.clone(),
            parent_id: None,
            native_id: None,
            status,
            kind: ItemKind::Tool {
                tool: ToolKind::Mcp {
                    server: server.to_owned(),
                    tool: tool.to_owned(),
                    input: None,
                },
                title: Some(description.clone()),
                output: None,
                exit_code: None,
                approval: Some(Approval {
                    request: ApprovalRequest::Action {
                        description: description.clone().into(),
                    },
                    reason: None,
                    options: vec![Decision::AllowOnce, Decision::DenyOnce],
                    decision,
                }),
            },
        };
        waiting.shown(card(Status::Cancelled, Some(Decision::Cancelled)));
        if let Err(source) = store.upsert_item(card(Status::AwaitingUser, None)).await {
            waiting.settled();
            return Err(ApprovalError::ShowCard {
                tool: tool.to_owned(),
                source,
            });
        }
        let decision = tokio::select! {
            biased;
            decision = answered => match decision {
                Ok(decision) => decision,
                Err(_withdrawn) => Decision::Cancelled,
            },
            decision = answered_elsewhere => decision,
            () = tokio::time::sleep(within) => Decision::Cancelled,
            () = self.inner.shutdown.cancelled() => Decision::Cancelled,
            () = stopped.cancelled() => Decision::Cancelled,
        };
        let decision = if stopped.is_cancelled() {
            Decision::Cancelled
        } else {
            decision
        };
        waiting.settled();
        let status = if decision.allows() {
            Status::Done
        } else if decision == Decision::Cancelled {
            Status::Cancelled
        } else {
            Status::Declined
        };
        store
            .upsert_item(card(status, Some(decision)))
            .await
            .map_err(|source| ApprovalError::SettleCard {
                tool: tool.to_owned(),
                source,
            })?;
        verdict(decision, thread, id, tool)
    }

    pub(crate) fn answer_own_approval(&self, item: &ItemId, decision: Decision) -> bool {
        self.inner.approvals.answer(item, decision)
    }

    pub(crate) fn allow_own_approvals(&self, thread: &ThreadId) {
        self.inner.approvals.allow_permissions(thread);
    }
}

#[derive(Debug, Default)]
pub(crate) struct OwnApprovals(std::sync::Mutex<std::collections::HashMap<ItemId, OwnApproval>>);

impl OwnApprovals {
    fn cards(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<ItemId, OwnApproval>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn open(&self, id: ItemId, card: OwnApproval) {
        self.cards().insert(id, card);
    }

    fn withdraw(&self, id: &ItemId) {
        drop(self.cards().remove(id));
    }

    fn answer(&self, item: &ItemId, decision: Decision) -> bool {
        let Some(card) = self.cards().remove(item) else {
            return false;
        };
        if card.answer.send(decision).is_err() {
            tracing::debug!(%item, "the asker stopped waiting; the card is answered anyway");
        }
        true
    }

    fn allow_permissions(&self, thread: &ThreadId) {
        let mut cards = self.cards();
        let waiting: Vec<ItemId> = cards
            .iter()
            .filter(|(_, card)| card.permission && card.thread == *thread)
            .map(|(id, _)| id.clone())
            .collect();
        for id in waiting {
            if let Some(card) = cards.remove(&id)
                && card.answer.send(Decision::AllowOnce).is_err()
            {
                tracing::debug!(item = %id, "the asker stopped waiting; the card is allowed anyway");
            }
        }
    }
}

fn verdict(
    decision: Decision,
    thread: &ThreadId,
    id: ItemId,
    tool: &str,
) -> Result<(), ApprovalError> {
    if decision.allows() {
        Ok(())
    } else if decision == Decision::Cancelled {
        Err(ApprovalError::Unanswered {
            thread: thread.clone(),
            item: id,
            tool: tool.to_owned(),
            refused: Refused(
                "The user didn't answer the approval card, or stopped the thread; nothing changed."
                    .to_owned(),
            ),
        })
    } else {
        Err(ApprovalError::Declined {
            thread: thread.clone(),
            item: id,
            tool: tool.to_owned(),
            refused: Refused("The user declined; nothing changed.".to_owned()),
        })
    }
}

struct Waiting {
    hub: Hub,
    id: ItemId,
    abandoned: Option<NewItem>,
}

impl Waiting {
    fn register(hub: &Hub, id: ItemId, card: OwnApproval) -> Self {
        hub.inner.approvals.open(id.clone(), card);
        Self {
            hub: hub.clone(),
            id,
            abandoned: None,
        }
    }

    fn shown(&mut self, abandoned: NewItem) {
        self.abandoned = Some(abandoned);
    }

    fn settled(&mut self) {
        self.abandoned = None;
        self.hub.inner.approvals.withdraw(&self.id);
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.hub.inner.approvals.withdraw(&self.id);
        let Some(card) = self.abandoned.take() else {
            return;
        };
        let item = card.id.clone();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(%item, "no runtime left to settle the abandoned approval card");
            return;
        };
        let store = self.hub.store().clone();
        self.hub.inner.tasks.spawn_on(
            async move {
                if let Err(error) = store.upsert_item(card).await {
                    tracing::warn!(%item, "settle the abandoned approval card: {}", diagnostics::chain(&error));
                }
            },
            &runtime,
        );
    }
}
