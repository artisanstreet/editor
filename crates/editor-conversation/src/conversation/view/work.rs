use super::Dispatch;
use crate::conversation::activity;
use crate::conversation::adapter::Action;
use crate::conversation::fold::{ActivityChain, RunSummary};
use crate::conversation::phase;
use aqua_core::Role;
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{Item, ItemId, ItemKind, RunId, Status, TextContent, Timestamp};
use editor_ui::kit::{HitArea, IconSize, Space, Spaced, TextRole};
use editor_ui::theme::ArtisanTheme;
use std::collections::HashMap;

const HEADER_TAIL: Space = Space::S8;

pub(crate) const fn line_role(mono: bool) -> TextRole {
    if mono {
        TextRole::Code
    } else {
        TextRole::Prose
    }
}

fn label(
    text: impl Into<String>,
    theme: &ArtisanTheme,
    foreground: aqua::style::HslTextColor,
    mono: bool,
) -> Element {
    line_role(mono)
        .text(theme, text.into())
        .hsl_color(foreground)
        .build()
}

fn spacer(space: Space) -> Element {
    Container::new()
        .width(Length::Pct(100.0))
        .height(space.px())
        .style(Style::new().flex_shrink(0.0))
        .build()
}

fn activator(
    theme: &ArtisanTheme,
    key: String,
    label: impl Into<String>,
    child: Element,
    on_activate: impl Fn() + 'static,
) -> Element {
    HitArea::new(key, theme, Role::Button, label)
        .child(child)
        .on_activate(on_activate)
        .build()
        .style(
            Style::new()
                .height(Length::Auto)
                .min_width(Length::Pct(0.0)),
        )
}

pub(crate) fn section_title(summary: &RunSummary, now: Timestamp) -> String {
    let end = summary.ended_at.unwrap_or(now);
    let elapsed = summary
        .started_at
        .and_then(|start| u64::try_from(end.saturating_sub(start)).ok())
        .unwrap_or(0);
    phase::section_title(summary.phase, summary.worked, elapsed)
}

#[expect(
    clippy::too_many_arguments,
    reason = "the work header takes its run, segment, summary, label, chevron and dispatch"
)]
pub(crate) fn header(
    theme: &ArtisanTheme,
    run: Option<&RunId>,
    segment: usize,
    has_work: bool,
    summary: Option<&RunSummary>,
    animated_label: Element,
    chevron: impl FnOnce(bool) -> Element,
    dispatch: Dispatch,
) -> Option<Element> {
    if segment != 0 {
        return None;
    }
    let summary = summary?;
    let controlled = (summary.phase.answered() || !summary.live()) && run.is_some() && has_work;
    let mut near = Container::row()
        .spaced(Space::S4)
        .style(
            Style::new()
                .min_width(Length::Pct(0.0))
                .align(AlignItems::CENTER),
        )
        .child(animated_label);
    if controlled {
        near = near.child(chevron(summary.open));
    }
    let near = Container::column()
        .width(Length::Pct(100.0))
        .style(Style::new().min_width(Length::Pct(0.0)))
        .child(near.build())
        .child(spacer(HEADER_TAIL))
        .build();
    match run.filter(|_| controlled).cloned() {
        Some(run) => {
            let open = !summary.open;
            let words = if open { "Show work" } else { "Hide work" };
            Some(activator(
                theme,
                format!("work-header-{run}"),
                words,
                near,
                move || {
                    dispatch(Action::ToggleWork {
                        run: run.clone(),
                        open,
                    });
                },
            ))
        }
        None => Some(near),
    }
}

pub(crate) fn chain(
    ids: &ActivityChain,
    open: bool,
    theme: &ArtisanTheme,
    phrase: impl FnOnce(String, aqua::style::HslTextColor) -> Element,
    chevron: impl FnOnce(bool, aqua::style::Hsla) -> Element,
    dispatch: Dispatch,
) -> Element {
    let key = ids.key().clone();
    let text = activity::chain_clause(ids.categories.iter().copied());
    let icon = activity::chain_icon(ids.categories.iter().copied());
    let color = if open {
        theme.colors.text
    } else {
        theme.colors.text_muted
    };
    let child = Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S4)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(IconSize::Md.glyph(icon, color.to_reference_paint()))
        .child(phrase(text.clone(), color.to_reference_text_color()))
        .child(chevron(open, color.to_reference_paint()))
        .build();
    activator(theme, format!("work-chain-{key}"), text, child, move || {
        dispatch(Action::ToggleChain {
            id: key.clone(),
            open: !open,
        });
    })
}

