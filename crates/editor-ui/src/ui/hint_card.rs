use crate::ui::kit::{Space, Surface, TextRole, Tooltip};
use crate::ui::picker_motion::{DROPDOWN_CLOSE, DROPDOWN_OPEN};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_text::StyledSpan;
use aqua_ui::element::{Container, Element, Text};
use aqua_ui::motion::{Easing, Motion, Presence};
use aqua_ui::style::{Length, Style};

const WIDTH: f32 = 280.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phrase {
    Muted(String),
    Strong(String),
}

#[must_use]
pub fn phrase_text(theme: &ArtisanTheme, role: TextRole, body: &[Phrase]) -> Element {
    let channels = |color: Oklch| {
        let color = color.to_reference_text_color();
        [
            color.hue_degrees,
            color.saturation,
            color.lightness,
            color.alpha,
        ]
    };
    let spans = body
        .iter()
        .map(|phrase| {
            let (words, color) = match phrase {
                Phrase::Muted(words) => (words, theme.colors.text_muted),
                Phrase::Strong(words) => (words, theme.colors.text),
            };
            StyledSpan::new(words, role.style(theme)).hsl_color(channels(color))
        })
        .collect::<Vec<_>>();
    let sentence = body
        .iter()
        .map(|phrase| match phrase {
            Phrase::Muted(words) | Phrase::Strong(words) => words.as_str(),
        })
        .collect::<String>();
    Text::new(sentence).spans(spans).wrap(true).build()
}

#[must_use]
pub fn hint_card(theme: &ArtisanTheme, title: &str, body: &[Phrase]) -> Element {
    let content = Container::column()
        .gap(Space::S4.px())
        .child(
            Text::new(title.to_owned())
                .text_style(TextRole::Title.style(theme))
                .hsl_color(theme.colors.text.to_reference_text_color())
                .build(),
        )
        .child(phrase_text(theme, TextRole::Caption, body))
        .build();
    card(theme, content)
}

pub(crate) fn card(theme: &ArtisanTheme, content: Element) -> Element {
    Surface::Tooltip(Tooltip::Card)
        .build(theme, vec![content])
        .style(Style::new().width(Length::Px(WIDTH)))
}

#[must_use]
pub(crate) fn presence() -> Presence {
    Presence::new()
        .enter(Motion::tween(
            DROPDOWN_OPEN.as_secs_f64(),
            Easing::SmoothOut,
        ))
        .exit(Motion::tween(
            DROPDOWN_CLOSE.as_secs_f64(),
            Easing::EaseInOut,
        ))
}
