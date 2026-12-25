use super::{
    ComposerAction, ComposerOwner, PickerTooltipPresentation, PickerTooltipSurface, PopupKind,
    model_menu::SHELL_PADDING,
    model_options::{OPTIONS_GAP, Tuning},
};
use crate::composer::{
    model_hover::ModelTarget,
    picker::{Axis, Menu},
};
use aqua_ui::{
    element::Element,
    style::{Length, Style},
};
use editor_ui::{
    kit::{Surface, TextRole, Tooltip},
    theme::ArtisanTheme,
};
use std::rc::Rc;

const CHOICES_GAP: f32 = 2.0;

fn picker_tooltip_surface(
    theme: &ArtisanTheme,
    tooltip: &super::super::picker::TooltipContent,
    width: f32,
    fixed: bool,
) -> Element {
    use aqua_text::StyledSpan;
    let style = TextRole::Caption.style(theme);
    let mut spans = Vec::new();
    if let Some(advisory) = tooltip.advisory.as_ref().filter(|text| !text.is_empty()) {
        let color = if advisory == "Additional info:" {
            theme.colors.banner_info.text
        } else {
            theme.colors.destructive_text
        }
        .to_reference_text_color();
        spans.push(StyledSpan::new(advisory.clone(), style.clone()).hsl_color([
            color.hue_degrees,
            color.saturation,
            color.lightness,
            color.alpha,
        ]));
        if !tooltip.text.is_empty() {
            spans.push(StyledSpan::new(" ", style.clone()));
        }
    }
    if !tooltip.text.is_empty() {
        spans.push(StyledSpan::new(tooltip.text.clone(), style));
    }
    let mut layout = Style::new().max_width(Length::Px(width));
    if fixed {
        layout = layout.width(Length::Px(width));
    }
    Surface::Tooltip(Tooltip::Brief)
        .build(
            theme,
            vec![
                TextRole::Caption
                    .text(theme, "")
                    .hsl_color(theme.colors.text_muted.to_reference_text_color())
                    .spans(spans)
                    .wrap(true)
                    .build(),
            ],
        )
        .style(layout)
        .with_key("composer-picker-tooltip")
}

pub(super) struct OptionsPopup {
    target: ModelTarget,
    pub(super) popup: editor_ui::popover::AnimatedPickerHost,
}

pub(super) struct ChoicesPopup {
    axis: Axis,
    pub(super) popup: editor_ui::popover::AnimatedPickerHost,
}

pub(super) fn under_selector() -> aqua_ui::popup::PopupOptions {
    let mut options = aqua_ui::popup::PopupOptions::menu();
    options.focus = aqua_ui::popup::PopupFocus::Preserve;
    options.placement.align = aqua_ui::overlay::Align::End;
    options.placement.gap = CHOICES_GAP;
    options
}

fn chosen_choice(app: &aqua::UiApp, root: aqua_core::NodeId) -> Option<aqua_core::NodeId> {
    let choices: Vec<_> = aqua_ui::events::focusable_nodes(app.tree())
        .into_iter()
        .filter(|node| *node != root && editor_ui::menu_keys::within(app, *node, root))
        .collect();
    choices
        .iter()
        .copied()
        .find(|node| {
            app.tree()
                .get(*node)
                .is_some_and(|record| record.semantics.selected)
        })
        .or_else(|| choices.first().copied())
}

pub(super) fn beside_row() -> aqua_ui::popup::PopupOptions {
    use aqua_ui::overlay::{Align, Side};
    let mut options = aqua_ui::popup::PopupOptions::menu();
    options.focus = aqua_ui::popup::PopupFocus::Preserve;
    options.placement.preferred = Side::After;
    options.placement.align = Align::Start;
    options.placement.gap = SHELL_PADDING + OPTIONS_GAP;
    options
}

