use crate::ui::chrome::account::{MENU_GAP, TRIGGER};
use crate::ui::popover::{AnimatedPickerHost, PickerEntrance, PopoverError};
use aqua::UiApp;
use aqua_ui::element::Element;
use std::{rc::Rc, time::Duration};

const OPEN: Duration = crate::ui::picker_motion::DROPDOWN_OPEN;
const CLOSE: Duration = crate::ui::picker_motion::DROPDOWN_CLOSE;

#[derive(Default)]
pub struct Popup {
    host: Option<AnimatedPickerHost>,
}

impl std::fmt::Debug for Popup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Popup").finish_non_exhaustive()
    }
}

impl Popup {
    pub(crate) fn sync(
        &mut self,
        ui: &mut UiApp,
        open: bool,
        content: impl FnOnce() -> Element,
        now: f64,
        dismissed: Rc<dyn Fn()>,
    ) -> Result<(), PopoverError> {
        if self.host.as_ref().is_some_and(|host| !host.is_open(ui)) {
            self.host = None;
        }
        match (&mut self.host, open) {
            (None, true) => {
                let Some(owner) = ui.find_debug_selector(TRIGGER) else {
                    return Ok(());
                };
                self.host = Some(AnimatedPickerHost::open_content(
                    ui,
                    owner,
                    content(),
                    MENU_GAP,
                    aqua_ui::popup::PopupFocus::Preserve,
                    PickerEntrance::Scale {
                        origin: aqua_core::Point::new(0.0, 1.0),
                    },
                    OPEN,
                    CLOSE,
                    now,
                    move |_| dismissed(),
                )?);
            }
            (Some(host), true) => {
                if host.is_closing() {
                    host.begin_open(ui, now)?;
                }
                host.refresh_content(ui, content())?;
            }
            (Some(host), false) if !host.is_closing() => host.begin_close(ui, now)?,
            (Some(_) | None, false) => {}
        }
        Ok(())
    }

    pub(crate) fn advance(&mut self, ui: &mut UiApp, now: f64) -> Result<bool, PopoverError> {
        let Some(host) = &mut self.host else {
            return Ok(false);
        };
        host.advance(ui, now)?;
        if !host.is_open(ui) {
            self.host = None;
            return Ok(false);
        }
        Ok(host.is_animating(ui))
    }

    pub(crate) fn dismiss(
        &mut self,
        ui: &mut UiApp,
        input: &aqua_core::InputEvent,
        now: f64,
    ) -> Result<bool, PopoverError> {
        match &mut self.host {
            Some(host) if !host.is_closing() => host.request_dismissal(ui, input, now),
            _ => Ok(false),
        }
    }

    pub(crate) fn dispose(&mut self, ui: &mut UiApp) {
        if let Some(host) = self.host.take() {
            host.dispose(ui);
        }
    }
}
