#![expect(
    clippy::disallowed_methods,
    reason = "the option rows and their menus share the model picker's raw Aqua rows, which no kit surface provides"
)]

use super::model_menu::{
    PickerPalette, ROW_RADIUS, SHELL_PADDING, SHELL_RADIUS, floating_card, picker_text, to_hsla,
};
use super::{ComposerAction, Dispatch, MENU_VIEWPORT_MARGIN};
use crate::composer::{
    model_hover::ModelTarget,
    picker::{Axis, AxisOption, PickerState},
};
use aqua_core::{CursorIcon, Insets, Role};
use aqua_text::overflow::OverflowMode;
use aqua_ui::{
    AlignItems,
    element::{Container, Element, Scroll},
    style::{Length, Style},
};
use editor_assets::AssetId;
use editor_ui::{
    kit::{Divider, Hover, IconSize, bare_button, live},
    theme::ArtisanTheme,
};
use std::rc::Rc;

pub(super) const OPTIONS_WIDTH: f32 = 216.0;
pub(super) const OPTIONS_GAP: f32 = 1.0;
pub(super) const OPTIONS_PAGE: &str = "composer-model-options-page";

const PADDING: f32 = SHELL_PADDING;
const CHOICES_WIDTH: f32 = 160.0;
const ROW_HEIGHT: f32 = 32.0;
const ROW_PADDING: f32 = 8.0;
const ROW_GAP: f32 = 6.0;
const TEXT: f32 = 14.0;
const TEXT_LINE: f32 = 20.0;
const NOTE: f32 = 11.5;
const NOTE_LINE: f32 = 15.0;

pub(super) const TUNING_AXES: [Axis; 7] = [
    Axis::Thinking,
    Axis::Context,
    Axis::Speed,
    Axis::Permission,
    Axis::Variant,
    Axis::Activation,
    Axis::Compaction,
];

fn axis_label(axis: Axis) -> &'static str {
    if axis == Axis::Context {
        "Context"
    } else {
        axis.title()
    }
}

pub(super) struct Tuning {
    pub(super) axis: Axis,
    pub(super) options: Vec<AxisOption>,
}

impl Tuning {
    pub(super) fn row_key(axis: Axis) -> String {
        format!("composer-tuning-{axis:?}")
    }

    fn choice_key(axis: Axis, index: usize) -> String {
        format!("composer-tuning-{axis:?}-{index}")
    }

    pub(super) fn current_choice_key(&self) -> String {
        let current = self
            .options
            .iter()
            .position(|option| option.selected)
            .unwrap_or(0);
        Self::choice_key(self.axis, current)
    }

    pub(super) fn choosable(&self) -> bool {
        self.options.len() > 1 || self.options.iter().any(|option| !option.selected)
    }

    fn value(&self) -> &str {
        self.options
            .iter()
            .find(|option| option.selected)
            .map_or("Default", |option| option.label.as_str())
    }
}

pub(super) fn tunings(
    picker: &PickerState,
    config: &artisan_api::EngineConfig,
    model: &artisan_api::Model,
) -> Vec<Tuning> {
    TUNING_AXES
        .into_iter()
        .map(|axis| Tuning {
            axis,
            options: picker.axis_options(axis, config, Some(model)),
        })
        .filter(|tuning| !tuning.options.is_empty())
        .collect()
}

fn row_style() -> Style {
    Style::new()
        .width(Length::Pct(100.0))
        .height(Length::Px(ROW_HEIGHT))
        .flex_shrink(0.0)
        .padding_insets(Insets {
            top: 0.0,
            right: ROW_PADDING,
            bottom: 0.0,
            left: ROW_PADDING,
        })
        .column_gap(ROW_GAP)
        .radius(Length::Px(ROW_RADIUS))
        .align(AlignItems::CENTER)
}

fn fading_text(
    theme: &ArtisanTheme,
    words: impl Into<String>,
    color: aqua_core::Oklch,
) -> aqua_ui::element::Text {
    picker_text(theme, words, TEXT, TEXT_LINE, false, color)
        .wrap(false)
        .overflow(OverflowMode::EndEllipsis)
}

fn selector(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    tuning: &Tuning,
    open: bool,
    dispatch: &Dispatch,
) -> Element {
    let label = axis_label(tuning.axis);
    let name = fading_text(theme, label, palette.ink_dim)
        .style(Style::new().flex_grow(1.0).flex_shrink(0.0))
        .build();
    let value = |color| {
        fading_text(theme, tuning.value(), color)
            .style(Style::new().min_width(Length::Px(0.0)))
            .build()
    };
    let key = Tuning::row_key(tuning.axis);
    if !tuning.choosable() {
        return Container::row()
            .style(row_style())
            .child(name)
            .child(value(palette.ink_dim))
            .child(
                Container::new()
                    .width(IconSize::Sm.px())
                    .style(Style::new().flex_shrink(0.0))
                    .build(),
            )
            .build()
            .with_key(key)
            .aria_label(format!("{label}: {}", tuning.value()));
    }
    let dispatch = Rc::clone(dispatch);
    let axis = tuning.axis;
    live::track(
        bare_button()
            .style(row_style())
            .child(live::layer(Hover::Neutral, theme, ROW_RADIUS, open))
            .child(name)
            .child(value(palette.ink))
            .child(IconSize::Sm.glyph(AssetId::TABLER_CHEVRON_DOWN, to_hsla(palette.ink_faint)))
            .on_activate(move || dispatch(ComposerAction::SelectPane((!open).then_some(axis))))
            .build()
            .with_key(key)
            .role(Role::Button)
            .aria_label(format!("{label}: {}", tuning.value()))
            .aria_expanded(open)
            .cursor(CursorIcon::Pointer),
    )
}

