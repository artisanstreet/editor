use crate::core::{Core, HostData, Screen};
use crate::frame::view::{Sidebar, sidebar_view};
use crate::sidebar::rail::{Glyph, destination};
use crate::ui::kit::{IconSize, TextRole};
use crate::ui::project_mark::{self, Forge};
use crate::ui::theme::ArtisanTheme;
use aqua_core::{BackgroundPaint, BackgroundStop, GradientColorSpace};
use aqua_ui::{
    AlignItems, JustifyContent,
    element::{Container, Element},
    style::{Length, Style},
};
use artisan_api::{Item, ItemKind, Phase, Project, Status, TextContent};
use editor_assets::AssetId;

pub(crate) struct Preview<'a> {
    host: &'a HostData,
    project: Option<&'a Project>,
}

fn centered() -> Style {
    Style::new()
        .align(AlignItems::CENTER)
        .justify(JustifyContent::CENTER)
}

fn grow() -> Style {
    Style::new()
        .flex_grow(1.0)
        .min_width(Length::Px(0.0))
        .min_height(Length::Px(0.0))
}

fn blue(theme: &ArtisanTheme) -> Style {
    let c = theme.colors;
    Style::new().background_paint(BackgroundPaint::LinearGradient {
        angle: 155.0,
        color_space: GradientColorSpace::Oklab,
        stops: [
            BackgroundStop {
                percentage: 0.0,
                color: c.action_top.to_reference_paint(),
            },
            BackgroundStop {
                percentage: 1.0,
                color: c.action_bottom.to_reference_paint(),
            },
        ],
    })
}

fn disk(theme: &ArtisanTheme, asset: AssetId, size: f32) -> Element {
    Container::new()
        .width(size)
        .height(size)
        .radius(size / 2.0)
        .style(centered())
        .style(blue(theme))
        .child(IconSize::Lg.glyph(asset, theme.colors.action_text.to_reference_paint()))
        .build()
}

impl<'a> Preview<'a> {
    pub(crate) fn selected(core: &'a Core) -> Option<Self> {
        let Screen::Thread { host, thread } = core.workspace_screen() else {
            return None;
        };
        let host = core.host(host)?;
        let project = match std::env::var("ARTISAN_DAEMON_PREVIEW").as_deref() {
            Ok("assistant") => None,
            Ok("project") => Some(host.projects.get(&host.threads.get(thread)?.project_id)?),
            _ => return None,
        };
        Some(Self { host, project })
    }

    fn icon(&self, theme: &ArtisanTheme, project: Option<&Project>, size: f32) -> Element {
        match project {
            None => disk(theme, AssetId::TABLER_BOT_ID, size),
            Some(project) => match project_mark::icon(self.host, &project.id, theme.colors.mode) {
                Some(image) => {
                    aqua_ui::element::Media::new(aqua_core::ImageRef::with_lease(image.id(), image))
                        .width(size)
                        .height(size)
                        .fit(aqua_core::image::ImageFit::Contain)
                        .build()
                }
                None => Container::new()
                    .width(size)
                    .height(size)
                    .style(centered())
                    .child(project_mark::project_mark(
                        None,
                        &Forge::of(self.host.repository(&project.id), theme.colors.mode),
                        IconSize::Lg,
                        theme.colors.text.to_reference_paint(),
                    ))
                    .build(),
            },
        }
    }

    fn name(project: Option<&Project>) -> String {
        project.map_or_else(|| "Bev".to_owned(), |p| p.name.clone())
    }

    fn tree(&self, theme: &ArtisanTheme) -> Element {
        let row = |project: Option<&Project>| {
            let active = project == self.project;
            let mut line = Container::row()
                .height(50.0)
                .padding(8.0)
                .gap(10.0)
                .radius(11.0)
                .style(Style::new().align(AlignItems::CENTER))
                .child(self.icon(theme, project, 32.0));
            if active {
                line = line.style(Style::new().background(theme.colors.selected.to_paint()));
            }
            line.child(
                TextRole::LabelStrong
                    .text(theme, Self::name(project))
                    .build(),
            )
            .build()
        };
        let tint = theme.colors.text_muted.to_reference_paint();
        Container::column()
            .gap(5.0)
            .child(row(None))
            .children(
                self.host
                    .projects
                    .values()
                    .filter(|p| !p.removed && !p.id.is_scratch())
                    .map(|p| row(Some(p))),
            )
            .child(Container::new().height(14.0).build())
            .children(
                [
                    (
                        IconSize::Md.glyph(AssetId::TABLER_LIST_DETAILS, tint),
                        "Home",
                    ),
                    (IconSize::Md.glyph(AssetId::TABLER_SEARCH, tint), "Search"),
                    (destination(Glyph::Bag, tint, 16.0), "Marketplace"),
                    (destination(Glyph::Laptop, tint, 16.0), "Computers"),
                    (destination(Glyph::Bars, tint, 16.0), "Usage"),
                ]
                .into_iter()
                .map(|(icon, label)| {
                    Container::row()
                        .height(38.0)
                        .padding(10.0)
                        .gap(12.0)
                        .style(Style::new().align(AlignItems::CENTER))
                        .child(icon)
                        .child(TextRole::Label.text(theme, label).build())
                        .build()
                }),
            )
            .build()
    }

