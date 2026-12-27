use crate::frame::seam::outline::{EDGE, LIFT};
use crate::shell::application::BuildError;
use crate::shell::lost::{self, Standing};
use crate::ui::kit::surface::frame;
use crate::ui::kit::{Corners, Radius, Space, Spaced, TextRole, concentric};
use crate::ui::theme::ArtisanTheme;
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element},
    style::{Length, Style},
};

pub(super) const CONVERSATION_WIDTH: f32 = 768.0;
const FORGES_WIDTH: f32 = 560.0;

pub(crate) struct WorkspaceElements {
    pub body: Element,
    pub settings_dialog: Option<Element>,
    pub palette: Option<Element>,
    pub copy_menu: Option<Element>,
    pub image_preview: Option<Element>,
}

pub(crate) fn workspace(
    workspace_key: u64,
    theme: &ArtisanTheme,
    elements: WorkspaceElements,
) -> Element {
    let mut root = Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(frame(theme))
        .style(TextRole::Label.inherit(theme))
        .child(elements.body);
    for overlay in [
        elements.settings_dialog,
        elements.palette,
        elements.copy_menu,
        elements.image_preview,
    ]
    .into_iter()
    .flatten()
    {
        root = root.child(overlay);
    }
    root.build()
        .with_key(workspace_key)
        .debug_selector("workspace-root")
}

pub(crate) struct ComposerParts {
    pub questionnaires: Option<Element>,
    pub attachments: Option<Element>,
    pub mention_overlay: Option<Element>,
    pub thread_error: Option<Element>,
    pub shift: f32,
    pub measurement: std::rc::Rc<std::cell::Cell<Option<f32>>>,
    pub above: Option<Element>,
}

pub(crate) type InitialHeight =
    std::rc::Rc<dyn Fn(usize, &crate::conversation::fold::RowKey) -> f32>;

pub(crate) struct Transcript {
    pub estimated_height: f32,
    pub row: crate::conversation::view::transcript::LayoutBatchedRowFactory,
    pub revision: crate::conversation::view::transcript::RowRevision,
    pub viewport: std::rc::Rc<dyn Fn(aqua_ui::collection_runtime::CollectionViewport)>,
    pub initial_height: InitialHeight,
    pub contour: crate::conversation::view::TranscriptContour,
    pub overlays: Vec<Element>,
    pub drawer: Option<Element>,
}

pub(crate) fn conversation_virtual(
    workspace: &crate::shell::workspace::Workspace,
    core: &crate::core::Core,
    theme: &ArtisanTheme,
    viewport_width: f32,
    transcript: Transcript,
    parts: ComposerParts,
) -> Result<Element, BuildError> {
    let Transcript {
        estimated_height,
        row,
        revision,
        viewport,
        initial_height,
        contour,
        overlays,
        drawer,
    } = transcript;
    let card = if workspace.conversation.agent.is_some() {
        None
    } else {
        Some(measured_composer(workspace, core, theme, parts)?)
    };
    Ok(crate::conversation::view::layout_batched_thread_element(
        &workspace.conversation,
        estimated_height,
        row,
        revision,
        viewport,
        initial_height,
        contour,
        overlays,
        card,
        drawer,
        crate::conversation::view::Sheet {
            width: viewport_width,
            form: theme.form,
        },
    ))
}

pub(crate) const COMPOSER_CARD: &str = "composer-card";

fn composer_host<'a>(
    owner: &crate::composer::view::ComposerOwner,
    core: &'a crate::core::Core,
) -> Result<&'a crate::core::HostData, BuildError> {
    let (host_id, instance) = {
        let composer = owner.controller.borrow();
        (composer.target.host().clone(), composer.host_instance())
    };
    instance
        .and_then(|instance| core.host_if_instance(&host_id, instance))
        .ok_or(BuildError::ComposerHostGone { host: host_id })
}