impl ComposerOwner {
    pub fn sync_model_options(
        &mut self,
        app: &mut aqua::UiApp,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        at: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        self.sync_options_card(app, theme, host, at)?;
        self.sync_choices(app, theme, host, at)
    }

    fn sync_choices(
        &mut self,
        app: &mut aqua::UiApp,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        at: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        use editor_ui::popover::AnimatedPickerHost;
        self.choices_popup
            .take_if(|choices| !choices.popup.is_open(app));
        let wanted = self
            .options_popup
            .as_ref()
            .filter(|options| !options.popup.is_closing())
            .and_then(|_| self.model_choices(theme, host, app.overlay_area().size()))
            .and_then(|(axis, menu)| {
                let row = editor_ui::scroll_edge::keyed(app, &Tuning::row_key(axis))?;
                Some((axis, menu, row))
            });
        let Some((axis, menu, row)) = wanted else {
            return match &mut self.choices_popup {
                Some(choices) if !choices.popup.is_closing() => choices.popup.begin_close(app, at),
                Some(_) | None => Ok(()),
            };
        };
        if let Some(choices) = &self.choices_popup
            && choices.axis == axis
            && !choices.popup.is_closing()
        {
            return choices.popup.refresh_content(app, menu);
        }
        self.dispose_choices(app);
        let keyed = app.tree().focused() == Some(row);
        let popup = AnimatedPickerHost::open_options(app, row, menu, under_selector(), at)?;
        if keyed
            && let Some(root) = popup.root(app)
            && let Some(chosen) = chosen_choice(app, root)
        {
            app.tree_mut().set_focused(Some(chosen));
        }
        self.choices_popup = Some(ChoicesPopup { axis, popup });
        Ok(())
    }

    fn dispose_choices(&mut self, app: &mut aqua::UiApp) {
        if let Some(choices) = self.choices_popup.take() {
            choices.popup.dispose(app);
        }
    }

    fn close_choices(
        &mut self,
        app: &mut aqua::UiApp,
        now: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        if let Some(choices) = &mut self.choices_popup {
            let held = app.tree().focused().is_some_and(|focused| {
                choices
                    .popup
                    .root(app)
                    .is_some_and(|root| editor_ui::menu_keys::within(app, focused, root))
            });
            choices.popup.begin_close(app, now)?;
            if held {
                let row = editor_ui::scroll_edge::keyed(app, &Tuning::row_key(choices.axis));
                app.tree_mut().set_focused(row);
            }
            (self.dispatch)(ComposerAction::SelectPane(None));
        }
        Ok(())
    }

    fn sync_options_card(
        &mut self,
        app: &mut aqua::UiApp,
        theme: &ArtisanTheme,
        host: &editor_core::HostData,
        at: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        use editor_ui::popover::AnimatedPickerHost;
        self.options_popup
            .take_if(|options| !options.popup.is_open(app));
        if self.controller.borrow().picker.menu != Some(Menu::Model) {
            self.model_hover.borrow_mut().close();
            return match &mut self.options_popup {
                Some(options) if !options.popup.is_closing() => options.popup.begin_close(app, at),
                Some(_) | None => Ok(()),
            };
        }
        let opening = self
            .model_popup
            .as_ref()
            .is_some_and(|popup| popup.is_animating(app));
        self.options_deferred
            .set(opening && self.model_hover.borrow().shown().is_some());
        if self.options_deferred.get() {
            return Ok(());
        }
        let content = self.model_options(theme, host, app.overlay_area().size());
        let anchored = content.and_then(|(target, content)| {
            let row = editor_ui::scroll_edge::keyed(app, &target.row_key())?;
            Some((target, content, row))
        });
        let Some((target, content, row)) = anchored else {
            self.dispose_model_options(app);
            return Ok(());
        };
        if let Some(options) = &self.options_popup
            && options.target == target
            && !options.popup.is_closing()
        {
            return options.popup.refresh_content(app, content);
        }
        let previous = self
            .options_popup
            .as_ref()
            .filter(|options| !options.popup.is_closing())
            .map(|options| options.popup.hand_off(app));
        self.dispose_model_options(app);
        let mut popup = AnimatedPickerHost::open_options(app, row, content, beside_row(), at)?;
        if let Some(previous) = previous {
            popup.travel_from(app, previous, at)?;
        }
        self.options_popup = Some(OptionsPopup { target, popup });
        Ok(())
    }

