use crate::core::Core;
use crate::inspector::{
    AgentCard, AgentTarget, Inspector, InspectorAction, agent_card, render_agent_card,
};
use crate::shell::context_meter::ContextReading;
use crate::ui::hint_card::{Phrase, hint_card};
use crate::ui::kit::surface::band::Band;
use crate::ui::kit::{
    Divider, HitArea, IconSize, Inset, Row, RowItem, Space, Spaced, Surface, TextRole,
};
use crate::ui::scroll_edge::{Edge, ScrollEdges};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::Role;
use aqua_core::scene::QuadPulse;
use aqua_text::overflow::OverflowMode;
use aqua_ui::element::{Container, Element, Scroll};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use artisan_api::{
    Collection, EngineId, InspectorTerminal, InspectorWorkflow, ItemId, PlanStep, Status,
    TextContent, ThreadGoal,
};
use editor_assets::AssetId;
use progress::{Depth, Mark, Section, Step};
use std::rc::Rc;

mod assistant;
pub mod links;
pub mod progress;
pub(crate) use assistant::{ASSISTANT, assistant, compact_activity};

const SURFACE: Surface = Surface::Inset;
const WIDTH: f32 = 320.0;
const DOT: f32 = 6.0;
const PULSE_MS: u32 = 1_600;
const BACKGROUND_HEADING: &str = "In the background";
pub const AGENTS_KEY: &str = "artisan-overview-agents";
pub const AGENTS_EDGE_TOP: &str = "artisan-overview-agents-edge-top";
pub const AGENTS_EDGE_BOTTOM: &str = "artisan-overview-agents-edge-bottom";
pub(crate) const OVERVIEW: &str = "artisan-thread-overview";
pub(crate) const INSPECTOR: &str = "artisan-thread-inspector";
pub const TOGGLE: &str = "artisan-thread-details-toggle";
const OUTER_WIDTH: f32 = 2.0f32.mul_add(Inset::Frame.px(), WIDTH);

#[must_use]
pub(crate) fn fits(content_width: f32) -> bool {
    content_width - crate::conversation::view::FULL_CHAT_WIDTH >= OUTER_WIDTH
}

#[must_use]
pub(crate) fn toggle(
    theme: &ArtisanTheme,
    panel: crate::shell::workspace::SidePanel,
    toggled: Rc<std::cell::Cell<bool>>,
) -> Element {
    use crate::shell::workspace::SidePanel;
    let edge = crate::frame::strip::bar_height(theme);
    let (label, ink) = match panel {
        SidePanel::Overview => ("Show details", theme.colors.text_muted),
        SidePanel::Inspector => ("Hide details", theme.colors.text),
    };
    let glyph = Container::new()
        .width(edge)
        .height(edge)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .justify(JustifyContent::CENTER),
        )
        .child(IconSize::Md.glyph(
            AssetId::TABLER_LAYOUT_SIDEBAR_RIGHT,
            ink.to_reference_paint(),
        ))
        .build();
    Container::new()
        .width(edge)
        .height(edge)
        .style(Style::new().flex_shrink(0.0))
        .child(
            HitArea::new(TOGGLE, theme, Role::Button, label)
                .child(glyph)
                .on_activate(move || toggled.set(true))
                .build()
                .debug_selector(TOGGLE),
        )
        .build()
}

#[derive(Clone)]
pub struct Subagent {
    pub id: ItemId,
    pub target: AgentTarget,
    pub label: String,
    pub task: String,
    pub status: Status,
    pub engine: Option<EngineId>,
    pub card: AgentCard,
}

impl std::fmt::Debug for Subagent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subagent").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Command,
    Watch,
}

#[derive(Debug, Clone)]
pub struct BackgroundShell {
    pub id: ItemId,
    pub command: String,
    pub kind: ShellKind,
}

impl BackgroundShell {
    fn of(terminal: &InspectorTerminal) -> Self {
        Self {
            id: terminal.id.clone(),
            command: match &terminal.command {
                TextContent::Inline(value) => value
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("Shell")
                    .to_owned(),
                TextContent::Stored(_) => "Stored shell command".to_owned(),
            },
            kind: if terminal.watch {
                ShellKind::Watch
            } else {
                ShellKind::Command
            },
        }
    }
}

#[must_use]
pub fn background_shells(terminals: &[InspectorTerminal]) -> Vec<BackgroundShell> {
    terminals
        .iter()
        .filter(|terminal| terminal.background)
        .map(BackgroundShell::of)
        .collect()
}

