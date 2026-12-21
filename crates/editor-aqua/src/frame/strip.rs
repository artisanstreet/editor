use crate::frame::sidebar::{Command, Event};
use crate::sidebar::list::RowState;
use crate::ui::form::Form;
use crate::ui::kit::{
    HitArea, IconSize, Link, LinkTone, Radius, Row, RowItem, Space, Spaced, Surface, TextRole,
};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::scene::QuadPulse;
use aqua_core::{Role, Transform2D};
use aqua_text::overflow::OverflowMode;
use aqua_ui::element::{Container, Element, Text};
use aqua_ui::style::{Length, Style};
use aqua_ui::{AlignItems, JustifyContent};
use artisan_api::{ItemId, ProjectId, ThreadId};
use editor_assets::AssetId;
use std::rc::Rc;

const ROW: Row = Row::Heading;
pub(crate) fn height(theme: &ArtisanTheme) -> f32 {
    ROW.height(theme).max(38.0)
}

pub(crate) fn bar_height(theme: &ArtisanTheme) -> f32 {
    height(theme) + Space::S4.px()
}
pub const RADIUS: Radius = Radius::Panel;
const DAEMON_WIDTH: f32 = 204.0;
const MIN_WIDTH: f32 = 96.0;
const MAX_WIDTH: f32 = 720.0;
const PULSE_MS: u32 = 1_600;
pub(crate) const OUTLINE_HEADER: &str = "artisan-thread-outline-header";
pub const OUTLINE_CHEVRON: &str = "artisan-thread-outline-chevron";
const OUTLINE_EDGE: IconSize = IconSize::Md;

pub use crate::ui::project_mark::Mark;

pub struct Tab {
    pub id: ThreadId,
    pub project: ProjectId,
    pub daemon: Option<(artisan_api::daemon::Avatar, artisan_api::daemon::Appearance)>,
    pub trail: Vec<(ItemId, String)>,
    pub title: String,
    pub location: Option<String>,
    pub url: Option<String>,
    pub mark: Mark,
    pub state: RowState,
    pub active: bool,
    pub outline: Option<f32>,
}

impl Tab {
    fn personal(&self) -> bool {
        self.daemon.is_some() && self.trail.is_empty() && self.project.is_scratch()
    }
}

impl std::fmt::Debug for Tab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tab").finish_non_exhaustive()
    }
}

#[must_use]
pub fn strip(
    theme: &ArtisanTheme,
    tabs: &[Tab],
    reduced: bool,
    emit: &Rc<dyn Fn(Event)>,
) -> Vec<Element> {
    tabs.iter()
        .filter(|tab| tab.active)
        .map(|tab| tab_view(theme, tab, reduced, Rc::clone(emit)))
        .collect()
}

pub(crate) fn portrait(
    theme: &ArtisanTheme,
    tabs: &[Tab],
    emit: &Rc<dyn Fn(Event)>,
    zoom: f64,
) -> Option<Element> {
    let tab = tabs.iter().find(|tab| tab.active && tab.personal())?;
    let (icon, look) = tab.daemon?;
    let avatar = match icon {
        artisan_api::daemon::Avatar::Studio => editor_ui::companion::view(look, 88.),
        _ => super::inbox::avatar(theme, &tab.project, &tab.mark, (icon, look), IconSize::Xl),
    };
    let factor = 1. / crate::measure::narrow(zoom);
    let id = tab.id.clone();
    let emit = Rc::clone(emit);
    let name = tab_label(tab, true);
    let button = HitArea::new(
        "artisan-personal-portrait",
        theme,
        Role::Button,
        format!("Activity for {name}"),
    )
    .child(
        Container::column()
            .width(DAEMON_WIDTH)
            .style(Style::new().align(AlignItems::CENTER))
            .child(avatar)
            .child(words(
                TextRole::Heading.text(theme, name),
                theme.colors.text,
                false,
            ))
            .build(),
    )
    .on_activate(move || emit(Event::Navigate(Command::Open(id.clone()))))
    .build();
    Some(
        Container::column()
            .width(DAEMON_WIDTH * factor)
            .style(Style::new().align(AlignItems::CENTER))
            .child(
                Container::column()
                    .width(DAEMON_WIDTH)
                    .style(Style::new().align(AlignItems::CENTER).transform(
                        Transform2D::scale(factor, factor).then(Transform2D::translate(
                            DAEMON_WIDTH * (1. - factor) * 0.5,
                            0.,
                        )),
                    ))
                    .child(shade(theme))
                    .child(button)
                    .build(),
            )
            .build(),
    )
}

