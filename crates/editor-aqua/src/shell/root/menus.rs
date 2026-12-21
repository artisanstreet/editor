use super::{ResolvedBrowser, RootViews};
use crate::shell::host::Shell;
use aqua::{AppCtx, UiApp};
use std::rc::Rc;

impl RootViews {
    pub(super) fn warm_browser(&mut self, shell: &Shell) {
        let preferred = match &shell.core.settings().preferences().browser {
            crate::core::Browser::SystemDefault => None,
            crate::core::Browser::Named(name) => Some(name.clone()),
        };
        if self
            .browser_lookup
            .browser
            .as_ref()
            .is_some_and(|resolved| resolved.preferred == preferred)
        {
            return;
        }
        let pending = self
            .browser_lookup
            .browser_task
            .as_ref()
            .filter(|(wanted, _)| *wanted == preferred)
            .map(|(_, found)| found.try_recv());
        match pending {
            Some(Ok((browser, icon))) => {
                let icon = icon.and_then(|icon| {
                    match aqua::images::DecodedImage::from_rgba(icon.width, icon.height, icon.rgba)
                    {
                        Ok(image) => match shell.images().insert(image) {
                            Ok(handle) => Some(handle),
                            Err(error) => {
                                tracing::warn!(%error, "the browser icon could not be uploaded");
                                None
                            }
                        },
                        Err(error) => {
                            tracing::warn!(%error, "the browser icon could not be decoded");
                            None
                        }
                    }
                });
                self.browser_lookup.browser_task = None;
                self.browser_lookup.browser = Some(ResolvedBrowser {
                    preferred,
                    browser,
                    icon,
                });
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => {}
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.browser_lookup.browser_task = None;
                self.browser_lookup.browser = Some(ResolvedBrowser {
                    preferred,
                    browser: None,
                    icon: None,
                });
            }
            None => match crate::shell::browser::look_up(preferred.clone()) {
                Ok(receiver) => {
                    self.browser_lookup.browser_task = Some((preferred, receiver));
                }
                Err(error) => tracing::warn!(%error, "could not start the browser lookup"),
            },
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn list_browsers(&mut self, shell: &mut Shell) -> bool {
        let installed = &mut self.browser_lookup.installed;
        let settings_open = matches!(shell.core.screen(), crate::core::Screen::Settings(_));
        let wanted = !installed.listed_once || (settings_open && !installed.listed_for_settings);
        installed.listed_for_settings = settings_open;
        if wanted && installed.listing.is_none() {
            installed.listed_once = true;
            match crate::shell::browser::list() {
                Ok(receiver) => installed.listing = Some(receiver),
                Err(error) => tracing::warn!(%error, "could not start listing browsers"),
            }
        }
        match installed
            .listing
            .as_ref()
            .map(std::sync::mpsc::Receiver::try_recv)
        {
            Some(Ok(names)) => {
                installed.listing = None;
                installed.names = names;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => installed.listing = None,
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => {}
        }
        match shell.entry.workspace_mut() {
            Some(workspace) if workspace.settings.installed_browsers() != installed.names => {
                workspace
                    .settings
                    .list_installed_browsers(installed.names.clone());
                true
            }
            Some(_) | None => false,
        }
    }

    pub(super) fn open_selection_menu(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        ctx: &AppCtx<'_>,
    ) -> bool {
        use crate::ui::rich::actions::{CopyEntry, ShowCopyMenu};
        let touched =
            self.menus.touch_selection.replace(false) && self.media_views.image_preview.is_none();
        let requested = self
            .menus
            .selection_menu
            .take()
            .or_else(|| touched.then(|| selection_anchor(ui)).flatten());
        let Some((position, text)) = requested else {
            return false;
        };
        self.menus.dispose(ui);
        let Some(owner) = ui.find_debug_selector("workspace-root") else {
            return false;
        };
        self.warm_browser(shell);
        let icon = self
            .browser_lookup
            .browser
            .as_ref()
            .and_then(|resolved| resolved.icon.clone());
        let browser = self
            .browser_lookup
            .browser
            .as_ref()
            .and_then(|resolved| resolved.browser.as_ref());
        let composing = shell
            .entry
            .workspace()
            .is_some_and(|workspace| workspace.composer.is_some());
        let entries = std::iter::once(CopyEntry::primary("Copy", text.clone()))
            .chain(composing.then(|| CopyEntry::quote("Citate", text.clone())))
            .chain(browser.map(|browser| {
                CopyEntry::search(format!("Search with {}", browser.name), text.clone())
            }))
            .collect();
        let effects = Rc::clone(&self.menus.color_effects);
        match crate::ui::color_copy_menu::ColorCopyMenuHost::open(
            ui,
            owner,
            ShowCopyMenu { position, entries },
            icon,
            shell.preferences.theme(),
            Self::reduced(ui),
            ctx.now().as_secs_f64(),
            move |effect| effects.borrow_mut().push_back(effect),
        ) {
            Ok(menu) => {
                self.menus.color_menu = menu;
                true
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open the selection menu");
                false
            }
        }
    }
}

fn selection_anchor(ui: &UiApp) -> Option<(aqua_core::Point, String)> {
    let text = ui.selected_text().filter(|text| !text.trim().is_empty())?;
    let last = ui.selection_rects().into_iter().next_back()?;
    Some((aqua_core::Point::new(last.x, last.bottom()), text))
}