#[derive(Debug, Clone)]
pub struct Overview {
    pub project: Option<String>,
    pub machine: Option<String>,
    pub branch: Option<String>,
    pub context: Option<ContextReading>,
    pub goal: Option<ThreadGoal>,
    pub plan: Collection<PlanStep>,
    pub workflows: Vec<InspectorWorkflow>,
    pub agents: Vec<Subagent>,
    pub shells: Vec<BackgroundShell>,
}

impl Overview {
    #[must_use]
    pub(crate) fn of(core: &Core, inspector: &Inspector, context: Option<ContextReading>) -> Self {
        let host = inspector.open().and_then(|(host, _)| core.host(host));
        let project = host.and_then(|host| {
            inspector
                .open()
                .and_then(|(_, thread)| host.threads.get(thread))
                .map(|thread| &thread.project_id)
        });
        Self {
            project: project
                .and_then(|project| host?.projects.get(project))
                .map(|project| project.name.clone()),
            machine: host.map(|host| host.name.clone()),
            branch: project.and_then(|project| host?.repository(project)?.branch.clone()),
            context,
            goal: inspector.summary().goal.clone(),
            plan: inspector.summary().plan.clone(),
            workflows: inspector.summary().workflows.clone(),
            agents: inspector
                .summary()
                .agents
                .iter()
                .map(|agent| Subagent {
                    id: agent.id.clone(),
                    target: AgentTarget::of(agent),
                    label: agent.label.clone(),
                    task: match &agent.description {
                        TextContent::Inline(text) => {
                            text.lines().next().unwrap_or_default().to_owned()
                        }
                        TextContent::Stored(_) => String::new(),
                    },
                    status: agent.status,
                    engine: agent.engine,
                    card: agent_card(agent, host),
                })
                .collect(),
            shells: background_shells(&inspector.summary().terminals),
        }
    }

    fn has_facts(&self) -> bool {
        self.project.is_some()
            || self.machine.is_some()
            || self.branch.is_some()
            || self.context.is_some()
    }
}

#[must_use]
pub fn agents_edge_color(theme: &ArtisanTheme) -> Oklch {
    crate::ui::chrome::card::Surfaces::of(theme).inner
}

#[must_use]
pub fn card(
    theme: &ArtisanTheme,
    overview: &Overview,
    reduced: bool,
    emit: &Rc<dyn Fn(InspectorAction)>,
    panel: &OverviewPanel<'_>,
) -> Option<Element> {
    let sections = progress::sections(overview.goal.as_ref(), &overview.plan, &overview.workflows);
    let listed = !overview.agents.is_empty() || !overview.shells.is_empty();
    if !overview.has_facts() && sections.is_empty() && !listed {
        return None;
    }
    let facts = [
        overview
            .project
            .as_deref()
            .map(|project| fact(theme, AssetId::TABLER_FOLDER, "Project", project)),
        overview
            .machine
            .as_deref()
            .map(|machine| fact(theme, AssetId::TABLER_DEVICE_LAPTOP, "Machine", machine)),
        overview
            .branch
            .as_deref()
            .map(|branch| fact(theme, AssetId::TABLER_GIT_BRANCH, "Branch", branch)),
    ]
    .into_iter()
    .flatten();
    let scrolled = listed || !sections.is_empty();
    let agents = scrolled.then(|| {
        let heading = (!overview.shells.is_empty()).then(|| {
            RowItem::new(
                "artisan-overview-background",
                *theme,
                Row::ListHeading,
                SURFACE,
                BACKGROUND_HEADING,
            )
            .build()
        });
        let progress = sections.iter().flat_map(|section| {
            [
                Divider::Rule.build(theme, SURFACE.padding_px()),
                progress_section(theme, section, emit),
            ]
        });
        let rule = listed.then(|| Divider::Rule.build(theme, SURFACE.padding_px()));
        let rows = Container::column()
            .children(progress)
            .children(rule)
            .children(
                overview
                    .agents
                    .iter()
                    .map(|agent| subagent(theme, agent, reduced, Rc::clone(emit))),
            )
            .children(heading)
            .children(
                overview
                    .shells
                    .iter()
                    .map(|shell| background_shell(theme, shell)),
            );
        let list = Scroll::new()
            .layout("column")
            .preserve_offset(true)
            .style(shrinking())
            .child(rows.build())
            .build()
            .with_key(AGENTS_KEY)
            .role(Role::List)
            .aria_label(list_label(overview));
        let edge = agents_edge_color(theme);
        Container::column()
            .style(shrinking())
            .child(list)
            .child(panel.edges.band(AGENTS_EDGE_TOP, Edge::Top, edge))
            .child(panel.edges.band(AGENTS_EDGE_BOTTOM, Edge::Bottom, edge))
            .build()
    });
    let fixed = Container::column()
        .style(Style::new().flex_shrink(0.0))
        .children(facts)
        .child(context(theme, overview.context.as_ref()))
        .build();
    let content = Container::column()
        .style(shrinking())
        .child(fixed)
        .children(agents)
        .build();
    Some(frame(
        SURFACE
            .build(theme, vec![content])
            .style(Style::new().max_height(Length::Px(panel.height))),
        AlignItems::START,
        OVERVIEW,
    ))
}

