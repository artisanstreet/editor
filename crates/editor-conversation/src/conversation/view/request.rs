use crate::conversation::adapter::Action;
use crate::conversation::answered::{Answered, Reply};
use crate::conversation::content::SourceField;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{
    Answer, ApprovalRequest, Collection, Decision, Item, ItemKind, Status, TextContent, ToolKind,
};
use editor_ui::kit::{Button, ButtonTone, Space, Spaced, TextRole};
use editor_ui::theme::ArtisanTheme;
use std::rc::Rc;

pub(crate) type Dispatch = Rc<dyn Fn(Action)>;

pub(crate) const fn field_role(mono: bool) -> TextRole {
    if mono {
        TextRole::Code
    } else {
        TextRole::Label
    }
}

pub(super) fn approval_text(text: aqua_ui::element::Text) -> Element {
    text.wrap(true)
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .max_width(Length::Pct(100.0)),
        )
        .build()
}

fn prompt_words(text: &str) -> &str {
    text.trim().trim_end_matches(['.', '?']).trim_end()
}

fn distinct_reason(
    reason: &TextContent,
    title: &str,
    request: &ApprovalRequest,
    files: &[String],
) -> bool {
    if matches!(request, ApprovalRequest::Action { description } if description == reason) {
        return false;
    }
    let Some(text) = reason.inline() else {
        return true;
    };
    let words = prompt_words(text);
    if words.is_empty() || words.eq_ignore_ascii_case(prompt_words(title)) {
        return false;
    }
    match request {
        ApprovalRequest::Action { description } => description
            .inline()
            .is_none_or(|value| !prompt_words(value).eq_ignore_ascii_case(words)),
        ApprovalRequest::Command { command, .. } => command
            .inline()
            .is_none_or(|value| value.trim() != text.trim()),
        ApprovalRequest::FileChange => !files.iter().any(|file| file == text.trim()),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one approval request with its options and details"
)]
pub(crate) fn approval<E>(
    item: &Item,
    sending: bool,
    error: Option<&str>,
    theme: &ArtisanTheme,
    mut source: impl FnMut(SourceField) -> Result<Element, E>,
    dispatch: &Dispatch,
) -> Result<Option<Element>, E> {
    if item.status != Status::AwaitingUser {
        return Ok(None);
    }
    let (approval, files) = match &item.kind {
        ItemKind::Tool { approval, tool, .. } => {
            let files = match tool {
                ToolKind::Edit {
                    changes: Collection::Inline(changes),
                } => changes.iter().map(|change| change.path.clone()).collect(),
                ToolKind::Edit {
                    changes: Collection::Stored(source),
                } => vec![editor_ui::locale::count(
                    source.count,
                    "file change",
                    "file changes",
                )],
                ToolKind::AgentMessage { .. }
                | ToolKind::Agents { .. }
                | ToolKind::Shell { .. }
                | ToolKind::Read { .. }
                | ToolKind::Search { .. }
                | ToolKind::WebFetch { .. }
                | ToolKind::WebSearch { .. }
                | ToolKind::Mcp { .. }
                | ToolKind::ViewImage { .. }
                | ToolKind::Workflow { .. }
                | ToolKind::Other { .. } => Vec::new(),
            };
            (approval.as_ref(), files)
        }
        ItemKind::Plan { approval, .. } => (approval.as_ref(), Vec::new()),
        ItemKind::UserMessage { .. }
        | ItemKind::AssistantMessage { .. }
        | ItemKind::Agent { .. }
        | ItemKind::Question { .. }
        | ItemKind::Image { .. }
        | ItemKind::Compaction { .. }
        | ItemKind::Notice { .. }
        | ItemKind::Error { .. } => (None, Vec::new()),
    };
    let Some(approval) = approval else {
        return Ok(None);
    };
    let plan = matches!(item.kind, ItemKind::Plan { .. });
    let action = match &approval.request {
        ApprovalRequest::Action { description } if !plan => {
            description.inline().map(prompt_words).filter(|words| {
                !words.is_empty() && !words.contains(['\n', '\r']) && words.chars().count() <= 80
            })
        }
        ApprovalRequest::Command { .. }
        | ApprovalRequest::FileChange
        | ApprovalRequest::Action { .. } => None,
    };
    let title = match (&item.kind, &approval.request) {
        (ItemKind::Plan { .. }, _) => "Approve this plan?".to_owned(),
        (_, ApprovalRequest::Command { .. }) => "Run this command?".to_owned(),
        (_, ApprovalRequest::FileChange) => "Apply these changes?".to_owned(),
        (_, ApprovalRequest::Action { .. }) => action.map_or_else(
            || "Allow this action?".to_owned(),
            |words| format!("{words}?"),
        ),
    };
    let show_reason = !plan
        && approval
            .reason
            .as_ref()
            .is_some_and(|reason| distinct_reason(reason, &title, &approval.request, &files));
    let mut details = Container::column()
        .width(Length::Pct(100.0))
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .align(aqua_ui::AlignItems::CENTER),
        )
        .spaced(Space::S12)
        .child(approval_text(TextRole::Heading.text(theme, title)));
    if show_reason {
        details = details.child(source(SourceField::ApprovalReason)?);
    }
    match &approval.request {
        ApprovalRequest::Command { cwd, .. } => {
            details = details.child(source(SourceField::ApprovalCommand)?);
            if let Some(cwd) = cwd {
                details = details.child(approval_text(
                    TextRole::Label
                        .text(theme, format!("in {cwd}"))
                        .hsl_color(theme.colors.text_muted.to_reference_text_color()),
                ));
            }
        }
        ApprovalRequest::FileChange => {
            for file in files {
                details = details.child(approval_text(TextRole::Code.text(theme, file)));
            }
        }
        ApprovalRequest::Action { .. } if plan || action.is_some() => {}
        ApprovalRequest::Action { .. } => {
            details = details.child(source(SourceField::ApprovalDescription)?);
        }
    }
    let mut actions = Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(
            Style::new()
                .wrap(true)
                .justify(aqua_ui::JustifyContent::CENTER),
        );
    let deny = if !approval.options.contains(&Decision::DenyOnce)
        && approval.options.contains(&Decision::Cancelled)
    {
        Decision::Cancelled
    } else {
        Decision::DenyOnce
    };
    for (index, (decision, label, tone)) in [
        (Decision::AllowOnce, "Yes", ButtonTone::Primary),
        (deny, "No", ButtonTone::Neutral),
    ]
    .into_iter()
    .enumerate()
    {
        if !approval.options.contains(&decision) {
            continue;
        }
        let id = item.id.clone();
        let dispatch = Rc::clone(dispatch);
        actions = actions.child(
            Button::text(format!("approve-{}-{index}", item.id), *theme, tone, label)
                .disabled(sending)
                .on_activate(move |_| {
                    dispatch(Action::Answer {
                        id: id.clone(),
                        answer: Answer::Approval { decision },
                    });
                })
                .build(),
        );
    }
    details = details.child(actions.build());
    if let Some(error) = error {
        details = details.child(approval_text(
            TextRole::Label
                .text(theme, error.to_owned())
                .hsl_color(theme.colors.destructive_text.to_reference_text_color()),
        ));
    }
    Ok(Some(super::factory::approval_card(theme, details.build())))
}

