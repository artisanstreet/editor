use super::{Dispatch, ModelMenuFrame, model_menu, model_options, popups};
use crate::{
    model_hover::ModelTarget,
    model_list::ListLayout,
    picker::{self, Axis, Menu, PickerState},
};
use aqua_core::Size;
use aqua_ui::{element::Element, popup::PopupOptions};
use artisan_api::{EngineConfig, EngineId};
use editor_core::{Core, HostData};
use editor_ui::theme::ArtisanTheme;
use std::{cell::Cell, rc::Rc};

pub type Popup = (String, Element, PopupOptions);

pub fn row_at(
    app: &aqua::UiApp,
    host: &HostData,
    position: aqua_core::Point,
) -> Option<ModelTarget> {
    let hit = aqua_ui::events::hit_test(app.tree(), position);
    for engine in picker::offered_engines(host) {
        for model in engine.models.iter() {
            let target = ModelTarget {
                engine: engine.engine,
                id: model.id.clone(),
            };
            if let Some(node) = editor_ui::scroll_edge::keyed(app, &target.row_key())
                && (hit.is_some_and(|hit| editor_ui::menu_keys::within(app, hit, node))
                    || app
                        .tree()
                        .rect(node)
                        .is_some_and(|rect| rect.contains(position)))
            {
                return Some(target);
            }
        }
    }
    None
}

pub fn trigger(
    key: &'static str,
    theme: &ArtisanTheme,
    host: &HostData,
    current: Option<&EngineConfig>,
    dispatch: Dispatch,
) -> Element {
    let model = current.and_then(|config| picker::configured_model(host, config));
    super::selection_trigger(
        Some(key),
        theme,
        current,
        model,
        host.settings.model_customizations(),
        "Default model",
        Some(dispatch),
        true,
    )
}

#[derive(Debug)]
pub struct Selection {
    picker: PickerState,
    jump: Cell<Option<EngineId>>,
    opening: Cell<bool>,
    pub target: Option<ModelTarget>,
}

impl Selection {
    pub fn new(core: &Core, host: &HostData) -> Self {
        let mut picker = PickerState::for_target(core, &host.id);
        picker.menu = Some(Menu::Model);
        Self {
            picker,
            jump: Cell::new(None),
            opening: Cell::new(true),
            target: None,
        }
    }

    pub fn show(&mut self, target: Option<ModelTarget>) {
        if self.target != target {
            self.target = target;
            self.picker.axis = None;
        }
    }

    pub fn pane(&mut self, axis: Option<Axis>) {
        self.picker.axis = axis;
    }
    pub fn jump(&mut self, engine: EngineId) {
        self.jump.set(Some(engine));
        self.show(None);
    }
    pub fn toggle(&mut self, engine: EngineId, name: String, open: bool) {
        self.picker.toggle_group(engine, name, open);
        self.show(None);
    }
    pub fn config(
        &self,
        host: &HostData,
        current: Option<EngineConfig>,
        target: &ModelTarget,
        option: Option<(Axis, usize)>,
    ) -> Option<EngineConfig> {
        let config = self
            .picker
            .model_config(host, current, target.engine, &target.id)?;
        let Some((axis, index)) = option else {
            return Some(config);
        };
        let model = picker::configured_model(host, &config);
        self.picker
            .axis_options(axis, &config, model)
            .into_iter()
            .nth(index)
            .map(|option| option.apply)
    }
}

pub struct MenuView<'a> {
    pub theme: &'a ArtisanTheme,
    pub host: &'a HostData,
    pub current: Option<EngineConfig>,
    pub viewport: Size,
    pub dispatch: Dispatch,
}

impl MenuView<'_> {
    pub fn list(
        &self,
        selection: &Selection,
        kept: Option<f32>,
        alternate: Vec<ModelTarget>,
    ) -> Element {
        let mut picker = selection.picker.clone();
        picker.refresh(self.host, self.current.as_ref());
        let layout = ListLayout::new(self.theme, &picker.models);
        let height =
            model_menu::list_height(self.theme, self.viewport.h - super::MENU_VIEWPORT_MARGIN);
        let scroll = selection
            .jump
            .take()
            .and_then(|engine| layout.anchor(&picker.models, engine, height))
            .or_else(|| {
                if selection.opening.replace(false) {
                    None
                } else {
                    kept
                }
            })
            .or_else(|| {
                let config = self.current.as_ref()?;
                layout.centred(
                    &picker.models,
                    config.engine,
                    config.model.as_deref()?,
                    height,
                )
            })
            .unwrap_or(0.)
            .clamp(0., layout.max_scroll(height));
        model_menu(
            self.theme,
            self.host,
            &picker,
            self.current.as_ref(),
            self.viewport,
            &ModelMenuFrame {
                alternate,
                scroll,
                list_height: height,
                spied: layout.spied(&picker.models, scroll, height),
                opened: selection.target.clone(),
                passing: Rc::default(),
                reduced_motion: true,
            },
            (self.host.instance(), 0),
            &self.dispatch,
        )
    }

    pub fn beside(target: &ModelTarget, element: Element) -> Popup {
        (target.row_key(), element, popups::beside_row())
    }

    pub fn options(&self, selection: &Selection) -> Option<(Popup, Option<Popup>)> {
        let target = selection.target.as_ref()?;
        let config = selection.config(self.host, self.current.clone(), target, None)?;
        let model = picker::configured_model(self.host, &config)?;
        let picker = &selection.picker;
        let mut tunings = model_options::tunings(picker, &config, model);
        tunings.retain(|t| matches!(t.axis, Axis::Thinking | Axis::Variant));
        let options = model_options::model_options(
            self.theme,
            picker,
            &config,
            model,
            &tunings,
            self.viewport,
            &self.dispatch,
        )?;
        let choices = tunings
            .iter()
            .find(|t| Some(t.axis) == picker.axis)
            .map(|t| {
                (
                    model_options::Tuning::row_key(t.axis),
                    model_options::choices(self.theme, target, t, self.viewport, &self.dispatch),
                    popups::under_selector(),
                )
            });
        Some((Self::beside(target, options), choices))
    }
}
impl std::fmt::Debug for MenuView<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuView").finish_non_exhaustive()
    }
}