#[derive(Debug)]
pub struct OverviewPanel<'a> {
    height: f32,
    edges: &'a ScrollEdges,
}

impl<'a> OverviewPanel<'a> {
    #[must_use]
    pub fn in_window(window_height: f32, zoom: f64, edges: &'a ScrollEdges) -> Self {
        Self {
            height: panel_height(window_height, zoom),
            edges,
        }
    }
}

fn shrinking() -> Style {
    Style::new().flex_shrink(1.0).min_height(Length::Px(0.0))
}

#[must_use]
pub(crate) fn panel_height(viewport_height: f32, zoom: f64) -> f32 {
    2.0f32
        .mul_add(
            -Inset::Frame.px(),
            viewport_height
                - crate::shell::titlebar::pinned_height(
                    crate::shell::layout::TITLEBAR_HEIGHT,
                    zoom,
                ),
        )
        .max(0.0)
}

#[must_use]
pub(crate) fn panel(theme: &ArtisanTheme, inspector: Element) -> Element {
    frame(
        SURFACE
            .build(theme, vec![inspector])
            .style(Style::new().min_height(Length::Pct(0.0))),
        AlignItems::STRETCH,
        INSPECTOR,
    )
}

pub(crate) fn with_warning(
    center: Element,
    panel: Option<Element>,
    warning: Element,
) -> (Element, Option<Element>) {
    let stack = |content: Element, width, band: Band| {
        Container::column()
            .width(width)
            .height(Length::Pct(100.0))
            .style(Style::new().flex_shrink(0.0))
            .child(
                Container::column()
                    .style(
                        band.inset(Inset::Frame.px())
                            .apply_padding(Style::new().flex_shrink(0.0)),
                    )
                    .child(warning)
                    .build(),
            )
            .child(content.style(shrinking().flex_grow(1.0)))
            .build()
    };
    match panel {
        Some(panel) => (
            center,
            Some(stack(panel, Length::Px(OUTER_WIDTH), Band::First)),
        ),
        None => (stack(center, Length::Pct(100.0), Band::Only), None),
    }
}

fn frame(surface: Element, align: AlignItems, key: &'static str) -> Element {
    Container::row()
        .padded(Space::from(Inset::Frame))
        .style(
            Style::new()
                .width(Length::Px(OUTER_WIDTH))
                .flex_shrink(0.0)
                .align(align),
        )
        .child(surface.style(Style::new().flex_grow(1.0)))
        .build()
        .with_key(key)
        .debug_selector(key)
}

fn fact(theme: &ArtisanTheme, icon: AssetId, title: &str, value: &str) -> Element {
    RowItem::new(
        format!("artisan-overview-fact-{title}"),
        *theme,
        Row::Key,
        SURFACE,
        format!("{title}: {value}"),
    )
    .leading(IconSize::Md.glyph(icon, theme.colors.text_muted.to_reference_paint()))
    .body(
        Container::row()
            .spaced(Row::Heading.gap())
            .style(body())
            .child(label(theme, title, theme.colors.text_muted, Span::Fit))
            .child(label(theme, value, theme.colors.text, Span::Trail))
            .build(),
    )
    .build()
}

fn context(theme: &ArtisanTheme, reading: Option<&ContextReading>) -> Element {
    const PENDING: &str = "Waiting for context usage.";
    let percent = reading.map(ContextReading::percent);
    let theme = *theme;
    RowItem::new(
        "artisan-overview-context",
        theme,
        Row::Key,
        SURFACE,
        reading.map_or_else(|| PENDING.to_owned(), ContextReading::percent_sentence),
    )
    .leading(IconSize::Md.glyph(
        AssetId::TABLER_ARROWS_HORIZONTAL,
        theme.colors.text_muted.to_reference_paint(),
    ))
    .body(crate::ui::progress::bar(
        &theme,
        percent.unwrap_or(0.0),
        crate::ui::progress::HEIGHT,
    ))
    .hint(move || {
        let phrases = match percent {
            Some(percent) => vec![
                Phrase::Muted("The context window is ".to_owned()),
                Phrase::Strong(format!("{:.0}%", percent.round())),
                Phrase::Muted(" full.".to_owned()),
            ],
            None => vec![Phrase::Muted(PENDING.to_owned())],
        };
        hint_card(&theme, "Context Window", &phrases)
    })
    .build()
}