fn shade(theme: &ArtisanTheme) -> Element {
    use aqua_core::vector::{Brush, Drawing, GradientStop, PaintedPath, PathCommand, VectorSource};
    use aqua_core::{DisplayItem, Point, Rect, Size};
    use std::sync::Arc;
    let color = theme.colors.background;
    let stops = [
        (0., 1.),
        (0.43, 1.),
        (0.63, 0.95),
        (0.78, 0.67),
        (0.91, 0.19),
        (1., 0.),
    ]
    .into_iter()
    .map(|(position, alpha)| GradientStop {
        position,
        color: color.with_alpha(alpha).to_paint(),
    })
    .collect();
    let center = Point::new(1., 0.);
    let mut path = PaintedPath::fill(
        vec![
            PathCommand::Move(Point::ZERO),
            PathCommand::Line(Point::new(2., 0.)),
            PathCommand::Line(Point::new(2., 1.)),
            PathCommand::Line(Point::new(0., 1.)),
            PathCommand::Close,
        ],
        Brush::Radial {
            center,
            focal: center,
            radius: 1.,
            stops,
        },
    );
    let width = 640.;
    let height = 116.;
    path.transform = Transform2D::scale(width * 0.5, height);
    let drawing = Arc::new(Drawing {
        view_box: Rect::from_origin_size(Point::ZERO, Size::new(width, height)),
        paths: vec![path],
    });
    aqua_ui::element::Canvas::new()
        .width(width)
        .height(height)
        .style(Style::new().absolute_at(
            Some((DAEMON_WIDTH - width) * 0.5),
            Some(bar_height(theme)),
            None,
            None,
        ))
        .on_paint(move |bounds| {
            vec![DisplayItem::Vector {
                bounds,
                source: VectorSource::Drawing(drawing.clone()),
                opacity: 1.,
            }]
        })
        .build()
        .exclude_from_hit_testing()
}

fn tab_color(theme: &ArtisanTheme, tab: &Tab) -> Oklch {
    if tab.active {
        theme.colors.text
    } else {
        theme.colors.text_muted
    }
}

fn tab_action(label: String, daemon: bool) -> (Role, String) {
    if daemon {
        (Role::Button, format!("Activity for {label}"))
    } else {
        (Role::Group, label)
    }
}

