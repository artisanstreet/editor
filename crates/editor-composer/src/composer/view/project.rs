use super::{
    ComposerAction, Dispatch, MENU_VIEWPORT_MARGIN, PROJECT_ACTIONS, PROJECT_EDGE_BOTTOM,
    PROJECT_EDGE_TOP, PROJECT_MENU_WIDTH, PROJECT_ROWS_SHOWN, PROJECT_SCROLL, PROJECT_TAB_WIDTH,
};
use aqua_ui::{
    element::{Container, Element},
    style::{Length, Style},
};
use editor_assets::AssetId;
use editor_ui::{
    form::Form,
    kit::{Divider, IconSize, Lead, Picker, Row, RowItem, Space, Surface, Trigger, TriggerSize},
    theme::ArtisanTheme,
};
use std::rc::Rc;

pub fn project_menu(
    theme: &ArtisanTheme,
    host: &editor_core::HostData,
    picker: &super::super::picker::PickerState,
    selected: Option<&artisan_api::ProjectId>,
    viewport: aqua_core::Size,
    offset: aqua_core::Point,
    dispatch: &Dispatch,
) -> Element {
    let surface = Surface::Picker(Picker::List);
    let row = Row::MenuItem;
    let muted = theme.colors.text_muted.to_reference_paint();
    let item =
        |key: String, title: String, leading: Element, chosen: bool, action: ComposerAction| {
            let dispatch = Rc::clone(dispatch);
            let mut item = RowItem::new(key, *theme, row, surface, title)
                .leading(leading)
                .on_activate(move || dispatch(action.clone()));
            if chosen {
                item = item.trailing(IconSize::Md.glyph(AssetId::TABLER_CHECK, muted));
            }
            item.build().aria_selected(chosen)
        };
    let mut rows = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().min_width(Length::Pct(0.0)));
    for id in &picker.projects {
        let Some(project) = host.projects.get(id) else {
            continue;
        };
        rows = rows.child(item(
            format!("composer-project-{id}"),
            project.name.clone(),
            editor_ui::project_mark::Mark::of(host, id, theme.colors.mode)
                .view(theme.colors.text_muted),
            selected == Some(id),
            ComposerAction::ChooseProject(id.clone()),
        ));
    }
    let mut commands = Vec::with_capacity(3);
    let mut action_height = surface.padding_px().mul_add(2.0, row.height(theme));
    let scratch = artisan_api::ProjectId::scratch();
    if host
        .projects
        .get(&scratch)
        .is_some_and(|project| !project.removed)
    {
        action_height += row.height(theme) + Divider::Rule.height(theme);
        commands.push(item(
            "composer-project-No project".to_owned(),
            "No project".to_owned(),
            IconSize::Md.glyph(AssetId::TABLER_MESSAGE_CIRCLE, muted),
            selected == Some(&scratch),
            ComposerAction::ChooseProject(scratch),
        ));
        commands.push(Divider::Rule.build(theme, surface.padding_px()));
    }
    commands.push(item(
        "composer-project-New project".to_owned(),
        "New project".to_owned(),
        IconSize::Md.glyph(AssetId::TABLER_FOLDER_PLUS, muted),
        false,
        ComposerAction::NewProject,
    ));
    let width = PROJECT_MENU_WIDTH.min((viewport.w - MENU_VIEWPORT_MARGIN).max(0.0));
    let sheet = Surface::Picker(Picker::Sheet);
    let actions = surface.build(theme, commands).with_key(PROJECT_ACTIONS);
    let content = if picker.projects.is_empty() {
        actions
    } else {
        let pad = sheet.padding_px();
        let top = pad + action_height + Space::S6.px();
        let available = (viewport.h - MENU_VIEWPORT_MARGIN - top - pad).max(row.height(theme));
        let height = super::rows(picker.projects.len().min(PROJECT_ROWS_SHOWN)) * row.height(theme);
        editor_ui::scroll_edge::InsetSection {
            edges: &picker.project_edges,
            scroller: PROJECT_SCROLL,
            top: PROJECT_EDGE_TOP,
            bottom: PROJECT_EDGE_BOTTOM,
            color: editor_ui::scroll_edge::inset_shadow_color(theme),
            viewport_height: top + height.min(available) + pad,
            offset,
            surface: sheet,
            row_top: top,
            row_inset: pad + surface.padding_px(),
        }
        .build(rows, actions)
        .with_key("composer-project-list")
    };
    sheet
        .build(theme, vec![content])
        .style(editor_ui::kit::surface::Depth::Raised.style(theme, theme.colors.surface))
        .style(
            Style::new()
                .width(Length::Px(width))
                .min_width(Length::Px(width))
                .max_width(Length::Px(width))
                .flex_shrink(0.0),
        )
        .with_key("composer-project-menu")
}

pub(crate) fn project_tab(
    theme: &ArtisanTheme,
    controller: &super::super::controller::Composer,
    host: &editor_core::HostData,
    dispatch: Dispatch,
) -> Option<Element> {
    let fitted = |element: Element| {
        Container::new()
            .style(
                Style::new()
                    .min_width(Length::Pct(0.0))
                    .flex_shrink(if theme.form == Form::Narrow { 3.0 } else { 1.0 })
                    .max_width(Length::Px(PROJECT_TAB_WIDTH)),
            )
            .child(element)
            .build()
    };
    match &controller.target {
        super::super::controller::ComposerTarget::Thread { thread, .. } => {
            let thread = host.threads.get(thread)?;
            let project = host.projects.get(&thread.project_id)?;
            Some(fitted(
                RowItem::new(
                    "composer-project",
                    *theme,
                    Row::Heading,
                    Surface::Composer,
                    project.name.clone(),
                )
                .leading(
                    editor_ui::project_mark::Mark::of(host, &thread.project_id, theme.colors.mode)
                        .view(theme.colors.text_muted),
                )
                .build(),
            ))
        }
        super::super::controller::ComposerTarget::NewThread { .. } => {
            let project = controller
                .project(host)
                .filter(|id| host.projects.contains_key(id));
            let name = project
                .as_ref()
                .and_then(|id| host.projects.get(id))
                .map_or_else(
                    || {
                        if theme.form == Form::Narrow {
                            "Project"
                        } else {
                            "Choose a project"
                        }
                        .to_owned()
                    },
                    |project| project.name.clone(),
                );
            let lead = Lead::Avatar(project.as_ref().map_or_else(
                || {
                    IconSize::Md.glyph(
                        AssetId::TABLER_FOLDER,
                        theme.colors.text_muted.to_reference_paint(),
                    )
                },
                |id| {
                    editor_ui::project_mark::Mark::of(host, id, theme.colors.mode)
                        .view(theme.colors.text_muted)
                },
            ));
            let open = controller.picker.menu == Some(super::super::picker::Menu::Project);
            Some(fitted(
                Trigger::new("composer-project", *theme, TriggerSize::Sm, name)
                    .lead(lead)
                    .open(open)
                    .on_activate(move || dispatch(ComposerAction::ToggleProject))
                    .build(),
            ))
        }
    }
}