    pub(crate) fn render<'b>(
        &self,
        theme: &ArtisanTheme,
        mut sidebar: Sidebar,
        titlebar: Element,
        items: impl Iterator<Item = &'b Item>,
    ) -> Element {
        sidebar.tree = Some(self.tree(theme));
        let header = Container::row()
            .style(centered().absolute_at(Some(0.0), Some(5.0), Some(0.0), None))
            .child(
                Container::column()
                    .padding(10.0)
                    .style(
                        Style::new()
                            .min_width(Length::Px(148.0))
                            .background(theme.colors.background.to_paint()),
                    )
                    .border((1.0, theme.colors.line.to_paint()))
                    .radius(17.0)
                    .style(centered())
                    .gap(6.0)
                    .child(self.icon(theme, self.project, 40.0))
                    .child(
                        Container::row()
                            .gap(5.0)
                            .style(centered())
                            .child(
                                TextRole::Title
                                    .text(theme, Self::name(self.project))
                                    .build(),
                            )
                            .child(IconSize::Sm.glyph(
                                AssetId::TABLER_CHEVRON_DOWN,
                                theme.colors.text_muted.to_reference_paint(),
                            ))
                            .build(),
                    )
                    .build(),
            )
            .build();
        let messages = items.filter_map(|item| match &item.kind {
            ItemKind::UserMessage {
                text: TextContent::Inline(text),
                ..
            } => Some(bubble(theme, text, false)),
            ItemKind::AssistantMessage {
                text: TextContent::Inline(text),
                phase: Phase::Final,
            } if item.status == Status::Done => Some(bubble(theme, text, true)),
            _ => None,
        });
        let chat = Container::column()
            .width(Length::Pct(100.0))
            .style(grow().max_width(Length::Px(768.0)))
            .gap(24.0)
            .child(
                Container::column()
                    .style(grow().justify(JustifyContent::END))
                    .clip(true)
                    .gap(18.0)
                    .children(messages)
                    .build(),
            )
            .child(composer(theme))
            .build();
        let sheet = Container::column()
            .style(
                grow()
                    .align(AlignItems::CENTER)
                    .background(theme.colors.background.to_paint()),
            )
            .border((1.0, theme.colors.line.to_paint()))
            .radius(14.0)
            .padding(24.0)
            .gap(16.0)
            .child(Container::new().height(42.0).build())
            .child(chat)
            .build();
        Container::row()
            .style(grow())
            .child(sidebar_view(theme, sidebar))
            .child(
                Container::column()
                    .style(grow())
                    .child(titlebar)
                    .child(sheet)
                    .child(header)
                    .build(),
            )
            .build()
    }
}

fn bubble(theme: &ArtisanTheme, text: &str, agent: bool) -> Element {
    let (side, fill, ink) = if agent {
        (JustifyContent::START, blue(theme), theme.colors.action_text)
    } else {
        (
            JustifyContent::END,
            Style::new().background(theme.colors.selected.to_paint()),
            theme.colors.text,
        )
    };
    Container::row()
        .style(Style::new().justify(side).flex_shrink(0.0))
        .child(
            Container::row()
                .style(fill.max_width(Length::Pct(78.0)))
                .radius(21.0)
                .padding(13.0)
                .child(
                    TextRole::Prose
                        .text(theme, text.to_owned())
                        .hsl_color(ink.to_reference_text_color())
                        .build(),
                )
                .build(),
        )
        .build()
}

fn composer(theme: &ArtisanTheme) -> Element {
    let c = theme.colors;
    Container::row()
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .background(c.surface.to_paint()),
        )
        .border((1.0, c.line_strong.to_paint()))
        .radius(28.0)
        .padding(8.0)
        .gap(14.0)
        .child(TextRole::Heading.text(theme, " +").build())
        .child(
            TextRole::Prose
                .text(theme, "Send a message")
                .style(grow())
                .hsl_color(c.text_faint.to_reference_text_color())
                .build(),
        )
        .child(IconSize::Lg.glyph(AssetId::TABLER_MICROPHONE, c.text.to_reference_paint()))
        .child(disk(theme, AssetId::TABLER_ARROW_UP, 40.0))
        .build()
}