fn tab_label(tab: &Tab, daemon: bool) -> String {
    if daemon {
        tab.location.clone().unwrap_or_else(|| tab.title.clone())
    } else {
        tab.location
            .iter()
            .map(String::as_str)
            .chain([tab.title.as_str()])
            .chain(tab.trail.iter().map(|(_, name)| name.as_str()))
            .collect::<Vec<_>>()
            .join(" / ")
    }
}

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the tab label is inset sideways only, and the kit spacing pads all four sides"
)]
fn tab_view(theme: &ArtisanTheme, tab: &Tab, reduced: bool, emit: Rc<dyn Fn(Event)>) -> Element {
    let color = tab_color(theme, tab);
    let id = tab.id.clone();
    let avatar = tab.daemon.filter(|_| tab.trail.is_empty());
    let daemon = avatar.is_some();
    let label = tab_label(tab, daemon);
    if tab.personal() {
        return Container::column()
            .width(DAEMON_WIDTH)
            .height(bar_height(theme))
            .style(Style::new().justify(JustifyContent::END))
            .child(
                Container::new()
                    .height(height(theme))
                    .width(DAEMON_WIDTH)
                    .build()
                    .with_key(format!("artisan-tab-{}", tab.id))
                    .debug_selector(crate::frame::seam::ACTIVE),
            )
            .build();
    }
    let content = {
        let content = Container::row()
            .spaced(Space::S6)
            .style(
                TextRole::Label
                    .inherit(theme)
                    .hsl_text_color(color.to_reference_text_color())
                    .flex_grow(1.0)
                    .min_width(Length::Pct(0.0))
                    .padding_insets(aqua_core::Insets::hv(Space::S4.px(), 0.0))
                    .align(AlignItems::CENTER)
                    .justify(if daemon {
                        JustifyContent::CENTER
                    } else {
                        JustifyContent::START
                    }),
            )
            .children(avatar.map(|icon| {
                super::inbox::avatar(theme, &tab.project, &tab.mark, icon, IconSize::Md)
            }))
            .children(daemon.then(|| {
                words(
                    TextRole::LabelStrong.text(theme, label.clone()),
                    color,
                    false,
                )
            }))
            .children(
                tab.location
                    .as_ref()
                    .filter(|_| !daemon)
                    .map(|location_label| location(theme, tab, location_label, Rc::clone(&emit))),
            )
            .children(
                tab.location
                    .as_ref()
                    .filter(|_| !daemon && theme.form != Form::Narrow)
                    .map(|_| separator(theme)),
            )
            .children((!daemon).then(|| thread(theme, tab, reduced, Rc::clone(&emit))))
            .children(agents(theme, tab, &emit))
            .children(
                tab.outline
                    .map(|flip| outline(theme, flip, Rc::clone(&emit))),
            )
            .build();
        let content = match tab.outline {
            Some(progress) => content
                .style(Style::new().transform(header_shift(progress)))
                .with_key(OUTLINE_HEADER),
            None => content,
        };
        RowItem::new(
            format!("artisan-tab-row-{}", tab.id),
            *theme,
            ROW,
            Surface::Card,
            label.clone(),
        )
        .body(content)
        .build()
    };
    let (role, label) = tab_action(label, daemon);
    let area = HitArea::new(format!("artisan-tab-{}", tab.id), theme, role, label)
        .child(
            Container::column()
                .height(height(theme))
                .style(
                    Style::new()
                        .flex_grow(1.0)
                        .min_width(Length::Px(0.0))
                        .justify(JustifyContent::CENTER),
                )
                .child(content)
                .build(),
        )
        .on_activate(move || emit(Event::Navigate(Command::Open(id.clone()))))
        .build();
    let area = if tab.active {
        area.debug_selector(crate::frame::seam::ACTIVE)
    } else {
        area
    };
    Container::column()
        .height(if tab.active {
            bar_height(theme)
        } else {
            height(theme)
        })
        .style(
            Style::new()
                .justify(JustifyContent::END)
                .min_width(Length::Px(if daemon { DAEMON_WIDTH } else { MIN_WIDTH }))
                .max_width(Length::Px(MAX_WIDTH))
                .flex_shrink(1.0),
        )
        .child(area)
        .build()
}

fn location(
    theme: &ArtisanTheme,
    tab: &Tab,
    location_label: &str,
    emit: Rc<dyn Fn(Event)>,
) -> Element {
    let name = if let Some(url) = &tab.url {
        let url = url.clone();
        Link::new(
            "artisan-thread-repository-link",
            *theme,
            LinkTone::Link,
            location_label,
        )
        .on_activate(move || emit(Event::Navigate(Command::OpenUrl(url.clone()))))
        .build()
        .aria_label(format!("Open {location_label}"))
    } else {
        let project = tab.project.clone();
        Link::new(
            "artisan-thread-project-link",
            *theme,
            LinkTone::Crumb,
            location_label,
        )
        .on_activate(move || emit(Event::Navigate(Command::Project(project.clone()))))
        .build()
        .aria_label(format!("New thread in {location_label}"))
    };
    Container::row()
        .spaced(Space::S4)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(tab.mark.view(theme.colors.text_muted))
        .children((theme.form != Form::Narrow).then_some(name))
        .build()
}

fn words(text: Text, color: Oklch, fill: bool) -> Element {
    frame(text.hsl_color(color.to_reference_text_color()), fill)
}