    fn dispose_model_options(&mut self, app: &mut aqua::UiApp) {
        self.dispose_choices(app);
        if let Some(options) = self.options_popup.take() {
            options.popup.dispose(app);
        }
    }

    pub fn steer_model_options(
        &self,
        app: &aqua::UiApp,
        event: &aqua_core::InputEvent,
        now: web_time::Instant,
    ) -> bool {
        let aqua_core::InputEvent::PointerMove(pointer) = event else {
            return false;
        };
        let Some(card) = self
            .options_popup
            .as_ref()
            .and_then(|options| options.popup.bounds(app))
        else {
            self.passing.set(false);
            return false;
        };
        let mut hover = self.model_hover.borrow_mut();
        hover.steer(pointer.position, card, now);
        let passing = hover.passing();
        let turned_back = self.passing.replace(passing) && !passing;
        let crossed = hover
            .crossing()
            .filter(|_| turned_back)
            .and_then(|target| editor_ui::scroll_edge::keyed(app, &target.row_key()));
        crossed.is_some_and(|row| {
            editor_ui::kit::live::light(row, true);
            true
        })
    }

    pub fn move_model_focus(&self, app: &mut aqua::UiApp, event: &aqua_core::InputEvent) -> bool {
        use aqua_core::{InputEvent, Key, NamedKey};
        use editor_ui::menu_keys::within;
        let InputEvent::KeyDown(key) = event else {
            return false;
        };
        if !key.modifiers.is_empty() {
            return false;
        }
        let Some(focused) = app.tree().focused() else {
            return false;
        };
        let next = match key.key {
            Key::Named(NamedKey::Down)
                if editor_ui::scroll_edge::keyed(app, "composer-model") == Some(focused) =>
            {
                self.first_focus(app)
            }
            Key::Named(NamedKey::Right) => self.options_focus(app, focused),
            Key::Named(NamedKey::Left) => self.options_popup.as_ref().and_then(|options| {
                let root = options.popup.root(app)?;
                within(app, focused, root)
                    .then(|| editor_ui::scroll_edge::keyed(app, &options.target.row_key()))?
            }),
            Key::Char(_) | Key::Named(_) => None,
        };
        let Some(next) = next else {
            return false;
        };
        app.tree_mut().set_focused(Some(next));
        true
    }

    fn first_focus(&self, app: &aqua::UiApp) -> Option<aqua_core::NodeId> {
        let root = self
            .model_popup
            .as_ref()
            .filter(|popup| !popup.is_closing())?
            .root(app)?;
        let rows: Vec<_> = aqua_ui::events::focusable_nodes(app.tree())
            .into_iter()
            .filter(|node| {
                editor_ui::menu_keys::within(app, *node, root)
                    && app
                        .tree()
                        .get(*node)
                        .is_some_and(|record| record.semantics.role == aqua_core::Role::MenuItem)
            })
            .collect();
        rows.iter()
            .copied()
            .find(|node| {
                app.tree()
                    .get(*node)
                    .is_some_and(|record| record.semantics.selected)
            })
            .or_else(|| rows.first().copied())
    }

    fn options_focus(
        &self,
        app: &aqua::UiApp,
        focused: aqua_core::NodeId,
    ) -> Option<aqua_core::NodeId> {
        let options = self.options_popup.as_ref()?;
        let root = options.popup.root(app)?;
        if editor_ui::scroll_edge::keyed(app, &options.target.row_key()) != Some(focused) {
            return None;
        }
        aqua_ui::events::focusable_nodes(app.tree())
            .into_iter()
            .find(|node| *node != root && editor_ui::menu_keys::within(app, *node, root))
    }

