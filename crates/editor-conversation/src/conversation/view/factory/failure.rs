use super::RowFactory;
use crate::conversation::adapter::Action;
use crate::conversation::fold::{Diagnostic, GoalEvent, Recovery, SystemNotice, diagnostic};
use aqua_core::{DisplayItem, LiveRegion};
use aqua_ui::AlignItems;
use aqua_ui::element::{Canvas, Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{EngineId, ErrorKind, Item, ItemId, ItemKind};
use editor_assets::AssetId;
use editor_ui::carved::face::Outline;
use editor_ui::chrome::card::hex;
use editor_ui::kit::surface::frame;
use editor_ui::kit::{
    Finish, IconButton, IconButtonSize, IconSize, Space, Spaced, Surface, TextRole,
};
use editor_ui::theme::{ArtisanTheme, Oklch};
use std::rc::Rc;

enum Presentation {
    Card(Summary),
    Inline(AssetId, String),
}

impl GoalEvent {
    fn label(self) -> &'static str {
        match self {
            Self::Set => "Goal set",
            Self::Updated => "Goal updated",
            Self::Paused => "Goal paused",
            Self::Blocked => "Goal blocked",
            Self::Complete => "Goal completed",
            Self::Cleared => "Goal cleared",
            Self::UsageLimited => "Goal paused at the usage limit",
            Self::BudgetLimited => "Goal paused at the budget limit",
        }
    }
}

struct Summary {
    title: String,
    body: String,
    color: Oklch,
    icon: AssetId,
}

fn refusal_text(diagnostic: Diagnostic<'_>) -> (&str, Diagnostic<'_>) {
    let fallback = "The model’s safeguards flagged this request.";
    let Diagnostic::Inline(text) = diagnostic else {
        return (fallback, diagnostic);
    };
    let (summary, details) = text.split_once("\n\n").unwrap_or((text, ""));
    if !summary.starts_with("The model’s safeguards ") {
        return (fallback, diagnostic);
    }
    (
        summary,
        if details.is_empty() {
            Diagnostic::Empty
        } else {
            Diagnostic::Inline(details)
        },
    )
}

fn summary<'a>(
    theme: &ArtisanTheme,
    engine: Option<EngineId>,
    kind: ErrorKind,
    retryable: bool,
    diagnostic: Diagnostic<'a>,
) -> (Summary, Diagnostic<'a>) {
    let colors = &theme.colors;
    let name = match engine {
        Some(EngineId::Claude) => "Claude",
        Some(engine) => engine.display_name(),
        None => "The model",
    };
    let (title, body, color) = match kind {
        ErrorKind::Api if retryable => (
            format!("{name} couldn’t finish this request"),
            "This may be temporary. You can try again in a moment.",
            colors.red.text,
        ),
        ErrorKind::Api => (
            format!("{name} couldn’t process this request"),
            "The provider returned an error.",
            colors.red.text,
        ),
        ErrorKind::Refusal => {
            let (body, details) = refusal_text(diagnostic);
            return (
                Summary {
                    title: format!("{name} refused this request"),
                    body: body.to_owned(),
                    color: colors.ansi.0[5],
                    icon: AssetId::TABLER_SHIELD_LOCK,
                },
                details,
            );
        }
        ErrorKind::UsageLimit { resets_at } => {
            let body = resets_at
                .and_then(editor_ui::local_time::date_and_time)
                .map_or_else(
                    || "You can continue when your usage limit resets.".to_owned(),
                    |time| format!("The provider scheduled a reset for {time}."),
                );
            return (
                Summary {
                    title: "Usage limit reached".to_owned(),
                    body,
                    color: colors.amber.text,
                    icon: AssetId::TABLER_ALERT_TRIANGLE,
                },
                diagnostic,
            );
        }
        ErrorKind::MaxTurns => (
            format!("{name} reached the turn limit"),
            "You can continue where you left off with a follow-up message.",
            colors.amber.text,
        ),
        ErrorKind::DiskFull => (
            "The run stopped because disk space was low".to_owned(),
            "You can continue once there’s more space available.",
            colors.red.text,
        ),
        ErrorKind::Execution => (
            "The agent couldn’t finish this step".to_owned(),
            "Some changes may already be in place.",
            colors.red.text,
        ),
    };
    (
        Summary {
            title,
            body: body.to_owned(),
            color,
            icon: AssetId::TABLER_ALERT_TRIANGLE,
        },
        diagnostic,
    )
}

