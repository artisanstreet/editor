mod catalog;
pub mod inventory;
pub mod panel;
mod shimmer;

use self::inventory::{ScreenTarget, Tab, Target};
use self::panel::{Actions, SharedState};
use crate::core::Screen;
use crate::shell::application::{BuildError, SectionViews};
use crate::shell::host::Shell;
use crate::shell::refresh::{Cause, Invalidation, Outcome, Section};
use crate::shell::root::{HeaderTool, RootViews};
use crate::shell::workspace::SidePanel;
use aqua::prelude::{AquaWindowId, FrameReason, InputEvent, ObservedWindowState};
use aqua::{AppCtx, UiApp};
use aqua_ui::element::Element;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
pub enum Pending {
    Entry(&'static str),
}

pub struct GalleryViews {
    root: RootViews,
    enabled: bool,
    panel: SharedState,
    actions: Actions,
    dirty: Rc<Cell<bool>>,
}

impl Default for GalleryViews {
    fn default() -> Self {
        Self::new(RootViews::default(), false)
    }
}

impl std::fmt::Debug for GalleryViews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GalleryViews")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl GalleryViews {
    pub fn new(root: RootViews, enabled: bool) -> Self {
        Self {
            root,
            enabled,
            panel: SharedState::default(),
            actions: Actions::default(),
            dirty: Rc::new(Cell::new(false)),
        }
    }

    fn showing_shimmers(&self) -> bool {
        let state = self.panel.borrow();
        state.catalog.or(state.stage) == Some("content-shimmer")
    }

    fn apply(&self, shell: &mut Shell) -> bool {
        let pending: Vec<_> = self.actions.borrow_mut().drain(..).collect();
        let mut changed = false;
        for Pending::Entry(id) in pending {
            changed |= self.activate(shell, id);
        }
        changed
    }

    pub fn activate(&self, shell: &mut Shell, id: &str) -> bool {
        let Some(entry) = inventory::find(id) else {
            return false;
        };
        if !Self::act(shell, entry.target) {
            return false;
        }
        let mut state = self.panel.borrow_mut();
        state.selected = Some(entry.id);
        state.catalog = matches!(entry.target, Target::Component(_)).then_some(entry.id);
        state.stage = None;
        true
    }