    fn dismiss_model_options(
        &mut self,
        app: &mut aqua::UiApp,
        event: &aqua_core::InputEvent,
        now: f64,
    ) -> Result<bool, editor_ui::popover::PopoverError> {
        use aqua_core::{InputEvent, Key, NamedKey, PointerButton};
        if let Some(choices) = &self.choices_popup
            && choices.popup.is_open(app)
            && !choices.popup.is_closing()
        {
            let outside = match event {
                InputEvent::PointerDown(pointer, PointerButton::Primary) => choices
                    .popup
                    .bounds(app)
                    .is_none_or(|menu| !menu.contains(pointer.position)),
                InputEvent::KeyDown(key) => key.key == Key::Named(NamedKey::Escape),
                InputEvent::PointerMove(_)
                | InputEvent::PointerDown(..)
                | InputEvent::PointerUp(..)
                | InputEvent::PointerCancel { .. }
                | InputEvent::PointerLeft
                | InputEvent::Gesture { .. }
                | InputEvent::Scroll { .. }
                | InputEvent::KeyUp(_)
                | InputEvent::ModifiersChanged(_)
                | InputEvent::TextInput { .. }
                | InputEvent::Ime(_)
                | InputEvent::ImeReplace { .. }
                | InputEvent::ImeSelect { .. }
                | InputEvent::Focused(_) => false,
            };
            if outside {
                self.close_choices(app, now)?;
            }
            return Ok(outside);
        }
        let (Some(options), Some(models)) = (&mut self.options_popup, &mut self.model_popup) else {
            return Ok(false);
        };
        if !options.popup.is_open(app) || options.popup.is_closing() {
            return Ok(false);
        }
        let outside = match event {
            InputEvent::PointerDown(pointer, PointerButton::Primary) => {
                ![options.popup.bounds(app), models.bounds(app)]
                    .into_iter()
                    .flatten()
                    .any(|card| card.contains(pointer.position))
            }
            InputEvent::KeyDown(key) => key.key == Key::Named(NamedKey::Escape),
            InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::PointerCancel { .. }
            | InputEvent::PointerLeft
            | InputEvent::Gesture { .. }
            | InputEvent::Scroll { .. }
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => false,
        };
        if outside {
            options.popup.begin_close(app, now)?;
            models.begin_close(app, now)?;
            (self.dispatch)(ComposerAction::ClosePicker);
        }
        Ok(outside)
    }

    pub fn tooltip_deadline(&self) -> Option<web_time::Instant> {
        self.tooltip.borrow().deadline()
    }

    pub fn attachment_waiting_deadline(&self, now: web_time::Instant) -> Option<web_time::Instant> {
        self.controller
            .borrow()
            .attachments
            .as_ref()
            .and_then(|attachments| attachments.waiting_deadline(now))
    }

    pub fn advance_tooltip(&self, now: web_time::Instant) -> bool {
        self.tooltip.borrow_mut().show_due(now)
    }

    pub fn shown_tooltip(&self) -> Option<super::super::picker::TooltipContent> {
        self.tooltip.borrow().shown().cloned()
    }

    pub fn tooltip_surface_factory(&self, theme: &ArtisanTheme) -> Option<PickerTooltipSurface> {
        use super::super::picker::TooltipPlacement;
        let tooltip = self.shown_tooltip()?;
        let placement = match tooltip.placement {
            TooltipPlacement::Above => {
                editor_ui::hover_tooltip::TooltipPlacement::Above { max_width: 240.0 }
            }
            TooltipPlacement::Beside => {
                editor_ui::hover_tooltip::TooltipPlacement::Beside { max_width: 320.0 }
            }
        };
        let theme = *theme;
        Some(PickerTooltipSurface {
            placement,
            surface: Rc::new(move |width, fixed| {
                picker_tooltip_surface(&theme, &tooltip, width, fixed)
            }),
        })
    }

