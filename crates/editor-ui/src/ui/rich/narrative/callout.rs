use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use aqua_text::StyledSpan;
use aqua_ui::element::{Element, ui};
use aqua_ui::style::{Length, Style};
use editor_assets::AssetId;

use crate::ui::kit::control::focus_ring;
use crate::ui::kit::{Space, Spaced, TextRole};
use crate::ui::theme::{ArtisanTheme, Oklch};

const STRIPE: f32 = 2.0;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Note,
    Tip,
    Warning,
    Risk,
    Decision,
    Assumption,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Callout {
    #[serde(default)]
    kind: Kind,
    #[serde(default)]
    title: Option<String>,
    body: String,
    #[serde(default)]
    collapsed: bool,
}
impl Callout {
    pub(crate) fn resident_bytes(&self) -> usize {
        size_of::<Self>()
            + crate::ui::rich::kit::retained_optional(self.title.as_ref())
            + self.body.capacity()
    }
}

#[derive(Clone, Default)]
pub(crate) struct CalloutState(Rc<RefCell<HashMap<String, bool>>>);

impl CalloutState {
    pub(crate) fn remove(&self, id: &str) {
        self.0.borrow_mut().remove(id);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CalloutNotes<'a> {
    pub(crate) subtitle: Option<&'a str>,
    pub(crate) caption: Option<&'a str>,
}

pub type GlyphFactory = Rc<dyn Fn(AssetId, f32, aqua::style::Hsla) -> Element>;

impl Kind {
    fn presentation(self, theme: &ArtisanTheme) -> (&'static str, Oklch) {
        let colors = &theme.colors;
        match self {
            Self::Note => ("Note", colors.banner_info.text),
            Self::Tip => ("Tip", colors.banner_success.text),
            Self::Warning => ("Warning", colors.banner_warning.text),
            Self::Risk => ("Risk", colors.banner_error.text),
            Self::Decision => ("Decision", colors.link),
            Self::Assumption => ("Assumption", colors.text_muted),
        }
    }
}

pub(crate) fn text(theme: &ArtisanTheme, value: &str, role: TextRole, color: Oklch) -> Element {
    text_with_wrap(theme, value, role, color, true)
}

pub(crate) fn text_with_wrap(
    theme: &ArtisanTheme,
    value: &str,
    role: TextRole,
    color: Oklch,
    wrap: bool,
) -> Element {
    let style = role.style(theme);
    let paint = color.to_reference_text_color();
    ui::Text::new(value.to_owned())
        .text_style(style.clone())
        .hsl_color(paint)
        .spans(vec![StyledSpan::new(value, style).hsl_color([
            paint.hue_degrees,
            paint.saturation,
            paint.lightness,
            paint.alpha,
        ])])
        .wrap(wrap)
        .build()
}

impl Callout {
    pub(crate) fn view(
        &self,
        id: String,
        theme: &ArtisanTheme,
        notes: CalloutNotes<'_>,
        states: CalloutState,
        invalidate: Rc<dyn Fn()>,
    ) -> Element {
        let open = *states
            .0
            .borrow_mut()
            .entry(id.clone())
            .or_insert(!self.collapsed);
        let (label, color) = self.kind.presentation(theme);
        let title = self
            .title
            .as_deref()
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(label);
        let header = text(theme, title, TextRole::Title, theme.colors.text);
        let header = if self.collapsed {
            let name = if title == label {
                label.to_owned()
            } else {
                format!("{label}: {title}")
            };
            let state = states;
            let key = id.clone();
            ui::Button::builder()
                .layout("row")
                .style(
                    Style::new()
                        .width(Length::Pct(100.0))
                        .align(aqua_ui::AlignItems::CENTER),
                )
                .on_activate(move || {
                    if let Some(open) = state.0.borrow_mut().get_mut(&key) {
                        *open = !*open;
                    }
                    invalidate();
                })
                .child(header)
                .build()
                .role(aqua_core::Role::Button)
                .aria_label(name)
                .aria_expanded(open)
                .cursor(aqua_core::CursorIcon::Pointer)
                .focus_visible_style(focus_ring(theme))
                .with_key(format!("{id}-header"))
        } else {
            header
        };
        let mut content = ui::Container::column().spaced(Space::S4).child(header);
        if let Some(subtitle) = notes.subtitle {
            content = content.child(text(
                theme,
                subtitle,
                TextRole::Label,
                theme.colors.text_muted,
            ));
        }
        if open {
            let mut paragraphs = ui::Container::column().spaced(Space::S8);
            for paragraph in self
                .body
                .split("\n\n")
                .map(str::trim)
                .filter(|paragraph| !paragraph.is_empty())
            {
                paragraphs =
                    paragraphs.child(text(theme, paragraph, TextRole::Label, theme.colors.text));
            }
            content = content.child(paragraphs.build());
            if let Some(caption) = notes.caption {
                content = content.child(text(
                    theme,
                    caption,
                    TextRole::Caption,
                    theme.colors.text_muted,
                ));
            }
        }
        let stripe = ui::Container::new()
            .width(STRIPE)
            .radius(STRIPE / 2.0)
            .style(
                Style::new()
                    .absolute_at(Some(0.0), Some(0.0), None, Some(0.0))
                    .background_paint(aqua_core::BackgroundPaint::Solid(
                        color.to_reference_paint(),
                    )),
            )
            .build()
            .exclude_from_hit_testing();
        ui::Container::column()
            .width(Length::Pct(100.0))
            .style(Style::new().padding_insets(aqua_core::Insets {
                left: Space::S16.px(),
                right: 0.0,
                top: Space::S4.px(),
                bottom: Space::S4.px(),
            }))
            .child(crate::ui::chrome::card::Glow::Left.build(color))
            .child(stripe)
            .child(content.build())
            .build()
            .with_key(id)
    }
}

#[cfg(test)]
#[path = "../../../../tests/ui/rich/narrative/callout.rs"]
mod tests;