    fn act(shell: &mut Shell, target: Target) -> bool {
        match target {
            Target::Screen(screen) => {
                let next = match screen {
                    ScreenTarget::Thread => match shell.core.screen() {
                        Screen::Thread { .. } => shell.core.screen().clone(),
                        Screen::Home
                        | Screen::NewThread { .. }
                        | Screen::Settings(_)
                        | Screen::Marketplace
                        | Screen::Computers
                        | Screen::RemoteDesktop { .. }
                        | Screen::Usage => match first_thread(shell) {
                            Some((host, thread)) => Screen::Thread { host, thread },
                            None => Screen::Home,
                        },
                    },
                    ScreenTarget::NewThread => match first_host(shell) {
                        Some(host) => Screen::NewThread {
                            host,
                            project: None,
                        },
                        None => Screen::Home,
                    },
                    screen @ (ScreenTarget::Home
                    | ScreenTarget::Marketplace
                    | ScreenTarget::Computers
                    | ScreenTarget::Usage
                    | ScreenTarget::Settings(_)) => inventory::screen(screen),
                };
                shell.core.navigate(next);
                true
            }
            Target::Palette => {
                let Some(workspace) = shell.entry.workspace_mut() else {
                    return false;
                };
                workspace.open_palette(&shell.core);
                true
            }
            Target::Inspector => {
                let Some(workspace) = shell.entry.workspace_mut() else {
                    return false;
                };
                workspace.side_panel = SidePanel::Inspector;
                true
            }
            Target::Overview => {
                let Some(workspace) = shell.entry.workspace_mut() else {
                    return false;
                };
                workspace.side_panel = SidePanel::Overview;
                true
            }
            Target::ModelPicker => picker(shell, crate::composer::picker::Menu::Model),
            Target::ProjectPicker => picker(shell, crate::composer::picker::Menu::Project),
            Target::Live | Target::Component(_) => true,
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn publish(&self, tab: Tab, stage: Option<&str>) {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let canvas = match document.query_selector("canvas") {
            Ok(Some(canvas)) => canvas,
            Ok(None) => return,
            Err(error) => {
                web_sys::console::error_1(&error);
                return;
            }
        };
        let panel = self.panel.borrow();
        let shown = if panel.hidden() {
            "collapsed".to_owned()
        } else {
            tab.label().to_owned()
        };
        for (name, value) in [
            ("data-gallery", shown),
            (
                "data-gallery-selected",
                panel.selected.unwrap_or_default().to_owned(),
            ),
            ("data-gallery-search", panel.query.clone()),
            ("data-gallery-stage", stage.unwrap_or_default().to_owned()),
        ] {
            if let Err(error) = canvas.set_attribute(name, &value) {
                web_sys::console::error_1(&error);
            }
        }
    }
}

fn next_tab(tab: Tab) -> Tab {
    match tab {
        Tab::Views => Tab::Overlays,
        Tab::Overlays => Tab::Components,
        Tab::Components => Tab::Views,
    }
}

fn previous_tab(tab: Tab) -> Tab {
    match tab {
        Tab::Views => Tab::Components,
        Tab::Overlays => Tab::Views,
        Tab::Components => Tab::Overlays,
    }
}

fn first_host(shell: &Shell) -> Option<crate::core::HostId> {
    shell
        .core
        .hosts()
        .next()
        .map(|(config, _)| config.id.clone())
}

fn first_thread(shell: &Shell) -> Option<(crate::core::HostId, artisan_api::ThreadId)> {
    shell.core.hosts().find_map(|(config, host)| {
        host.threads
            .keys()
            .next()
            .map(|thread| (config.id.clone(), thread.clone()))
    })
}

fn picker(shell: &mut Shell, menu: crate::composer::picker::Menu) -> bool {
    let identity = {
        let Some(workspace) = shell.entry.workspace() else {
            return false;
        };
        let Some(owner) = workspace.composer.as_ref() else {
            return false;
        };
        let composer = owner.controller.borrow();
        composer
            .host_instance()
            .map(|instance| (composer.target.host().clone(), instance))
    };
    let Some((host, instance)) = identity else {
        return false;
    };
    let Some(data) = shell.core.host_if_instance(&host, instance) else {
        return false;
    };
    let Some(workspace) = shell.entry.workspace_mut() else {
        return false;
    };
    let Some(owner) = workspace.composer.as_mut() else {
        return false;
    };
    let mut composer = owner.controller.borrow_mut();
    composer.open_picker(menu, data);
    composer.picker.menu == Some(menu)
}

impl SectionViews for GalleryViews {
    fn advance_glides(&mut self, shell: &mut Shell, ui: &mut UiApp, now: aqua::Instant) -> bool {
        self.root.advance_glides(shell, ui, now)
    }

    fn glide_active(&self) -> bool {
        self.root.glide_active()
    }

    fn open_composer_images(&mut self, shell: &mut Shell, ui: &mut UiApp) -> Invalidation {
        self.root.open_composer_images(shell, ui)
    }

    fn take_events(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        let mut causes = self.root.take_events(shell, ui, ctx, window);
        let applied = self.apply(shell);
        if applied {
            ctx.request_frame(window, FrameReason::INPUT);
        }
        causes.note(Cause::Gallery, applied | self.dirty.replace(false));
        causes
    }

    fn animate(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        self.root.animate(shell, ui, ctx, window)
    }

    fn reader_moved_transcript(&mut self) {
        self.root.reader_moved_transcript();
    }

    fn pre_input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        input: &InputEvent,
        now: aqua::Instant,
    ) -> Option<bool> {
        if self.enabled && self.panel.borrow_mut().intercept(ui, input, &self.actions) {
            self.dirty.set(true);
            return Some(true);
        }
        self.root.pre_input(shell, ui, input, now)
    }

    fn build(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Result<Element, BuildError> {
        if !self.enabled {
            return self.root.build(shell, ui, window);
        }
        let state = self.panel.borrow();
        let shown_stage = state.catalog.or(state.stage);
        let hidden = state.hidden();
        #[cfg(target_arch = "wasm32")]
        let tab = state.tab;
        drop(state);
        #[cfg(target_arch = "wasm32")]
        self.publish(tab, shown_stage);
        self.root.header_tool = (hidden && shown_stage.is_none()).then(|| -> HeaderTool {
            let panel = Rc::clone(&self.panel);
            let dirty = Rc::clone(&self.dirty);
            Box::new(move |theme| panel::launcher(theme, &panel, &dirty))
        });
        let root = self.root.build(shell, ui, window)?;
        let theme = shell.preferences.theme();
        let mut layers = aqua_ui::element::Container::new()
            .width(aqua_ui::style::Length::Pct(100.0))
            .height(aqua_ui::style::Length::Pct(100.0))
            .child(root);
        let top = if cfg!(any(target_arch = "wasm32", target_os = "ios")) {
            0.0
        } else {
            let bar = if shell.entry.workspace().is_some() {
                crate::frame::strip::bar_height(&theme)
            } else {
                crate::ui::chrome::TITLEBAR_HEIGHT
            };
            crate::shell::titlebar::pinned_height(bar, window.zoom)
        };
        if let Some(id) = shown_stage {
            let button = hidden.then(|| panel::launcher(&theme, &self.panel, &self.dirty));
            layers = layers.child(catalog::stage(&theme, id, ui, top, button));
        }
        if !hidden {
            layers = layers.child(panel::panel(
                &theme,
                ui.viewport().h - top,
                &self.panel,
                &self.actions,
                &self.dirty,
            ));
        }
        Ok(layers.build())
    }

    fn mounted(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        self.root.mounted(shell, ui, ctx, window);
    }

    fn frame_completed(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        sequence: u64,
    ) -> Invalidation {
        if self.enabled
            && self.showing_shimmers()
            && let Some(seconds) = shimmer::motion(ui)
        {
            let rows = shimmer::variants(&shell.preferences.theme(), seconds);
            match ui.refresh_subtree(shimmer::KEY, rows) {
                Ok(true) => ctx.request_frame(window, FrameReason::ANIMATION),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not refresh shimmer previews");
                }
            }
        }
        self.root.frame_completed(shell, ui, ctx, window, sequence)
    }

    fn input(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        input: &InputEvent,
        consumed: bool,
    ) -> Invalidation {
        self.root.input(shell, ui, ctx, window, input, consumed)
    }

    fn wake(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> Invalidation {
        self.root.wake(shell, ui, ctx, window)
    }

    fn resize_needs_rebuild(&self, shell: &Shell, window: &ObservedWindowState) -> bool {
        self.root.resize_needs_rebuild(shell, window)
    }

    fn refresh(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
        section: Section,
    ) -> Outcome {
        self.root.refresh(shell, ui, window, section)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub tab: Tab,
    pub query: String,
    pub selected: Option<&'static str>,
    pub catalog: Option<&'static str>,
    pub stage: Option<&'static str>,
}

impl GalleryViews {
    pub fn shown(&self) -> Shown {
        let state = self.panel.borrow();
        Shown {
            tab: state.tab,
            query: state.query.clone(),
            selected: state.selected,
            catalog: state.catalog,
            stage: state.stage,
        }
    }
}