    pub fn tooltip_presentation(
        &self,
        anchor: aqua_core::Rect,
        viewport: aqua_core::Size,
    ) -> Option<PickerTooltipPresentation> {
        use super::super::picker::TooltipPlacement;
        use aqua_ui::overlay::Side;
        let tooltip = self.shown_tooltip()?;
        let (side, snap_to_window) = match tooltip.placement {
            TooltipPlacement::Above => (Side::Above, true),
            TooltipPlacement::Beside => {
                let right = viewport.w.max(1.0) - anchor.right() - 8.0;
                let left = anchor.x - 8.0;
                let use_right = right >= 320.0 || right >= left;
                (if use_right { Side::After } else { Side::Before }, false)
            }
        };
        Some(PickerTooltipPresentation {
            side,
            snap_to_window,
        })
    }

    pub fn dispose_popups(&mut self, app: &mut aqua::UiApp) {
        self.tooltip.borrow_mut().clear();
        if let Some(popup) = self.mention_popup.take() {
            popup.dispose(app);
        }
        self.dispose_model_options(app);
        if let Some(popup) = self.model_popup.take() {
            popup.dispose(app);
        }
        if let Some(popup) = self.project_popup.take() {
            popup.dispose(app);
        }
        if let Some(popup) = self.host_popup.take() {
            popup.dispose(app);
        }
        self.dispose_switch_dialog(app);
    }

    pub fn open_popup_content(
        &mut self,
        app: &mut aqua::UiApp,
        anchor: aqua_core::NodeId,
        kind: PopupKind,
        initial: Element,
        now: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        use aqua_ui::popup::PopupFocus;
        use editor_ui::popover::{AnimatedPickerHost, PickerEntrance};
        if self.popup_is_open(kind, app) {
            return self.refresh_popup_content(kind, app, initial, now);
        }
        let entrance = PickerEntrance::Scale {
            origin: aqua_core::Point::new(0.0, 1.0),
        };
        let open_duration = editor_ui::picker_motion::DROPDOWN_OPEN;
        let close_duration = editor_ui::picker_motion::DROPDOWN_CLOSE;
        let action = Rc::clone(&self.dispatch);
        let popup = AnimatedPickerHost::open_content(
            app,
            anchor,
            initial,
            kind.gap(),
            PopupFocus::Preserve,
            entrance,
            if self.reduced_motion {
                std::time::Duration::ZERO
            } else {
                open_duration
            },
            if self.reduced_motion {
                std::time::Duration::ZERO
            } else {
                close_duration
            },
            now,
            move |_| {
                action(match kind {
                    PopupKind::Mentions => ComposerAction::DismissMentions,
                    PopupKind::Model | PopupKind::Project | PopupKind::Host => {
                        ComposerAction::ClosePicker
                    }
                });
            },
        )?;
        let slot = match kind {
            PopupKind::Model => &mut self.model_popup,
            PopupKind::Mentions => &mut self.mention_popup,
            PopupKind::Project => &mut self.project_popup,
            PopupKind::Host => &mut self.host_popup,
        };
        if let Some(old) = slot.replace(popup) {
            old.dispose(app);
        }
        Ok(())
    }

    pub fn popup_root(&self, kind: PopupKind, app: &aqua::UiApp) -> Option<aqua_core::NodeId> {
        match kind {
            PopupKind::Model => self.model_popup.as_ref().and_then(|popup| popup.root(app)),
            PopupKind::Mentions => self
                .mention_popup
                .as_ref()
                .and_then(|popup| popup.root(app)),
            PopupKind::Project => self
                .project_popup
                .as_ref()
                .and_then(|popup| popup.root(app)),
            PopupKind::Host => self.host_popup.as_ref().and_then(|popup| popup.root(app)),
        }
    }

