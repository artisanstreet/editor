use super::RowFactory;
use crate::conversation::adapter::Action;
use crate::conversation::fold::{Diagnostic, Recovery, diagnostic};
use crate::conversation::view::source_actions::CopySource;
use aqua_core::LiveRegion;
use aqua_ui::AlignItems;
use aqua_ui::element::{Container, Element};
use aqua_ui::style::{Length, Style};
use artisan_api::{ErrorKind, Item, ItemId, ItemKind};
use editor_assets::AssetId;
use editor_ui::kit::surface::tint;
use editor_ui::kit::{
    Button, ButtonSize, ButtonTone, IconSize, Label, Space, Spaced, Surface, TextRole, Tone,
};
use std::rc::Rc;

impl RowFactory {
    pub(super) fn failure_card(
        &self,
        item: &Item,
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
        let diagnostic = diagnostic(message);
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
                let (body, tone) =
                    self.failure_summary(id, *kind, *retryable, width, details_button);
                (body, Some(Surface::Callout(tone)))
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
            Some(surface) => surface.build(theme, vec![content]),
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
        retryable: bool,
        width: Option<f32>,
        details_button: Option<Element>,
    ) -> (Element, Tone) {
        let theme = &self.theme;
        let (title, explanation, tone) = match kind {
            ErrorKind::Api if retryable => (
                "The provider couldn’t finish this request",
                "Try again in a moment or choose another model.",
                Tone::Danger,
            ),
            ErrorKind::Api => (
                "The provider returned an error",
                "Check the details before sending another request.",
                Tone::Danger,
            ),
            ErrorKind::Refusal => (
                "The model declined this request",
                "Review the reason and rephrase your request.",
                Tone::Warning,
            ),
            ErrorKind::MaxTurns => (
                "The agent reached its turn limit",
                "Send a follow-up to continue from here.",
                Tone::Warning,
            ),
            ErrorKind::Execution => (
                "The agent ran into a problem",
                "Check the details and any changes the agent made before continuing.",
                Tone::Danger,
            ),
        };
        let icon = IconSize::Md.glyph(
            AssetId::TABLER_ALERT_TRIANGLE,
            tint(theme, tone).to_reference_paint(),
        );
        let heading = TextRole::LabelStrong
            .text(theme, title.to_owned())
            .hsl_color(theme.colors.text.to_reference_text_color())
            .wrap(true)
            .build();
        let description = TextRole::Label
            .text(theme, explanation.to_owned())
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
        let body = Container::row()
            .spaced(Space::S8)
            .style(Style::new().align(AlignItems::START))
            .child(icon)
            .child(lines.build())
            .build();
        (body, tone)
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