fn progress_section(
    theme: &ArtisanTheme,
    section: &Section,
    emit: &Rc<dyn Fn(InspectorAction)>,
) -> Element {
    let pad = Row::Key.pad();
    let heading = Container::row()
        .height(pad.y.px().mul_add(3.0, TextRole::Heading.line_px(theme)))
        .style(
            Style::new()
                .align(AlignItems::END)
                .min_width(Length::Pct(0.0)),
        )
        .child(spacer(pad.x.px()))
        .child(
            TextRole::Heading
                .text(theme, section.title.clone())
                .hsl_color(theme.colors.text.to_reference_text_color())
                .wrap(false)
                .overflow(OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
                .build(),
        )
        .build();
    Container::column()
        .child(heading)
        .children(section.steps.iter().enumerate().map(|(index, step)| {
            progress_step(
                theme,
                format!("artisan-overview-{}-{index}", section.key),
                step,
                Rc::clone(emit),
            )
        }))
        .build()
        .role(Role::List)
        .aria_label(section.title.clone())
}

fn spacer(width: f32) -> Element {
    Container::new()
        .width(width)
        .style(Style::new().flex_shrink(0.0))
        .build()
}

fn mark_glyph(theme: &ArtisanTheme, mark: Mark) -> Option<Element> {
    let (icon, ink) = match mark {
        Mark::Plain => return None,
        Mark::Pending => (AssetId::TABLER_CIRCLE_DASHED, theme.colors.text_muted),
        Mark::Active => (AssetId::TABLER_CIRCLE_DOT, theme.colors.text),
        Mark::Done => (AssetId::TABLER_CIRCLE_CHECK, theme.colors.text_muted),
        Mark::Failed => (AssetId::TABLER_CIRCLE_X, theme.colors.red.solid),
        Mark::Cancelled => (AssetId::TABLER_CIRCLE_MINUS, theme.colors.text_muted),
    };
    Some(IconSize::Md.glyph(icon, ink.to_reference_paint()))
}

fn progress_step(
    theme: &ArtisanTheme,
    key: String,
    step: &Step,
    emit: Rc<dyn Fn(InspectorAction)>,
) -> Element {
    let resolved = matches!(step.mark, Mark::Done | Mark::Cancelled);
    let ink = if matches!(step.mark, Mark::Plain | Mark::Pending) || resolved {
        theme.colors.text_muted
    } else {
        theme.colors.text
    };
    let role = if matches!(step.mark, Mark::Active) {
        TextRole::LabelStrong
    } else {
        TextRole::Label
    };
    let mut struck = role.style(theme);
    struck.strikethrough = resolved;
    let text = role
        .text(theme, step.text.clone())
        .hsl_color(ink.to_reference_text_color())
        .spans(vec![aqua_text::StyledSpan::new(step.text.clone(), struck)])
        .wrap(false)
        .overflow(OverflowMode::EndEllipsis)
        .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
        .build();
    let kind = if step.opens.is_some() {
        Row::MenuItem
    } else {
        Row::Key
    };
    let mut row = RowItem::new(key, *theme, kind, SURFACE, step.text.clone()).body(
        Container::row()
            .style(body().clip(true))
            .child(text)
            .build(),
    );
    if let Some(glyph) = mark_glyph(theme, step.mark) {
        row = row.leading(glyph);
    }
    if let Some(hint) = step.hint.clone() {
        let theme = *theme;
        row = row.hint(move || hint_card(&theme, &hint.title, &[Phrase::Muted(hint.text.clone())]));
    }
    if let Some(action) = step.opens.clone() {
        row = row
            .role(Role::Button)
            .on_activate(move || emit(action.clone()));
    }
    match step.depth {
        Depth::Step => row.build(),
        Depth::Nested => Container::row()
            .child(spacer(IconSize::Md.px() + Row::Key.gap().px()))
            .child(
                row.build()
                    .style(Style::new().flex_grow(1.0).min_width(Length::Pct(0.0))),
            )
            .build(),
    }
}

fn subagent(
    theme: &ArtisanTheme,
    agent: &Subagent,
    reduced: bool,
    emit: Rc<dyn Fn(InspectorAction)>,
) -> Element {
    let icon = agent.engine.map_or(AssetId::TABLER_BOT_ID, |engine| {
        crate::ui::engine::engine_icon(theme, engine)
    });
    let color = match agent.status {
        Status::Running | Status::AwaitingUser => theme.colors.text,
        Status::Done => theme.colors.unread,
        Status::Failed => theme.colors.red.solid,
        Status::Declined | Status::Cancelled => theme.colors.text_muted,
    };
    let open = InspectorAction::OpenAgent(agent.target.clone());
    let tooltip = agent.card.clone();
    let theme = *theme;
    RowItem::new(
        format!("artisan-overview-agent-{}", agent.id),
        theme,
        Row::MenuItem,
        SURFACE,
        agent.label.clone(),
    )
    .role(Role::Button)
    .leading(IconSize::Md.glyph(icon, theme.colors.text_muted.to_reference_paint()))
    .body(
        Container::row()
            .spaced(Row::MenuItem.gap())
            .style(body())
            .child(label(&theme, &agent.label, theme.colors.text, Span::Fit))
            .child(label(
                &theme,
                &agent.task,
                theme.colors.text_muted,
                Span::Fill,
            ))
            .build(),
    )
    .trailing(
        Container::new()
            .width(IconSize::Md.px())
            .height(IconSize::Md.px())
            .style(
                Style::new()
                    .flex_shrink(0.0)
                    .align(AlignItems::CENTER)
                    .justify(JustifyContent::CENTER),
            )
            .child(dot(color, agent.status == Status::Running && !reduced))
            .build(),
    )
    .on_activate(move || emit(open.clone()))
    .hint(move || render_agent_card(&tooltip, &theme))
    .build()
}

fn list_label(overview: &Overview) -> String {
    let agents = editor_ui::locale::count(overview.agents.len(), "agent", "agents");
    let shells = editor_ui::locale::count(
        overview.shells.len(),
        "background shell",
        "background shells",
    );
    match (overview.agents.is_empty(), overview.shells.is_empty()) {
        (false, true) => agents,
        (true, false) => shells,
        (false, false) | (true, true) => format!("{agents}, {shells}"),
    }
}

fn background_shell(theme: &ArtisanTheme, shell: &BackgroundShell) -> Element {
    let icon = match shell.kind {
        ShellKind::Command => AssetId::TABLER_TERMINAL_2,
        ShellKind::Watch => AssetId::TABLER_EYE,
    };
    RowItem::new(
        format!("artisan-overview-shell-{}", shell.id),
        *theme,
        Row::Key,
        SURFACE,
        shell.command.clone(),
    )
    .leading(IconSize::Md.glyph(icon, theme.colors.text_muted.to_reference_paint()))
    .body(
        Container::row()
            .style(body())
            .child(
                TextRole::Code
                    .text(theme, shell.command.clone())
                    .hsl_color(theme.colors.text.to_reference_text_color())
                    .wrap(false)
                    .overflow(OverflowMode::EndEllipsis)
                    .style(Style::new().min_width(Length::Pct(0.0)).flex_shrink(1.0))
                    .build(),
            )
            .build(),
    )
    .build()
}

fn body() -> Style {
    Style::new()
        .align(AlignItems::CENTER)
        .flex_grow(1.0)
        .min_width(Length::Pct(0.0))
}

fn dot(color: Oklch, pulsing: bool) -> Element {
    let mut style =
        Style::new()
            .flex_shrink(0.0)
            .background_paint(aqua::style::BackgroundPaint::Solid(
                color.to_reference_paint(),
            ));
    if pulsing {
        style = style.quad_pulse(QuadPulse {
            start_ms: 0,
            period_ms: PULSE_MS,
            min_opacity: 0.4,
        });
    }
    Container::new()
        .width(DOT)
        .height(DOT)
        .radius(DOT / 2.0)
        .style(style)
        .build()
}

const FIT_WIDEST_PCT: f32 = 70.0;

#[derive(Clone, Copy)]
enum Span {
    Fit,
    Fill,
    Trail,
}

fn label(theme: &ArtisanTheme, words: &str, color: Oklch, span: Span) -> Element {
    let text = TextRole::Label
        .text(theme, words.to_owned())
        .hsl_color(color.to_reference_text_color())
        .wrap(false)
        .overflow(OverflowMode::EndEllipsis)
        .build();
    let base = Style::new()
        .justify(JustifyContent::START)
        .min_width(Length::Pct(0.0))
        .clip(true);
    let style = match span {
        Span::Fit => base.flex_shrink(0.0).max_width(Length::Pct(FIT_WIDEST_PCT)),
        Span::Fill => base.flex_grow(1.0),
        Span::Trail => base.justify(JustifyContent::END).flex_grow(1.0),
    };
    Container::row().style(style).child(text).build()
}
