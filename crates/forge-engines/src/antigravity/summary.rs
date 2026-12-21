use super::protocol::{self, Block, Change, Frame, Prompted, StopReason};
use super::{Connection, RunError, answer, apply_option, session, start};
use crate::{SideQueryError, SideReply, SideUsage, Turn};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum SummaryError {
    #[error(transparent)]
    Engine(#[from] RunError),
    #[error("Antigravity requested a tool or user input while preparing a summary")]
    Interaction,
    #[error("Antigravity did not finish its background reply")]
    Interrupted,
    #[error("Antigravity returned too much text")]
    Oversized,
}

impl SummaryError {
    pub(crate) fn retry(&self) -> Option<crate::Retry> {
        if let Self::Engine(failure @ RunError::Refused { .. }) = self {
            super::refused(failure).retry()
        } else {
            None
        }
    }
}

pub(super) async fn query(
    turn: Turn,
    cancel: CancellationToken,
) -> Result<SideReply, SideQueryError> {
    let cancelled = || SideQueryError::Cancelled {
        engine: turn.engine,
        thread: turn.thread_id.clone(),
    };
    let failed = |error| SideQueryError::Antigravity {
        thread: turn.thread_id.clone(),
        source: Box::new(error),
    };
    let mut connection = tokio::select! {
        biased;
        ()=cancel.cancelled()=>return Err(cancelled()),
        opened=start(&turn)=>opened.map_err(|error|failed(SummaryError::Engine(error)))?,
    };
    let result = tokio::select! {
        biased;
        ()=cancel.cancelled()=>Err(cancelled()),
        reply=generate(&turn,&mut connection)=>reply.map_err(failed),
    };
    connection.end().await;
    result
}

async fn generate(turn: &Turn, connection: &mut Connection) -> Result<SideReply, SummaryError> {
    let opened = connection
        .call(
            "session/new",
            json!({"cwd":turn.cwd.display().to_string(),"mcpServers":[]}),
        )
        .await?;
    let mut chat = session(answer("session/new", opened)?, None)?;
    if chat.modes.iter().any(|mode| mode == super::ASKING_MODE)
        && chat.mode.as_deref() != Some(super::ASKING_MODE)
    {
        connection
            .call(
                "session/set_mode",
                json!({"sessionId":chat.id,"modeId":super::ASKING_MODE}),
            )
            .await?;
    }
    apply_option(
        connection,
        &mut chat,
        protocol::MODEL,
        turn.config.model.as_deref(),
    )
    .await?;
    apply_option(
        connection,
        &mut chat,
        protocol::THOUGHT_LEVEL,
        turn.config.effort.as_deref(),
    )
    .await?;
    let prompt = connection
        .request(
            "session/prompt",
            json!({"sessionId":chat.id,"prompt":[{"type":"text","text":turn.input.text}]}),
        )
        .await?;
    let mut text = String::new();
    let mut cost = None;
    loop {
        match connection.frame().await? {
            Frame::Response { id, result } if id == prompt => {
                let result = result.map_err(|source| RunError::Refused {
                    method: "session/prompt",
                    source,
                })?;
                let answer: Prompted = answer("session/prompt", result)?;
                if answer.stop_reason != StopReason::EndTurn || text.trim().is_empty() {
                    return Err(SummaryError::Interrupted);
                }
                let usage = answer.usage.map_or_else(
                    || SideUsage {
                        cost,
                        ..SideUsage::default()
                    },
                    |usage| SideUsage {
                        cost,
                        input: usage.input,
                        cached_input: usage.cached_read.unwrap_or(0),
                        output: usage.output,
                    },
                );
                return Ok(SideReply { text, usage });
            }
            Frame::Update { update } => {
                if let Change::UsageUpdate {
                    cost: Some(value), ..
                } = &*update
                    && value
                        .currency
                        .as_deref()
                        .is_none_or(|s| s.eq_ignore_ascii_case("usd"))
                {
                    cost = artisan_api::daemon::board::Usd::reported(value.amount);
                }
                append(&mut text, *update)?;
            }
            Frame::Permission { id, .. } => {
                connection.reply(id, protocol::dismissed()).await?;
                return Err(SummaryError::Interaction);
            }
            Frame::Form { .. } => return Err(SummaryError::Interaction),
            Frame::Unsupported { id, method } => connection.refuse(id, &method).await?,
            Frame::Notice { .. } | Frame::Response { .. } => {}
        }
    }
}

fn append(text: &mut String, change: Change) -> Result<(), SummaryError> {
    match change {
        Change::AgentMessageChunk {
            content: Block::Text { text: part },
        } => {
            if text.len() + part.len() > 32_768 {
                return Err(SummaryError::Oversized);
            }
            text.push_str(&part);
        }
        Change::Call(_) | Change::ToolCallUpdate(_) => return Err(SummaryError::Interaction),
        Change::UserMessageChunk { .. }
        | Change::AgentThoughtChunk { .. }
        | Change::AgentMessageChunk { .. }
        | Change::Plan { .. }
        | Change::AvailableCommandsUpdate { .. }
        | Change::CurrentModeUpdate { .. }
        | Change::ConfigOptionUpdate { .. }
        | Change::SessionInfoUpdate { .. }
        | Change::UsageUpdate { .. }
        | Change::Unknown => {}
    }
    Ok(())
}