    pub fn popup_is_open(&self, kind: PopupKind, app: &aqua::UiApp) -> bool {
        self.popup_root(kind, app).is_some()
    }

    pub fn refresh_popup_content(
        &mut self,
        kind: PopupKind,
        app: &mut aqua::UiApp,
        content: Element,
        now: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        match kind {
            PopupKind::Model => self
                .model_popup
                .as_mut()
                .filter(|popup| popup.is_open(app))
                .map_or(Ok(()), |popup| {
                    if popup.is_closing() {
                        popup.begin_open(app, now)?;
                    }
                    popup.refresh_content(app, content)
                }),
            PopupKind::Mentions => self
                .mention_popup
                .as_mut()
                .filter(|popup| popup.is_open(app))
                .map_or(Ok(()), |popup| {
                    if popup.is_closing() {
                        popup.begin_open(app, now)?;
                    }
                    popup.refresh_content(app, content)
                }),
            PopupKind::Project => self
                .project_popup
                .as_mut()
                .filter(|popup| popup.is_open(app))
                .map_or(Ok(()), |popup| {
                    if popup.is_closing() {
                        popup.begin_open(app, now)?;
                    }
                    popup.refresh_content(app, content)
                }),
            PopupKind::Host => self
                .host_popup
                .as_mut()
                .filter(|popup| popup.is_open(app))
                .map_or(Ok(()), |popup| {
                    if popup.is_closing() {
                        popup.begin_open(app, now)?;
                    }
                    popup.refresh_content(app, content)
                }),
        }
    }

    pub fn close_popup(
        &mut self,
        app: &mut aqua::UiApp,
        kind: PopupKind,
        now: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        match kind {
            PopupKind::Model => {
                if let Some(popup) = &mut self.model_popup {
                    popup.begin_close(app, now)?;
                }
            }
            PopupKind::Mentions => {
                if let Some(popup) = &mut self.mention_popup {
                    popup.begin_close(app, now)?;
                }
            }
            PopupKind::Project => {
                if let Some(popup) = &mut self.project_popup {
                    popup.begin_close(app, now)?;
                }
            }
            PopupKind::Host => {
                if let Some(popup) = &mut self.host_popup {
                    popup.begin_close(app, now)?;
                }
            }
        }
        Ok(())
    }

    pub fn advance_popups(
        &mut self,
        app: &mut aqua::UiApp,
        now: f64,
    ) -> Result<(), editor_ui::popover::PopoverError> {
        for popup in [
            self.choices_popup
                .as_mut()
                .map(|choices| &mut choices.popup),
            self.options_popup
                .as_mut()
                .map(|options| &mut options.popup),
            self.model_popup.as_mut(),
            self.mention_popup.as_mut(),
            self.project_popup.as_mut(),
            self.host_popup.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            if popup.is_open(app) {
                popup.advance(app, now)?;
            }
        }
        Ok(())
    }

    pub fn dismiss_popups_for_event(
        &mut self,
        app: &mut aqua::UiApp,
        event: &aqua_core::InputEvent,
        now: f64,
    ) -> Result<bool, editor_ui::popover::PopoverError> {
        if self.dismiss_model_options(app, event, now)? {
            return Ok(true);
        }
        for (popup, close) in [
            (&mut self.model_popup, ComposerAction::ClosePicker),
            (&mut self.mention_popup, ComposerAction::DismissMentions),
            (&mut self.project_popup, ComposerAction::ClosePicker),
            (&mut self.host_popup, ComposerAction::ClosePicker),
        ] {
            if let Some(popup) = popup
                && popup.is_open(app)
                && !popup.is_closing()
                && popup.request_dismissal(app, event, now)?
            {
                (self.dispatch)(close);
                return Ok(true);
            }
        }
        Ok(false)
    }
}
