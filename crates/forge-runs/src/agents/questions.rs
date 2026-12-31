use super::{
    AgentChild, AgentInfo, AgentLookupError, AgentViewError, SettleAgentError, here,
    outcome_heading,
};
use crate::error::{ErrorClass, Refused};
use crate::operation::AnswerError;
use crate::{Hub, InputError};
use artisan_api::{
    AgentQuestion, Answer, Item, ItemId, Question, QuestionAnswer, SendMessage, ThreadId,
};
use forge_store::ParentAsked;
use serde::Deserialize;
use std::fmt::Write as _;

const TEXT_WRITE: &str = "invariant: writing to a String cannot fail";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum GivenAnswer {
    One(String),
    Several(Vec<String>),
}

#[derive(Debug, thiserror::Error)]
pub enum AnswerAgentError {
    #[error(transparent)]
    Lookup(#[from] AgentLookupError),
    #[error(transparent)]
    Requests(#[from] forge_store::OpenQuestionsError),
    #[error("thread {caller} cannot answer agent {agent}")]
    Refused {
        caller: ThreadId,
        agent: ItemId,
        #[source]
        refused: Refused,
    },
    #[error(transparent)]
    Answer(#[from] AnswerError),
    #[error(transparent)]
    View(#[from] AgentViewError),
}

impl AnswerAgentError {
    #[must_use]
    pub fn class(&self) -> ErrorClass {
        match self {
            Self::Lookup(lookup) => lookup.class(),
            Self::Refused { .. } => ErrorClass::BadRequest,
            Self::Answer(answer) => answer.class(),
            Self::Requests(_) | Self::View(_) => ErrorClass::Internal,
        }
    }
}

pub fn chosen_answers(
    asked: &AgentQuestion,
    given: Vec<Option<GivenAnswer>>,
) -> Result<Vec<Option<QuestionAnswer>>, Refused> {
    if asked.questions.len() != given.len() {
        return Err(Refused(format!(
            "Question {} has {} parts; give that many answers in the same order, with null to skip one.",
            asked.id,
            asked.questions.len()
        )));
    }
    asked
        .questions
        .iter()
        .zip(given)
        .map(|(question, given)| given.map(|given| chosen(question, given)).transpose())
        .collect()
}

fn chosen(question: &Question, given: GivenAnswer) -> Result<QuestionAnswer, Refused> {
    let answer = match given {
        GivenAnswer::One(text) => match option_named(question, &text) {
            Some(id) => QuestionAnswer::Choices {
                ids: vec![id].into(),
            },
            None => QuestionAnswer::Text { text },
        },
        GivenAnswer::Several(labels) => QuestionAnswer::Choices {
            ids: labels
                .iter()
                .map(|label| {
                    option_named(question, label)
                        .ok_or_else(|| Refused(format!("\"{label}\" is not one of the options.")))
                })
                .collect::<Result<Vec<_>, _>>()?
                .into(),
        },
    };
    question
        .validate_answer(Some(&answer))
        .map_err(|problem| Refused(format!("That answer doesn't fit: {problem}.")))?;
    Ok(answer)
}

fn option_named(question: &Question, name: &str) -> Option<String> {
    let name = name.trim();
    question
        .options
        .inline()?
        .iter()
        .find(|option| option.id == name || option.label.trim().eq_ignore_ascii_case(name))
        .map(|option| option.id.clone())
}

#[must_use]
pub fn describe_question(asked: &AgentQuestion) -> String {
    let mut text = format!("Question `{}`:", asked.id);
    for (index, question) in asked.questions.iter().enumerate() {
        write!(text, "\n{}. {}", index + 1, prompt(question)).expect(TEXT_WRITE);
        if question.multi_select {
            text.push_str(" (several options can be chosen)");
        }
        for option in question.options.inline().unwrap_or_default() {
            write!(text, "\n   - {}", option.label).expect(TEXT_WRITE);
            if let Some(description) = option
                .description
                .as_ref()
                .and_then(artisan_api::TextContent::inline)
            {
                write!(text, ": {description}").expect(TEXT_WRITE);
            }
        }
    }
    text
}

fn prompt(question: &Question) -> &str {
    question
        .text
        .inline()
        .unwrap_or("(a long question; read_agent shows it)")
}

fn ask_text(info: &AgentInfo, asked: &AgentQuestion) -> String {
    format!(
        "{} {}.\n\n{}\n\nAnswer it with answer_agent from what you know. If only the user can decide this, ask the user in this thread first and pass the answer on.",
        outcome_heading(info),
        if asked.blocking {
            "asks you something and waits for the answer"
        } else {
            "asks you something and keeps working meanwhile"
        },
        describe_question(asked),
    )
}

pub(super) fn unanswered_text(unanswered: &[AgentQuestion]) -> Option<String> {
    let prompts: Vec<_> = unanswered
        .iter()
        .flat_map(|asked| &asked.questions)
        .map(|question| format!("- {}", prompt(question)))
        .collect();
    (!prompts.is_empty()).then(|| {
        format!(
            "\nIt finished without an answer to:\n{}",
            prompts.join("\n")
        )
    })
}

impl Hub {
    pub(super) async fn ask_parent(
        &self,
        item: &Item,
        info: &AgentInfo,
    ) -> Result<(), SettleAgentError> {
        let parent = &item.thread_id;
        let watch = &self.inner.agents;
        if watch.awaited(&item.id) || self.stopping(parent).await? {
            return Ok(());
        }
        for asked in &info.questions {
            if watch.told(&asked.id) {
                continue;
            }
            let outcome = self
                .store()
                .ask_parent(forge_store::AgentReport {
                    thread: parent.clone(),
                    message: SendMessage {
                        id: ItemId(format!("ask-{}", asked.id)),
                        text: ask_text(info, asked),
                        images: Vec::new(),
                        config: None,
                        draft: None,
                        steer: artisan_api::Steer::Queue,
                    },
                    acceptance: forge_store::Acceptance {
                        title: None,
                        remember_config: false,
                        from_agent: Some(info.agent.clone()),
                        sender: None,
                    },
                })
                .await?;
            match outcome {
                ParentAsked::Archived => {}
                ParentAsked::Before => watch.tell(&asked.id),
                ParentAsked::Now(message, engine) => {
                    watch.tell(&asked.id);
                    self.dispatch_accepted(
                        parent,
                        &message,
                        engine,
                        artisan_api::Steer::Queue,
                        None,
                    )
                    .await
                    .map_err(|source: InputError| {
                        SettleAgentError::Deliver {
                            agent: item.id.clone(),
                            parent: parent.clone(),
                            source: Box::new(source),
                        }
                    })?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn deliver_missed_questions(&self, item: Item, child: AgentChild) {
        let agent = item.id.clone();
        let current = match self.refresh_agent(item.clone(), &child).await {
            Ok(info) => info,
            Err(error) => {
                tracing::error!(%agent, "reading an agent after the wait for it ended: {}", diagnostics::chain(&error));
                return;
            }
        };
        if current.questions.is_empty() {
            return;
        }
        let _admission = self.inner.admission.lock().await;
        if let Err(error) = self.ask_parent(&item, &current).await {
            tracing::error!(%agent, "bringing an agent's question to its parent: {}", diagnostics::chain(&error));
        }
    }

    pub async fn answer_agent(
        &self,
        caller: &ThreadId,
        id: &str,
        question: &ItemId,
        given: Vec<Option<GivenAnswer>>,
    ) -> Result<AgentInfo, AnswerAgentError> {
        let (item, child) = self.agent_item(caller, id).await?;
        let child = here(caller, &item, child)?;
        let refused = |refused| AnswerAgentError::Refused {
            caller: caller.clone(),
            agent: item.id.clone(),
            refused,
        };
        let asked = self
            .store()
            .open_questions(&child)
            .await?
            .into_iter()
            .find(|asked| asked.id == *question)
            .ok_or_else(|| {
                refused(Refused(format!(
                    "That agent has no open question {question}. It was answered or the agent moved on; use message_agent to tell it something."
                )))
            })?;
        let answers = chosen_answers(&asked, given).map_err(&refused)?;
        self.answer(question, Answer::Question { answers }).await?;
        Ok(self.refresh_agent(item, &AgentChild::Here(child)).await?)
    }
}

#[cfg(test)]
#[path = "../../tests/agents/questions.rs"]
mod tests;