fn glow(color: Oklch) -> Element {
    let color = hex(color);
    Canvas::new()
        .style(Style::new().absolute_at(Some(0.0), Some(0.0), Some(0.0), Some(0.0)))
        .scroll_stable()
        .on_paint(move |bounds| {
            let (w, h) = (bounds.w, bounds.h);
            if w <= 2.0 || h <= 2.0 {
                return Vec::new();
            }
            let source = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}">
<defs>
<radialGradient id="highlight" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="translate({middle} 0) scale({focus} 2.4)">
<stop stop-color="{color}" stop-opacity=".68"/><stop offset=".45" stop-color="{color}" stop-opacity=".24"/><stop offset="1" stop-color="{color}" stop-opacity="0"/>
</radialGradient>
<radialGradient id="halo" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="translate({middle} 0) scale({spread} 30)">
<stop stop-color="{color}" stop-opacity=".26"/><stop offset=".28" stop-color="{color}" stop-opacity=".11"/><stop offset=".65" stop-color="{color}" stop-opacity=".03"/><stop offset="1" stop-color="{color}" stop-opacity="0"/>
</radialGradient>
</defs>
<rect width="{w}" height="{h}" fill="url(#halo)"/>
<rect width="{w}" height="{h}" fill="url(#highlight)"/>
</svg>"#,
                middle = w * 0.5,
                focus = (w * 0.26).min(156.0),
                spread = (w * 0.43).min(260.0),
            );
            vec![DisplayItem::SvgMask {
                bounds,
                source: source.into(),
                tint: None,
                opacity: 1.0,
            }]
        })
        .build()
        .exclude_from_hit_testing()
}

pub(in crate::conversation::view) fn decision_card(
    theme: &ArtisanTheme,
    content: Element,
) -> Element {
    card(theme, theme.colors.amber.text, content)
}

pub(in crate::conversation::view) fn approval_card(
    theme: &ArtisanTheme,
    content: Element,
) -> Element {
    card(
        theme,
        theme.colors.action_top,
        Container::column().padded(Space::S8).child(content).build(),
    )
    .style(
        Style::new()
            .width(Length::Pct(100.0))
            .min_width(Length::Pct(0.0)),
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "the compact notice lifts its rimmed frame with the card surface's own shadow token"
)]
pub fn compact_notice(theme: &ArtisanTheme, content: Element) -> Element {
    rimmed(theme, theme.colors.amber.text, Space::S8, content).style(
        Style::new()
            .max_width(Length::Pct(100.0))
            .shadows(Surface::Card.shadows(theme)),
    )
}

fn card(theme: &ArtisanTheme, color: Oklch, content: Element) -> Element {
    rimmed(theme, color, Space::S16, content)
}

fn rimmed(theme: &ArtisanTheme, color: Oklch, padding: Space, content: Element) -> Element {
    let radius = Surface::Card.radius_px();
    Container::column()
        .radius(radius)
        .padded(padding)
        .style(frame(theme))
        .child(content)
        .child(Outline::of(theme).layer(radius))
        .child(glow(color))
        .build()
}

impl RowFactory {
    pub(super) fn failure_card(
        &self,
        item: &Item,
        engine: Option<EngineId>,
        state: Recovery,
        expanded: bool,
    ) -> Element {
        let id = &item.id;
        let ItemKind::Error {
            kind,
            message,
            retryable,
        } = &item.kind
        else {
            unreachable!("invariant: failure row {id} belongs to an error")
        };
        let theme = &self.theme;
        let (summary, diagnostic) = summary(theme, engine, *kind, *retryable, diagnostic(message));
        let presentation = match state {
            Recovery::Failed => Presentation::Card(summary),
            Recovery::Retrying => {
                Presentation::Inline(AssetId::TABLER_REFRESH, "Retrying the request".into())
            }
            Recovery::Recovered => {
                Presentation::Inline(AssetId::TABLER_CHECK, "Request completed on retry".into())
            }
            Recovery::Retried => {
                Presentation::Inline(AssetId::TABLER_REFRESH, "Request retried".into())
            }
        };
        self.status_card(id, presentation, diagnostic, expanded)
    }

