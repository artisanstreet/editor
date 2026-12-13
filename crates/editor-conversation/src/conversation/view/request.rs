use crate::conversation::adapter::Action;
use crate::conversation::content::SourceField;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{
    Answer, ApprovalRequest, Collection, Decision, Item, ItemKind, Status, TextContent, ToolKind,
};
use editor_ui::kit::{Button, ButtonTone, IconSize, Space, Spaced, TextRole};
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

fn body(text: impl Into<String>, theme: &ArtisanTheme, muted: bool, mono: bool) -> Element {
    let ink = if muted {
        theme.colors.text_muted
    } else {
        theme.colors.text
    };
    super::wrapped(
        field_role(mono)
            .text(theme, text.into())
            .hsl_color(ink.to_reference_text_color()),
    )
}

fn card(theme: &ArtisanTheme, title: &str, details: Element) -> Element {
    let block = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(TextRole::Label.inherit(theme))
        .child(super::wrapped(
            TextRole::LabelStrong.text(theme, title.to_owned()),
        ))
        .child(details)
        .build();
    super::factory::decision_card(theme, block).style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Pct(0.0)),
    )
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

#[expect(
    clippy::too_many_lines,
    reason = "one question card covers answered, waiting and unanswered states"
)]
pub(crate) fn question<E>(
    item: &Item,
    theme: &ArtisanTheme,
    mut source: impl FnMut(SourceField) -> Result<Element, E>,
    stored_questions: impl FnOnce(&artisan_api::CollectionRef) -> Result<Element, E>,
    answered: impl FnOnce(&Item, &Collection<artisan_api::Question>) -> Result<Element, E>,
) -> Result<Option<Element>, E> {
    let ItemKind::Question {
        questions,
        answers,
        answer_text,
        ..
    } = &item.kind
    else {
        return Ok(None);
    };
    if let (Collection::Inline(questions), Some(Collection::Inline(answers))) = (questions, answers)
        && questions.len() == answers.len()
        && let Some(labels) = questions
            .iter()
            .zip(answers)
            .map(|(question, answer)| match answer {
                None => Some(Vec::new()),
                Some(artisan_api::QuestionAnswer::Text { text }) => Some(vec![text.clone()]),
                Some(artisan_api::QuestionAnswer::Choices {
                    ids: Collection::Inline(ids),
                }) => {
                    let options = question.options.inline()?;
                    ids.iter()
                        .map(|id| {
                            options
                                .iter()
                                .find(|option| &option.id == id)
                                .map(|option| option.label.clone())
                        })
                        .collect()
                }
                Some(artisan_api::QuestionAnswer::Choices {
                    ids: Collection::Stored(_),
                }) => None,
            })
            .collect::<Option<Vec<_>>>()
    {
        let mut details = Container::column()
            .width(Length::Pct(100.0))
            .spaced(Space::S4);
        for (index, labels) in labels.into_iter().enumerate() {
            if index != 0 {
                details = details.child(answer_rule(theme));
            }
            details = details.child(source(SourceField::Question(index))?);
            if labels.is_empty() {
                details = details.child(body("—", theme, true, false));
            }
            for label in labels {
                details = details.child(
                    Container::row()
                        .spaced(Space::S6)
                        .style(Style::new().align(aqua_ui::AlignItems::CENTER))
                        .child(IconSize::Sm.glyph(
                            editor_assets::AssetId::TABLER_CHECK,
                            theme.colors.banner_success.text.to_reference_paint(),
                        ))
                        .child(body(label, theme, false, false))
                        .build(),
                );
            }
        }
        return Ok(Some(question_slip(theme, details.build())));
    }
    if answer_text.is_some() {
        return answered(item, questions).map(Some);
    }
    let mut details = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S8);
    match questions {
        Collection::Inline(questions) => {
            for index in 0..questions.len() {
                details = details.child(source(SourceField::Question(index))?);
            }
        }
        Collection::Stored(source) => details = details.child(stored_questions(source)?),
    }
    if item.status == Status::AwaitingUser {
        let waiting = editor_ui::motion::WorkingPulse::default().wrap(
            IconSize::Sm.glyph(
                editor_assets::AssetId::TABLER_LOADER_2,
                theme.colors.text_muted.to_reference_paint(),
            ),
            theme.interaction.motion == editor_ui::theme::Motion::Reduced,
        );
        details = details.child(
            Container::row()
                .spaced(Space::S6)
                .style(Style::new().align(aqua_ui::AlignItems::CENTER))
                .child(waiting)
                .child(body("Answer it above the message box.", theme, true, false))
                .build(),
        );
        return Ok(Some(question_slip(theme, details.build())));
    }
    details = details.child(body("Not answered.", theme, true, false));
    let title = match answers {
        None => "Question",
        Some(Collection::Inline(answers)) if answers.iter().all(Option::is_none) => {
            "Skipped question"
        }
        Some(_) => "Answered question",
    };
    Ok(Some(card(theme, title, details.build())))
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
        .spaced(Space::S8)
        .child(asked.build())
        .child(answer()?)
        .build();
    Ok(question_slip(theme, content))
}

fn question_slip(theme: &ArtisanTheme, content: Element) -> Element {
    let bubble = editor_ui::chat_bubble::ChatBubbleSegment::new(
        *theme,
        editor_ui::chat_bubble::SegmentPosition::Single,
        content,
    )
    .answer()
    .lip(Some(super::factory::message_lip(
        theme,
        editor_assets::AssetId::TABLER_QUESTION_MARK,
        "Questions",
    )))
    .build();
    Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().align(aqua_ui::AlignItems::END))
        .child(bubble)
        .build()
}

#[expect(
    clippy::disallowed_methods,
    reason = "the dashed groove between answers is a dark and a light hairline that no kit divider draws"
)]
fn answer_rule(theme: &ArtisanTheme) -> Element {
    use aqua_core::{
        BackgroundPaint, DisplayItem, Point, Transform2D,
        vector::{LineCap, LineJoin, PathCommand, PathPaint, VectorPath},
    };
    let colors = [
        theme.colors.black.with_alpha(0.26),
        theme.colors.white.with_alpha(0.09),
    ];
    aqua_ui::element::Canvas::new()
        .style(
            Style::new()
                .height(Length::Px(2.0))
                .width(Length::Pct(100.0)),
        )
        .on_paint(move |bounds| {
            [0.5, 1.5]
                .into_iter()
                .zip(colors)
                .map(|(y, color)| DisplayItem::VectorPath {
                    transformed_window_logical_bounds: bounds,
                    path: std::sync::Arc::new(VectorPath {
                        commands_local: vec![
                            PathCommand::Move(Point::new(0.0, y)),
                            PathCommand::Line(Point::new(bounds.w, y)),
                        ],
                        origin_window_logical: bounds.origin(),
                        element_transform: Transform2D::IDENTITY,
                        style: PathPaint::Stroke {
                            width: 1.0,
                            cap: LineCap::Butt,
                            join: LineJoin::Bevel,
                            dash: vec![4.0, 4.0],
                            dash_offset: 0.0,
                        },
                        background: BackgroundPaint::Solid(color.to_reference_paint()),
                    }),
                })
                .collect()
        })
        .build()
        .exclude_from_hit_testing()
}

pub(crate) fn question_theme(item: &Item, mut theme: ArtisanTheme) -> ArtisanTheme {
    if matches!(
        &item.kind,
        ItemKind::Question {
            answer_text: Some(_),
            ..
        }
    ) {
        theme.colors.text = theme.colors.text_muted;
    }
    theme
}