fn change_notes(
    theme: &ArtisanTheme,
    palette: PickerPalette,
    picker: &PickerState,
    config: &artisan_api::EngineConfig,
    model: &artisan_api::Model,
) -> Vec<Element> {
    model
        .resolve_config(config, &picker.customizations)
        .changes
        .into_iter()
        .map(|change| {
            Container::new()
                .style(Style::new().flex_shrink(0.0).padding_insets(Insets {
                    top: PADDING,
                    right: ROW_PADDING,
                    bottom: PADDING,
                    left: ROW_PADDING,
                }))
                .child(
                    picker_text(
                        theme,
                        format!("{}: {}", change.axis.title(), change.reason),
                        NOTE,
                        NOTE_LINE,
                        false,
                        palette.ink_faint,
                    )
                    .wrap(true)
                    .build(),
                )
                .build()
        })
        .collect()
}

fn scrolling_card(
    theme: &ArtisanTheme,
    width: f32,
    viewport: aqua_core::Size,
    page: &'static str,
    rows: Vec<Element>,
) -> Element {
    let body = Container::column()
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .flex_shrink(0.0)
                .padding(Length::Px(PADDING)),
        )
        .children(rows)
        .build();
    let page = Scroll::new()
        .layout("column")
        .style(Style::new().max_height(Length::Px((viewport.h - MENU_VIEWPORT_MARGIN).max(1.0))))
        .child(body)
        .build()
        .with_key(page);
    floating_card(theme, width, SHELL_RADIUS, page)
        .debug_selector(editor_ui::menu_keys::POPOVER_MENU)
}

pub(super) fn model_options(
    theme: &ArtisanTheme,
    picker: &PickerState,
    config: &artisan_api::EngineConfig,
    model: &artisan_api::Model,
    tunings: &[Tuning],
    viewport: aqua_core::Size,
    dispatch: &Dispatch,
) -> Option<Element> {
    let palette = PickerPalette::of(theme);
    let mut rows: Vec<Element> = tunings
        .iter()
        .map(|tuning| {
            let open = picker.axis == Some(tuning.axis);
            selector(theme, palette, tuning, open, dispatch)
        })
        .collect();
    rows.extend(change_notes(theme, palette, picker, config, model));
    (!rows.is_empty()).then(|| {
        scrolling_card(theme, OPTIONS_WIDTH, viewport, OPTIONS_PAGE, rows)
            .with_key("composer-model-tuning")
            .aria_label(format!("Options for {}", model.name))
    })
}

pub(super) fn choices(
    theme: &ArtisanTheme,
    target: &ModelTarget,
    tuning: &Tuning,
    viewport: aqua_core::Size,
    dispatch: &Dispatch,
) -> Element {
    let palette = PickerPalette::of(theme);
    let axis = tuning.axis;
    let mut rows = Vec::with_capacity(tuning.options.len() + 1);
    for (index, option) in tuning.options.iter().enumerate() {
        if index > 0 && option.special && !tuning.options[index - 1].special {
            rows.push(
                Divider::Rule
                    .build(theme, PADDING)
                    .exclude_from_hit_testing(),
            );
        }
        let color = if option.selected {
            palette.ink
        } else {
            palette.ink_dim
        };
        let action = Rc::clone(dispatch);
        let chosen = target.clone();
        rows.push(live::track(
            bare_button()
                .style(row_style())
                .child(live::layer(Hover::Neutral, theme, ROW_RADIUS, false))
                .child(
                    fading_text(theme, option.label.clone(), color)
                        .style(Style::new().flex_grow(1.0).min_width(Length::Px(0.0)))
                        .build(),
                )
                .children(
                    option
                        .selected
                        .then(|| IconSize::Sm.glyph(AssetId::TABLER_CHECK, to_hsla(palette.ink))),
                )
                .on_activate(move || {
                    action(ComposerAction::ChooseAxis {
                        target: chosen.clone(),
                        axis,
                        index,
                    });
                })
                .build()
                .with_key(Tuning::choice_key(axis, index))
                .role(Role::RadioButton)
                .aria_label(option.label.clone())
                .aria_checked(option.selected)
                .aria_selected(option.selected)
                .cursor(CursorIcon::Pointer),
        ));
    }
    scrolling_card(theme, CHOICES_WIDTH, viewport, "composer-tuning-page", rows)
        .with_key("composer-tuning-choices")
        .role(Role::RadioGroup)
        .aria_label(axis_label(axis))
}
