use super::focus_ring;
use crate::ui::asset::source_asset_glyph;
use crate::ui::kit::bare_button;
use crate::ui::kit::hover::{Hover, live};
use crate::ui::kit::tokens::{IconSize, Radius, Space, TextRole};
use crate::ui::theme::{ArtisanTheme, Oklch};
use aqua_core::{CursorIcon, Insets, Role};
use aqua_text::{StyledSpan, overflow::OverflowMode};
use aqua_ui::AlignItems;
use aqua_ui::element::{Element, Key, Text};
use aqua_ui::style::{Length, Style};
use editor_assets::AssetId;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TriggerSize {
    Md,
    Sm,
    Compact,
}

impl TriggerSize {
    #[must_use]
    const fn height(self) -> f32 {
        match self {
            Self::Md => 32.0,
            Self::Sm | Self::Compact => 28.0,
        }
    }
}

#[derive(Debug)]
pub enum Lead {
    Glyph(AssetId),
    Avatar(Element),
}

pub struct Trigger {
    key: Key,
    theme: ArtisanTheme,
    size: TriggerSize,
    label: String,
    detail: Option<String>,
    lead: Option<Lead>,
    open: bool,
    on_activate: Option<Box<dyn Fn()>>,
}

impl std::fmt::Debug for Trigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trigger").finish_non_exhaustive()
    }
}

impl Trigger {
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the trigger stores this theme copy and paints from it when built"
    )]
    pub fn new(
        key: impl Into<Key>,
        theme: ArtisanTheme,
        size: TriggerSize,
        label: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            theme,
            size,
            label: label.into(),
            detail: None,
            lead: None,
            open: false,
            on_activate: None,
        }
    }

    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    #[must_use]
    pub fn lead(mut self, lead: Lead) -> Self {
        self.lead = Some(lead);
        self
    }

    #[must_use]
    pub const fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    #[must_use]
    pub fn on_activate(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_activate = Some(Box::new(handler));
        self
    }

    fn color_channels(color: Oklch) -> [f32; 4] {
        let color = color.to_reference_text_color();
        [
            color.hue_degrees,
            color.saturation,
            color.lightness,
            color.alpha,
        ]
    }

    fn words(theme: &ArtisanTheme, label: &str, detail: Option<&str>) -> Element {
        let primary = theme.colors.text;
        let style = TextRole::Label.style(theme);
        let box_style = Style::new()
            .min_width(Length::Px(0.0))
            .flex_shrink(1.0)
            .text_wrap(false);
        match detail {
            Some(detail) => {
                let spans = vec![
                    StyledSpan::new(label, style.clone()).hsl_color(Self::color_channels(primary)),
                    StyledSpan::new(format!(" {detail}"), style.clone())
                        .hsl_color(Self::color_channels(theme.colors.text_muted)),
                ];
                Text::new(format!("{label} {detail}"))
                    .text_style(style)
                    .spans(spans)
                    .overflow(OverflowMode::EndEllipsis)
                    .style(box_style)
                    .build()
            }
            None => Text::new(label.to_owned())
                .text_style(style)
                .overflow(OverflowMode::EndEllipsis)
                .style(box_style)
                .hsl_color(primary.to_reference_text_color())
                .build(),
        }
    }

    #[must_use]
    pub fn build(self) -> Element {
        self.render(false)
    }

    #[must_use]
    pub fn build_select(self) -> Element {
        self.render(true)
    }

    fn render(self, select: bool) -> Element {
        let theme = self.theme;
        let lead = match self.lead {
            Some(Lead::Glyph(icon)) => Some(source_asset_glyph(
                icon,
                IconSize::Md.px(),
                theme.colors.text.to_reference_paint(),
            )),
            Some(Lead::Avatar(avatar)) => Some(avatar),
            None => None,
        };
        let words = Self::words(&theme, &self.label, self.detail.as_deref());
        let mut button = if select {
            crate::ui::select::select_button(&theme, lead, words)
        } else {
            let pad = match self.size {
                TriggerSize::Compact => Space::S4,
                TriggerSize::Sm | TriggerSize::Md => Space::S8,
            }
            .px();
            let mut button = bare_button().gap(pad).style(
                Style::new()
                    .height(Length::Px(self.size.height()))
                    .min_width(Length::Px(0.0))
                    .align(AlignItems::CENTER)
                    .padding_insets(Insets {
                        left: pad,
                        right: pad,
                        top: 0.0,
                        bottom: 0.0,
                    })
                    .radius(Length::Px(Radius::Field.px())),
            );
            button = button.child(live::layer(
                Hover::Neutral,
                &theme,
                Radius::Field.px(),
                self.open,
            ));
            if let Some(lead) = lead {
                button = button.child(match self.size {
                    TriggerSize::Compact => lead.style(Style::new().flex_shrink(0.0)),
                    TriggerSize::Md | TriggerSize::Sm => lead,
                });
            }
            let labeled = button.child(words);
            match self.size {
                TriggerSize::Compact => labeled,
                TriggerSize::Sm | TriggerSize::Md => labeled.child(source_asset_glyph(
                    AssetId::TABLER_CHEVRON_DOWN,
                    IconSize::Sm.px(),
                    theme.colors.text_muted.to_reference_paint(),
                )),
            }
        };
        if let Some(handler) = self.on_activate {
            button = button.on_activate(handler);
        }
        let element = button
            .build()
            .with_key(self.key)
            .role(Role::ComboBox)
            .aria_label(self.label)
            .aria_expanded(self.open)
            .keyboard_activation()
            .disabled(false)
            .focusable(true);
        live::track(
            element
                .cursor(CursorIcon::Pointer)
                .focus_visible_style(focus_ring(&theme)),
        )
    }
}