pub(crate) fn agent(
    item: &Item,
    theme: &ArtisanTheme,
    truncate: impl FnOnce(String, aqua::style::HslTextColor) -> Element,
    dispatch: Dispatch,
) -> Option<Element> {
    let ItemKind::Agent {
        description,
        thread,
        machine,
        ..
    } = &item.kind
    else {
        return None;
    };
    let task = match description {
        TextContent::Inline(text) => text.lines().next().unwrap_or_default().to_owned(),
        TextContent::Stored(_) => "Stored task. Open the agent to read it.".to_owned(),
    };
    let id = item.id.clone();
    let mut content = Container::row()
        .width(Length::Pct(100.0))
        .spaced(Space::S8)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(label(
            match item.status {
                Status::Running => "Agent working",
                Status::AwaitingUser => "Agent waiting",
                Status::Done | Status::Failed | Status::Declined | Status::Cancelled => "Agent",
            },
            theme,
            theme.colors.text.to_reference_text_color(),
            false,
        ))
        .child(truncate(
            task,
            theme.colors.text_muted.to_reference_text_color(),
        ));
    let open = match (thread, machine) {
        (Some(thread), Some(machine)) => {
            content = content.child(label(
                format!("on {}", machine.label),
                theme,
                theme.colors.text_muted.to_reference_text_color(),
                false,
            ));
            Action::OpenThread {
                host: editor_core::HostId(machine.id.clone()),
                thread: thread.clone(),
            }
        }
        (Some(thread), None) => Action::OpenAgentThread(thread.clone()),
        (None, _) => Action::OpenAgent(id.clone()),
    };
    Some(activator(
        theme,
        format!("work-agent-{id}"),
        "Open agent",
        content.build(),
        move || dispatch(open.clone()),
    ))
}

pub(crate) fn activity_row(
    item: &Item,
    expanded: bool,
    agents: &HashMap<ItemId, String>,
    theme: &ArtisanTheme,
    truncate: impl FnOnce(String, aqua::style::HslTextColor, bool) -> Element,
    dispatch: Dispatch,
) -> Option<Element> {
    activity::category(item)?;
    let words = activity::line(item, agents);
    let image = activity::image_path(item);
    let target = match image {
        Some(_) => TextRole::Prose
            .inheriting_color(theme, words.object)
            .overflow(aqua_text::overflow::OverflowMode::EndEllipsis)
            .style(
                Style::new()
                    .min_width(Length::Px(0.0))
                    .flex_grow(1.0)
                    .text_wrap(false),
            )
            .build(),
        None => truncate(
            words.object,
            theme.colors.text_muted.to_reference_text_color(),
            words.code,
        ),
    };
    let line = Container::row()
        .spaced(Space::S8)
        .style(
            Style::new()
                .align(AlignItems::CENTER)
                .min_width(Length::Pct(0.0)),
        )
        .child(
            Container::row()
                .style(Style::new().min_width(Length::Px(72.0)).flex_shrink(0.0))
                .child(label(
                    words.verb,
                    theme,
                    theme.colors.text.to_reference_text_color(),
                    false,
                ))
                .build(),
        )
        .child(target)
        .build();
    let sentence = if let Some(path) = image {
        let id = item.id.clone();
        HitArea::new(
            format!("work-item-{id}"),
            theme,
            Role::Button,
            format!("{} image {path}", if expanded { "Hide" } else { "Show" }),
        )
        .child(line)
        .on_activate(move || {
            dispatch(Action::ToggleItem {
                id: id.clone(),
                expanded: !expanded,
            });
        })
        .build_text_row(theme)
    } else {
        Container::new()
            .width(Length::Pct(100.0))
            .style(Style::new().min_width(Length::Pct(0.0)))
            .child(line)
            .build()
    };
    Some(sentence)
}
