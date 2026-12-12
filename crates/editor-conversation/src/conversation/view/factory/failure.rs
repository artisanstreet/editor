use super::RowFactory;
use crate::conversation::adapter::Action;
use crate::conversation::fold::{Diagnostic, Recovery, diagnostic};
use crate::conversation::view::source_actions::CopySource;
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
    Button, ButtonSize, ButtonTone, IconSize, Label, Space, Spaced, Surface, TextRole,
};
use editor_ui::theme::{ArtisanTheme, Oklch};
use std::rc::Rc;

struct Summary<'a> {
    title: String,
    body: &'a str,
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
) -> (Summary<'a>, Diagnostic<'a>) {
    let colors = &theme.colors;
    let name = match engine {
        Some(EngineId::Claude) => "Claude",
        Some(engine) => engine.display_name(),
        None => "The model",
    };
    let (title, body, color) = match kind {
        ErrorKind::Api if retryable => (
            format!("{name} couldn’t finish this request"),
            "You can try again in a moment or choose another model.",
            colors.red.text,
        ),
        ErrorKind::Api => (
            format!("{name} couldn’t process this request"),
            "Check the error details before you try again.",
            colors.red.text,
        ),
        ErrorKind::Refusal => {
            let (body, details) = refusal_text(diagnostic);
            return (
                Summary {
                    title: format!("{name} refused this request"),
                    body,
                    color: colors.ansi.0[5],
                    icon: AssetId::TABLER_SHIELD_LOCK,
                },
                details,
            );
        }
        ErrorKind::MaxTurns => (
            format!("{name} reached the turn limit"),
            "Send a follow-up message to continue where you left off.",
            colors.amber.text,
        ),
        ErrorKind::Execution => (
            "The agent couldn’t finish this step".to_owned(),
            "Some changes may already be in place. Review them before you try again.",
            colors.red.text,
        ),
    };
    (
        Summary {
            title,
            body,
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
        width: Option<f32>,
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
        let (chevron, label) = if expanded {
            (AssetId::TABLER_CHEVRON_UP, "Hide details")
        } else {
            (AssetId::TABLER_CHEVRON_DOWN, "Details")
        };
        let dispatch = Rc::clone(&self.dispatch);
        let target = id.clone();
        let details_button = (diagnostic != Diagnostic::Empty).then(|| {
            Button::new(
                format!("failure-details-{id}"),
                *theme,
                ButtonTone::Quiet,
                ButtonSize::Sm,
                Label::IconText(chevron, label.into()),
            )
            .on_activate(move |_| {
                dispatch(Action::ToggleItem {
                    id: target.clone(),
                    expanded: !expanded,
                });
            })
            .build()
        });
        let (body, surface) = match state {
            Recovery::Failed => {
                let color = summary.color;
                let body = self.failure_summary(id, *kind, summary, width, details_button);
                (body, Some(color))
            }
            Recovery::Retrying => (
                self.retry_label(AssetId::TABLER_REFRESH, "Retrying request", details_button),
                None,
            ),
            Recovery::Recovered => (
                self.retry_label(
                    AssetId::TABLER_CHECK,
                    "Request completed on retry",
                    details_button,
                ),
                None,
            ),
            Recovery::Retried => (
                self.retry_label(AssetId::TABLER_REFRESH, "Request retried", details_button),
                None,
            ),
        };
        let mut content = Container::column().spaced(Space::S8).child(body);
        if expanded && let Some(details) = self.failure_details(id, diagnostic) {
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

    fn failure_summary(
        &self,
        id: &ItemId,
        kind: ErrorKind,
        summary: Summary<'_>,
        width: Option<f32>,
        details_button: Option<Element>,
    ) -> Element {
        let theme = &self.theme;
        let icon = IconSize::Md.glyph(summary.icon, summary.color.to_reference_paint());
        let heading = TextRole::LabelStrong
            .text(theme, summary.title)
            .hsl_color(theme.colors.text.to_reference_text_color())
            .wrap(true)
            .build();
        let description = TextRole::Label
            .text(theme, summary.body.to_owned())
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
        let mut controls = if width.is_some_and(|width| width < 370.0) {
            Container::column()
        } else {
            Container::row()
        }
        .spaced(Space::S4)
        .style(Style::new().align(AlignItems::START));
        if kind == ErrorKind::Api
            && let Some(choose) = self.choose_model.as_ref().map(Rc::clone)
        {
            let active = Rc::clone(&self.active);
            controls = controls.child(
                Button::text(
                    format!("choose-model-{id}"),
                    *theme,
                    ButtonTone::Neutral,
                    "Choose model",
                )
                .size(ButtonSize::Sm)
                .on_activate(move |_| {
                    if active.get() {
                        choose();
                    }
                })
                .build(),
            );
        }
        let lines = lines.child(controls.children(details_button).build());
        Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::START))
            .child(icon)
            .child(lines.build())
            .build()
    }

    fn failure_details(&self, id: &ItemId, diagnostic: Diagnostic<'_>) -> Option<Element> {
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
        let mut details = Container::column()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::START))
            .child(literal);
        if matches!(diagnostic, Diagnostic::Inline(_))
            && let Some(copy) = self.copy.as_ref().map(Rc::clone)
        {
            let source = CopySource::Text(visible.into());
            details = details.child(
                Button::new(
                    format!("copy-error-{id}"),
                    *theme,
                    ButtonTone::Quiet,
                    ButtonSize::Sm,
                    Label::IconText(AssetId::TABLER_COPY, "Copy error".into()),
                )
                .on_activate(move |_| copy(source.clone()))
                .build(),
            );
        }
        Some(Surface::Inset.build(theme, vec![details.build()]))
    }
}