pub(crate) fn composer_card(
    workspace: &crate::shell::workspace::Workspace,
    core: &crate::core::Core,
    theme: &ArtisanTheme,
    parts: ComposerParts,
) -> Result<Element, BuildError> {
    let measurement = parts.measurement;
    let owner = workspace.composer.as_ref().ok_or(BuildError::NoComposer)?;
    let host = composer_host(owner, core)?;
    let placeholder = {
        let composer = owner.controller.borrow();
        let question = workspace
            .conversation
            .question_pages
            .current_question(&composer.questionnaire)
            .cloned();
        composer.placeholder(host, question.as_ref())
    };
    let card = if let Some(history) = workspace.history_footer(core, host, theme) {
        history
    } else {
        owner.surface(
            theme,
            host,
            &crate::composer::hosts::host_choices(core),
            placeholder,
            parts.questionnaires,
            parts.attachments,
            parts.mention_overlay,
            parts.thread_error,
            core.clock().now(),
        )
    };
    let measure = aqua_ui::element::Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .on_prepaint(move |tree, node| {
            if let Some(rect) = tree
                .get(node)
                .and_then(|node| node.parent)
                .and_then(|parent| tree.rect(parent))
                && rect.h.is_finite()
                && rect.h >= 0.0
            {
                measurement.set(Some(rect.h));
            }
        })
        .build()
        .exclude_from_hit_testing();
    Ok(Container::new()
        .width(Length::Pct(100.0))
        .child(card)
        .child(measure)
        .build()
        .with_key(COMPOSER_CARD))
}

fn measured_composer(
    workspace: &crate::shell::workspace::Workspace,
    core: &crate::core::Core,
    theme: &ArtisanTheme,
    mut parts: ComposerParts,
) -> Result<Element, BuildError> {
    let above = parts.above.take();
    let shift = parts.shift;
    let owner = workspace.composer.as_ref().ok_or(BuildError::NoComposer)?;
    let host = composer_host(owner, core)?;
    let card = composer_card(workspace, core, theme, parts)?;
    let mut column = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().transform(aqua_core::Transform2D::translate(0.0, shift)));
    if let Some(above) = above {
        column = column.child(above);
    }
    if let Some(id) = core.workspace_screen().thread()
        && let Some(worker) = host.pending_worker(id)
    {
        let title = if id.is_daemon() {
            super::daemon::label(host, &worker.project_id)
        } else {
            "An agent needs your approval".to_owned()
        };
        column = column.child(super::daemon::review(
            host,
            worker,
            title,
            theme,
            &workspace.sidebar_emit(),
        ));
    }
    Ok(column
        .child(card)
        .build()
        .with_key(crate::shell::composer_glide::DOCK_KEY))
}

pub(crate) fn conversation_body(
    workspace: &crate::shell::workspace::Workspace,
    core: &crate::core::Core,
    theme: &ArtisanTheme,
    viewport_width: f32,
    body: Element,
    overlays: Vec<Element>,
    parts: ComposerParts,
) -> Result<Element, BuildError> {
    let card = if workspace.conversation.agent.is_some() {
        None
    } else {
        Some(measured_composer(workspace, core, theme, parts)?)
    };
    Ok(crate::conversation::view::thread_frame(
        body,
        overlays,
        card,
        None,
        crate::conversation::view::Sheet {
            width: viewport_width,
            form: theme.form,
        },
        1.0,
    ))
}

pub(crate) fn centered_body(content: Element) -> Element {
    Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(content)
        .build()
}