    pub(super) fn compaction_warning(&self) -> Element {
        let color = self.theme.colors.amber.text;
        let summary = Summary {
            title: "The conversation couldn’t be summarized".into(),
            body: "There may be less room for new messages in this conversation.".into(),
            color,
            icon: AssetId::TABLER_ALERT_TRIANGLE,
        };
        card(
            &self.theme,
            color,
            self.failure_summary(summary, None, None),
        )
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    pub(super) fn system_card(
        &self,
        item: &Item,
        notice: &SystemNotice,
        width: f32,
        expanded: bool,
    ) -> Element {
        let ItemKind::Notice { text, .. } = &item.kind else {
            unreachable!("invariant: system notice {} belongs to a notice", item.id)
        };
        let details = diagnostic(text);
        let (title, body, details) = match notice {
            SystemNotice::SwitchedModel(model) => {
                let title = if model.is_empty() {
                    "Model switched".to_owned()
                } else {
                    format!("Switched to {model}")
                };
                return self.status_card(
                    &item.id,
                    Presentation::Inline(AssetId::TABLER_ARROW_RIGHT, title),
                    details,
                    expanded,
                );
            }
            SystemNotice::Goal(event) => {
                let icon = if *event == GoalEvent::Complete {
                    AssetId::TABLER_CHECK
                } else {
                    AssetId::TABLER_TARGET_ARROW
                };
                return self.status_card(
                    &item.id,
                    Presentation::Inline(icon, event.label().into()),
                    details,
                    expanded,
                );
            }
            SystemNotice::DiskLow(free) => (
                "Disk space is running low",
                format!("{free} left. Artisan Editor asked the agent to free up space."),
                details,
            ),
            SystemNotice::ImageUnavailable => {
                use editor_ui::media_frame::MediaFrame;
                return MediaFrame::transcript_image(
                    self.theme,
                    16.0 / 9.0,
                    width,
                    MediaFrame::unavailable(&self.theme, None),
                )
                .surface(editor_core::host::ImageSurface::Opaque)
                .build();
            }
            SystemNotice::UnsupportedInput => (
                "Artisan Editor couldn’t display an input request",
                "The request was declined automatically.".to_owned(),
                details,
            ),
            SystemNotice::ProviderWarning => {
                let (body, details) = match details {
                    Diagnostic::Inline(message)
                        if message.len() <= 180 && !message.contains(['\n', '{', '}', '\\']) =>
                    {
                        (message.trim().to_owned(), Diagnostic::Empty)
                    }
                    Diagnostic::Inline(_)
                    | Diagnostic::Paged
                    | Diagnostic::Redacted
                    | Diagnostic::Empty => (
                        "The provider reported a problem with this request.".to_owned(),
                        details,
                    ),
                };
                ("Provider warning", body, details)
            }
        };
        let summary = Summary {
            title: title.to_owned(),
            body,
            color: self.theme.colors.amber.text,
            icon: AssetId::TABLER_ALERT_TRIANGLE,
        };
        self.status_card(&item.id, Presentation::Card(summary), details, expanded)
    }

    fn status_card(
        &self,
        id: &ItemId,
        presentation: Presentation,
        diagnostic: Diagnostic<'_>,
        expanded: bool,
    ) -> Element {
        let theme = &self.theme;
        let (chevron, label) = if expanded {
            (AssetId::TABLER_CHEVRON_UP, "Hide details")
        } else {
            (AssetId::TABLER_CHEVRON_DOWN, "Show details")
        };
        let dispatch = Rc::clone(&self.dispatch);
        let target = id.clone();
        let details_button = (diagnostic != Diagnostic::Empty).then(|| {
            IconButton::new(
                format!("failure-details-{id}"),
                *theme,
                chevron,
                label,
                IconButtonSize::Sm,
                Finish::Plain,
            )
            .muted()
            .on_activate(move |_| {
                dispatch(Action::ToggleItem {
                    id: target.clone(),
                    expanded: !expanded,
                });
            })
            .build()
            .aria_expanded(expanded)
        });
        let details = expanded.then(|| self.failure_details(diagnostic)).flatten();
        match presentation {
            Presentation::Card(summary) => card(
                theme,
                summary.color,
                self.failure_summary(summary, details_button, details),
            ),
            Presentation::Inline(icon, label) => Container::column()
                .spaced(Space::S8)
                .child(self.event_label(icon, label, details_button))
                .children(details)
                .build(),
        }
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    fn event_label(&self, glyph: AssetId, words: String, button: Option<Element>) -> Element {
        let theme = &self.theme;
        Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::CENTER))
            .child(IconSize::Md.glyph(glyph, theme.colors.text_muted.to_reference_paint()))
            .child(
                TextRole::Label
                    .text(theme, words)
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .wrap(true)
                    .build(),
            )
            .children(button)
            .build()
    }

    fn failure_summary(
        &self,
        summary: Summary,
        details_button: Option<Element>,
        details: Option<Element>,
    ) -> Element {
        let theme = &self.theme;
        let icon = IconSize::Md.glyph(summary.icon, summary.color.to_reference_paint());
        let heading = TextRole::LabelStrong
            .text(theme, summary.title)
            .hsl_color(theme.colors.text.to_reference_text_color())
            .wrap(true)
            .build();
        let description = TextRole::Label
            .text(theme, summary.body)
            .hsl_color(theme.colors.text_muted.to_reference_text_color())
            .wrap(true)
            .build();
        let lines = Container::column()
            .spaced(Space::S4)
            .style(
                Style::new()
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .min_width(Length::Pct(0.0)),
            )
            .child(heading)
            .child(description)
            .children(details);
        Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::START))
            .child(icon)
            .child(lines.build())
            .children(details_button)
            .build()
    }

    fn failure_details(&self, diagnostic: Diagnostic<'_>) -> Option<Element> {
        let theme = &self.theme;
        let visible = match diagnostic {
            Diagnostic::Empty | Diagnostic::Paged => return None,
            Diagnostic::Inline(text) => text,
            Diagnostic::Redacted => "Details hidden because they may contain credentials.",
        };
        Some(super::super::wrapped(
            TextRole::Label
                .text(theme, visible.to_owned())
                .hsl_color(theme.colors.text.to_reference_text_color())
                .selectable(true),
        ))
    }
}