pub(crate) fn question<E>(
    item: &Item,
    theme: &ArtisanTheme,
    mut source: impl FnMut(SourceField) -> Result<Element, E>,
    answered: impl FnOnce(&Item, &Collection<artisan_api::Question>) -> Result<Element, E>,
) -> Result<Option<Element>, E> {
    let ItemKind::Question { questions, .. } = &item.kind else {
        return Ok(None);
    };
    match crate::conversation::answered::answered(item) {
        None => Ok(None),
        Some(Answered::Text) => answered(item, questions).map(Some),
        Some(Answered::Replies(replies)) => {
            let mut content = Container::column()
                .width(Length::Pct(100.0))
                .style(Style::new().min_width(Length::Pct(0.0)))
                .spaced(Space::S12);
            for (index, reply) in replies.into_iter().enumerate() {
                content = content.child(exchange(
                    theme,
                    source(SourceField::Question(index))?,
                    reply_text(theme, reply),
                ));
            }
            Ok(Some(answer_bubble(theme, content.build())))
        }
    }
}

fn reply_text(theme: &ArtisanTheme, reply: Reply) -> Element {
    let (text, ink) = match reply {
        Reply::Given(text) => (text, theme.colors.text),
        Reply::Skipped => ("Skipped".to_owned(), theme.colors.text_muted),
    };
    super::wrapped(
        TextRole::Prose
            .text(theme, text)
            .hsl_color(ink.to_reference_text_color()),
    )
}

fn exchange(theme: &ArtisanTheme, asked: Element, reply: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S4)
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .hsl_text_color(theme.colors.text_muted.to_reference_text_color()),
        )
        .child(asked)
        .child(reply)
        .build()
}

pub(crate) fn answered<E>(
    questions: &Collection<artisan_api::Question>,
    theme: &ArtisanTheme,
    mut source: impl FnMut(SourceField) -> Result<Element, E>,
    stored: impl FnOnce(&artisan_api::CollectionRef) -> Result<Element, E>,
    answer: impl FnOnce() -> Result<Element, E>,
) -> Result<Element, E> {
    let mut asked = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S4)
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .hsl_text_color(theme.colors.text_muted.to_reference_text_color()),
        );
    match questions {
        Collection::Inline(questions) => {
            for index in 0..questions.len() {
                asked = asked.child(source(SourceField::Question(index))?);
            }
        }
        Collection::Stored(reference) => asked = asked.child(stored(reference)?),
    }
    let content = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().min_width(Length::Pct(0.0)))
        .spaced(Space::S4)
        .child(asked.build())
        .child(answer()?)
        .build();
    Ok(answer_bubble(theme, content))
}

fn answer_bubble(theme: &ArtisanTheme, content: Element) -> Element {
    let bubble = editor_ui::chat_bubble::ChatBubbleSegment::new(
        *theme,
        editor_ui::chat_bubble::SegmentPosition::Single,
        content,
    )
    .answer()
    .build();
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().align(aqua_ui::AlignItems::END))
        .child(bubble)
        .build()
}

pub(crate) const fn question_theme(mut theme: ArtisanTheme) -> ArtisanTheme {
    theme.colors.text = theme.colors.text_muted;
    theme
}