pub(crate) fn lost_screen(theme: &ArtisanTheme, titlebar: Element, cover: Element) -> Element {
    Container::column()
        .style(
            frame(theme)
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
        .style(TextRole::Label.inherit(theme))
        .child(cover)
        .child(titlebar)
        .build()
}

pub(crate) fn under_cover(
    body: Element,
    transform: aqua_core::Transform2D,
    opacity: f32,
    standing: Standing,
    cover: impl FnOnce() -> Element,
) -> Element {
    let body = Container::row()
        .style(
            Style::new()
                .absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .opacity(opacity)
                .transform(transform),
        )
        .child(body)
        .build()
        .with_key(lost::BODY);
    let (body, cover) = match standing {
        Standing::Uncovered => (body, None),
        Standing::Returning => (body, Some(veil(cover()))),
        Standing::Leaving | Standing::Alone => (
            body.exclude_from_hit_testing().aria_hidden(),
            Some(veil(cover())),
        ),
    };
    Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .child(body)
        .children(cover)
        .build()
}

pub(crate) fn veil(cover: Element) -> Element {
    cover.exclude_from_hit_testing().aria_hidden()
}

pub(crate) fn conversation_edge_style(edge: crate::ui::scroll_edge::Edge) -> Style {
    let placed = |top, bottom| {
        Style::new()
            .width(Length::Auto)
            .absolute_at(Some(EDGE), top, Some(EDGE), bottom)
    };
    match edge {
        crate::ui::scroll_edge::Edge::Top => placed(Some(EDGE - LIFT), None),
        crate::ui::scroll_edge::Edge::Bottom => placed(None, Some(EDGE))
            .with(&Corners::Bottom.style(concentric(Radius::Shell.px(), EDGE))),
    }
}

pub(crate) fn new_conversation(
    workspace: &crate::shell::workspace::Workspace,
    core: &crate::core::Core,
    theme: &ArtisanTheme,
    parts: ComposerParts,
    docked: Option<f32>,
    clearance: crate::shell::duo::Clearance,
) -> Result<Element, BuildError> {
    let card = measured_composer(workspace, core, theme, parts)?;
    let body = match docked {
        Some(width) => crate::conversation::view::thread_frame(
            Container::new().build(),
            Vec::new(),
            Some(card),
            None,
            crate::conversation::view::Sheet {
                width,
                form: theme.form,
            },
            1.0,
        ),
        None => centered_stage(theme, card, clearance),
    };
    Ok(Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .clip(true)
        .child(body.with_key("new-thread-body"))
        .build()
        .with_key(crate::shell::composer_glide::STAGE_KEY))
}

pub(crate) fn thread_workspace(content: Element) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .child(
            Container::new()
                .style(Style::new().absolute_at(Some(0.0), Some(-LIFT), Some(0.0), Some(0.0)))
                .clip(true)
                .child(
                    Container::new()
                        .style(Style::new().absolute_at(
                            Some(0.0),
                            Some(LIFT),
                            Some(0.0),
                            Some(0.0),
                        ))
                        .child(content)
                        .build()
                        .with_key("thread-workspace"),
                )
                .build(),
        )
        .build()
}

fn centered_stage(
    theme: &ArtisanTheme,
    content: Element,
    clearance: crate::shell::duo::Clearance,
) -> Element {
    let strut = |height| {
        (height > 0.0).then(|| {
            Container::new()
                .height(height)
                .style(Style::new().flex_shrink(0.0))
                .build()
        })
    };
    let stage = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().flex_grow(1.0).min_height(Length::Pct(0.0)))
        .padded(if theme.form == crate::ui::form::Form::Narrow {
            Space::S12
        } else {
            Space::S24
        })
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(if clearance.above > 0.0 {
                    JustifyContent::START
                } else {
                    JustifyContent::CENTER
                }),
        )
        .child(
            Container::new()
                .width(Length::Pct(100.0))
                .style(Style::new().max_width(Length::Px(CONVERSATION_WIDTH)))
                .child(content)
                .build(),
        )
        .build()
        .with_key("centered-stage");
    Container::column()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
        .children(strut(clearance.above))
        .child(stage)
        .children(strut(clearance.below))
        .build()
}

pub(crate) fn home(
    theme: &ArtisanTheme,
    forges: Element,
    clearance: crate::shell::duo::Clearance,
) -> Element {
    let content = Container::column()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(Style::new().align(AlignItems::CENTER))
        .child(
            TextRole::Heading
                .text(theme, "Choose a Forge")
                .build()
                .role(aqua_core::Role::Heading(1)),
        )
        .child(
            Container::column()
                .width(Length::Pct(100.0))
                .style(
                    Style::new()
                        .max_width(Length::Px(FORGES_WIDTH))
                        .align(AlignItems::CENTER),
                )
                .child(
                    Container::new()
                        .style(Style::new().max_width(Length::Pct(100.0)))
                        .child(forges)
                        .build(),
                )
                .build(),
        )
        .build();
    centered_stage(theme, content, clearance)
}
