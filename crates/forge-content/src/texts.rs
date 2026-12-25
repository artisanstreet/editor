use artisan_api::{
    ApprovalRequest, Collection, ContentRef, ItemKind, TextContent, ToolBody, ToolKind,
};

macro_rules! body_text {
    ($body:expr, $visit:ident) => {
        match $body {
            ToolBody::Full(text) => $visit(text)?,
            ToolBody::Elided { .. } => {}
        }
    };
}
macro_rules! approval_texts {
    ($approval:expr, $visit:ident $(,$mutable:tt)?) => {{
        let approval = $approval;
        for body in &$($mutable)? approval.reason { body_text!(body, $visit); }
        match &$($mutable)? approval.request {
            ApprovalRequest::Command { command, .. } => body_text!(command, $visit),
            ApprovalRequest::Action { description } => body_text!(description, $visit),
            ApprovalRequest::FileChange => {}
        }
    }};
}
macro_rules! item_texts {
    ($kind:expr, $visit:ident $(,$mutable:tt)?) => {{
        match $kind {
            ItemKind::UserMessage { text, .. } | ItemKind::AssistantMessage { text, .. }
                | ItemKind::Notice { text, .. } => $visit(text)?,
            ItemKind::Error { message, .. } => $visit(message)?,
            ItemKind::Agent { description, prompt, result, .. } => {
                $visit(description)?;
                for text in prompt { $visit(text)?; }
                for text in result { $visit(text)?; }
            }
            ItemKind::Tool { tool, output, approval, .. } => {
                match tool {
                    ToolKind::AgentMessage { text, .. } => $visit(text)?,
                    ToolKind::Shell { command, .. } => body_text!(command, $visit),
                    ToolKind::Mcp { input, .. } | ToolKind::Workflow { input, .. } | ToolKind::Other { input, .. } => {
                        for body in input { body_text!(body, $visit); }
                    }
                    ToolKind::Edit { changes: Collection::Inline(changes) } => {
                        for change in changes {
                            for body in &$($mutable)? change.diff { body_text!(body, $visit); }
                        }
                    }
                    ToolKind::Edit { changes: Collection::Stored(_) }
                    | ToolKind::Agents { .. }
                    | ToolKind::Read { .. }
                    | ToolKind::Search { .. }
                    | ToolKind::WebFetch { .. }
                    | ToolKind::WebSearch { .. }
                    | ToolKind::ViewImage { .. } => {}
                }
                for output in output { body_text!(&$($mutable)? output.text, $visit); }
                for approval in approval { approval_texts!(approval, $visit $(,$mutable)?); }
            }
            ItemKind::Question { questions, answer_text, .. } => {
                for text in answer_text { $visit(text)?; }
                if let Collection::Inline(questions) = questions {
                    for question in questions {
                        $visit(&$($mutable)? question.text)?;
                        if let Collection::Inline(options) = &$($mutable)? question.options {
                            for option in options {
                                for text in &$($mutable)? option.description { $visit(text)?; }
                            }
                        }
                    }
                }
            }
            ItemKind::Plan { steps, proposal, approval } => {
                if let Collection::Inline(steps) = steps {
                    for step in steps { $visit(&$($mutable)? step.text)?; }
                }
                for text in proposal { $visit(text)?; }
                for approval in approval { approval_texts!(approval, $visit $(,$mutable)?); }
            }
            ItemKind::Image { caption, .. } => { for text in caption { $visit(text)?; } }
            ItemKind::Compaction { summary, .. } => { for text in summary { $visit(text)?; } }
        }
        Ok(())
    }};
}

pub trait ItemTexts {
    fn try_visit_texts<E>(&self, visit: impl FnMut(&TextContent) -> Result<(), E>)
    -> Result<(), E>;
    fn try_visit_texts_mut<E>(
        &mut self,
        visit: impl FnMut(&mut TextContent) -> Result<(), E>,
    ) -> Result<(), E>;
    fn try_visit_collection_sources<E>(
        &self,
        visit: impl FnMut(&ContentRef) -> Result<(), E>,
    ) -> Result<(), E>;
    fn compact_collections(&mut self) -> Result<(), serde_json::Error>;
}

impl ItemTexts for ItemKind {
    fn try_visit_texts<E>(
        &self,
        mut visit: impl FnMut(&TextContent) -> Result<(), E>,
    ) -> Result<(), E> {
        item_texts!(self, visit)
    }

    fn try_visit_texts_mut<E>(
        &mut self,
        mut visit: impl FnMut(&mut TextContent) -> Result<(), E>,
    ) -> Result<(), E> {
        item_texts!(self, visit, mut)
    }

    fn try_visit_collection_sources<E>(
        &self,
        mut visit: impl FnMut(&ContentRef) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Plan {
                steps: Collection::Stored(value),
                ..
            }
            | Self::Tool {
                tool:
                    ToolKind::Edit {
                        changes: Collection::Stored(value),
                    },
                ..
            } => visit(&value.source)?,
            Self::Question {
                questions, answers, ..
            } => {
                match questions {
                    Collection::Stored(value) => visit(&value.source)?,
                    Collection::Inline(questions) => {
                        for question in questions {
                            if let Collection::Stored(value) = &question.options {
                                visit(&value.source)?;
                            }
                        }
                    }
                }
                match answers {
                    Some(Collection::Stored(value)) => visit(&value.source)?,
                    Some(Collection::Inline(answers)) => {
                        for answer in answers.iter().flatten() {
                            if let artisan_api::QuestionAnswer::Choices {
                                ids: Collection::Stored(value),
                            } = answer
                            {
                                visit(&value.source)?;
                            }
                        }
                    }
                    None => {}
                }
            }
            Self::UserMessage { .. }
            | Self::AssistantMessage { .. }
            | Self::Tool { .. }
            | Self::Agent { .. }
            | Self::Plan { .. }
            | Self::Image { .. }
            | Self::Compaction { .. }
            | Self::Notice { .. }
            | Self::Error { .. } => {}
        }
        Ok(())
    }

    fn compact_collections(&mut self) -> Result<(), serde_json::Error> {
        match self {
            Self::Plan { steps, .. } => {
                crate::compact_collection(steps)?;
            }
            Self::Tool {
                tool: ToolKind::Edit { changes },
                ..
            } => {
                crate::compact_collection(changes)?;
            }
            Self::Question {
                questions, answers, ..
            } => {
                if let Collection::Inline(questions) = questions {
                    for question in questions {
                        crate::compact_collection(&mut question.options)?;
                    }
                }
                crate::compact_collection(questions)?;
                if let Some(answers) = answers {
                    if let Collection::Inline(answers) = answers {
                        for answer in answers.iter_mut().flatten() {
                            if let artisan_api::QuestionAnswer::Choices { ids } = answer {
                                crate::compact_collection(ids)?;
                            }
                        }
                    }
                    crate::compact_collection(answers)?;
                }
            }
            Self::UserMessage { .. }
            | Self::AssistantMessage { .. }
            | Self::Tool { .. }
            | Self::Agent { .. }
            | Self::Image { .. }
            | Self::Compaction { .. }
            | Self::Notice { .. }
            | Self::Error { .. } => {}
        }
        Ok(())
    }
}