fn frame(text: Text, fill: bool) -> Element {
    Container::row()
        .style(
            Style::new()
                .flex_grow(if fill { 1.0 } else { 0.0 })
                .flex_shrink(1.0)
                .min_width(Length::Pct(0.0))
                .clip(true),
        )
        .child(
            text.wrap(false)
                .overflow(OverflowMode::EndEllipsis)
                .style(Style::new().min_width(Length::Px(0.0)).flex_shrink(1.0))
                .build(),
        )
        .build()
}

fn separator(theme: &ArtisanTheme) -> Element {
    words(
        TextRole::Label.text(theme, "/"),
        theme.colors.text_muted,
        false,
    )
}

fn thread(theme: &ArtisanTheme, tab: &Tab, reduced: bool, emit: Rc<dyn Fn(Event)>) -> Element {
    let pulsing = tab.state == RowState::Working && !reduced;
    if tab.trail.is_empty() {
        title(
            frame(Text::new(tab.title.clone()), tab.outline.is_none()),
            pulsing,
        )
    } else {
        title(
            Link::new(
                "artisan-thread-crumb",
                *theme,
                LinkTone::Crumb,
                tab.title.clone(),
            )
            .on_activate(move || emit(Event::Navigate(Command::Agent(None))))
            .build()
            .aria_label(format!("Open {}", tab.title)),
            pulsing,
        )
    }
}

fn agents(theme: &ArtisanTheme, tab: &Tab, emit: &Rc<dyn Fn(Event)>) -> Vec<Element> {
    let last = tab.trail.len().saturating_sub(1);
    tab.trail
        .iter()
        .enumerate()
        .flat_map(|(index, (agent, name))| {
            let emit = Rc::clone(emit);
            let target = agent.clone();
            let crumb = Link::new(
                format!("artisan-agent-crumb-{agent}"),
                *theme,
                LinkTone::Crumb,
                name.clone(),
            )
            .current(index == last)
            .on_activate(move || emit(Event::Navigate(Command::Agent(Some(target.clone())))))
            .build()
            .aria_label(format!("Open {name}"));
            [separator(theme), crumb]
        })
        .collect()
}

fn title(label: Element, pulsing: bool) -> Element {
    if pulsing {
        Container::row()
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_width(Length::Pct(0.0))
                    .quad_pulse(QuadPulse {
                        start_ms: 0,
                        period_ms: PULSE_MS,
                        min_opacity: 0.4,
                    }),
            )
            .child(label)
            .build()
    } else {
        label
    }
}

#[must_use]
pub(crate) fn header_shift(progress: f32) -> Transform2D {
    Transform2D::translate(0.0, crate::ui::kit::Inset::Edge.px() * progress)
}

#[must_use]
pub(crate) fn flip(progress: f32) -> Transform2D {
    let centre = OUTLINE_EDGE.px() / 2.0;
    let scale = 2.0f32.mul_add(-progress, 1.0);
    let scale = scale.abs().max(0.01).copysign(scale);
    Transform2D::translate(0.0, -centre)
        .then(Transform2D::scale(1.0, scale))
        .then(Transform2D::translate(0.0, centre))
}

fn outline(theme: &ArtisanTheme, progress: f32, emit: Rc<dyn Fn(Event)>) -> Element {
    let edge = OUTLINE_EDGE.px();
    let chevron = Container::new()
        .width(edge)
        .height(edge)
        .style(Style::new().flex_shrink(0.0).transform(flip(progress)))
        .child(OUTLINE_EDGE.glyph(
            AssetId::TABLER_CHEVRON_DOWN,
            theme.colors.text_muted.to_reference_paint(),
        ))
        .build()
        .with_key(OUTLINE_CHEVRON);
    let hit = HitArea::new(
        "artisan-thread-outline",
        theme,
        Role::Button,
        "Messages in this thread",
    )
    .child(chevron)
    .on_activate(move || emit(Event::Navigate(Command::Outline)))
    .build();
    Container::new()
        .width(edge)
        .height(edge)
        .style(Style::new().flex_shrink(0.0))
        .child(hit)
        .build()
}
