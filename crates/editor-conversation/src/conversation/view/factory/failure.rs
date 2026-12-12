use super::RowFactory;
use crate::conversation::adapter::Action;
use crate::conversation::fold::{Diagnostic, Recovery, SystemNotice, diagnostic};
use aqua_core::{BackgroundPaint, DisplayItem, LiveRegion};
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

fn card(theme: &ArtisanTheme, color: Oklch, content: Element) -> Element {
    let radius = Surface::Card.radius_px();
    Container::column()
        .radius(radius)
        .padded(Space::S16)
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
        self.status_card(id, summary, diagnostic, Some(state), expanded)
    }

    pub(super) fn system_card(
        &self,
        item: &Item,
        notice: &SystemNotice,
        expanded: bool,
    ) -> Element {
        let ItemKind::Notice { text, .. } = &item.kind else {
            unreachable!("invariant: system notice {} belongs to a notice", item.id)
        };
        let details = diagnostic(text);
        let (title, body, details) = match notice {
            SystemNotice::DiskLow(free) => (
                "Disk space is running low",
                format!(
                    "{free} remains on this disk. Artisan Editor asked the agent to free up space."
                ),
                details,
            ),
            SystemNotice::ImageUnavailable => (
                "Image unavailable",
                "Artisan Editor couldn’t open the image the model generated.".to_owned(),
                details,
            ),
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
        self.status_card(&item.id, summary, details, None, expanded)
    }

    fn status_card(
        &self,
        id: &ItemId,
        summary: Summary,
        diagnostic: Diagnostic<'_>,
        recovery: Option<Recovery>,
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
        let (body, surface) = match recovery {
            None | Some(Recovery::Failed) => {
                let color = summary.color;
                let body = self.failure_summary(summary, details_button);
                (body, Some(color))
            }
            Some(Recovery::Retrying) => (
                self.retry_label(AssetId::TABLER_REFRESH, "Retrying request", details_button),
                None,
            ),
            Some(Recovery::Recovered) => (
                self.retry_label(
                    AssetId::TABLER_CHECK,
                    "Request completed on retry",
                    details_button,
                ),
                None,
            ),
            Some(Recovery::Retried) => (
                self.retry_label(AssetId::TABLER_REFRESH, "Request retried", details_button),
                None,
            ),
        };
        let mut content = Container::column().spaced(Space::S8).child(body);
        if expanded && let Some(details) = self.failure_details(diagnostic) {
            content = content.child(details);
        }
        let content = content.build();
        match surface {
            Some(color) => card(theme, color, content),
            None => content,
        }
        .style(Style::new().width(Length::Pct(100.0)))
        .aria_live(LiveRegion::Polite)
    }

    fn retry_label(&self, glyph: AssetId, words: &str, button: Option<Element>) -> Element {
        let theme = &self.theme;
        Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::CENTER))
            .child(IconSize::Md.glyph(glyph, theme.colors.text_muted.to_reference_paint()))
            .child(
                TextRole::Label
                    .text(theme, words.to_owned())
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .wrap(true)
                    .build(),
            )
            .children(button)
            .build()
    }

    fn failure_summary(&self, summary: Summary, details_button: Option<Element>) -> Element {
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
            .child(description);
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
        let literal = super::super::wrapped(
            TextRole::Code
                .text(theme, visible.to_owned())
                .hsl_color(theme.colors.text.to_reference_text_color())
                .selectable(true),
        );
        let inset = Surface::Inset.build(theme, vec![literal]);
        Some(if theme.colors.mode.is_dark() {
            inset.style(Style::new().background_paint(BackgroundPaint::Solid(
                theme.colors.background.to_reference_paint(),
            )))
        } else {
            inset
        })
    }
}
