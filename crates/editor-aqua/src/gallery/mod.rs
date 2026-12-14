mod catalog;
pub mod inventory;
pub mod panel;
mod shimmer;

use self::inventory::{ScreenTarget, Tab, Target};
use self::panel::{Actions, SharedState};
use crate::core::Screen;
use crate::shell::application::{BuildError, SectionViews};
use crate::shell::host::Shell;
use crate::shell::refresh::{Cause, Invalidation};
use crate::shell::root::RootViews;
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
        self.panel.borrow_mut().selected = Some(entry.id);
        if let Target::Component(_) = entry.target {
            self.panel.borrow_mut().catalog = Some(entry.id);
            return true;
        }
        Self::act(shell, entry.target)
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

    #[expect(
        clippy::too_many_lines,
        reason = "one input pass over gallery shortcuts, search editing and the panel's keys"
    )]
    fn intercept(&self, input: &InputEvent) -> Option<bool> {
        if !self.enabled {
            return None;
        }
        let mut state = self.panel.borrow_mut();
        if let InputEvent::KeyDown(event) = input {
            let control = event.modifiers.contains(aqua_core::Modifiers::CONTROL);
            let alt = event.modifiers.contains(aqua_core::Modifiers::ALT);
            if control && event.key == aqua_core::Key::Char('g') {
                state.collapsed = !state.collapsed;
                drop(state);
                self.dirty.set(true);
                return Some(true);
            }
            if state.search_focused {
                match &event.key {
                    aqua_core::Key::Named(aqua_core::NamedKey::Backspace) => {
                        state.query.pop();
                        drop(state);
                        self.dirty.set(true);
                        return Some(true);
                    }
                    aqua_core::Key::Named(aqua_core::NamedKey::Enter) => {
                        let next = inventory::of_tab(state.tab, &state.query)
                            .first()
                            .map(|entry| entry.id);
                        drop(state);
                        if let Some(id) = next {
                            self.actions.borrow_mut().push_back(Pending::Entry(id));
                            self.dirty.set(true);
                        }
                        return Some(true);
                    }
                    aqua_core::Key::Char(_) | aqua_core::Key::Named(_) => {}
                }
            }
            if alt {
                match event.key {
                    aqua_core::Key::Named(aqua_core::NamedKey::Down) => {
                        drop(state);
                        self.move_selection(1);
                        return Some(true);
                    }
                    aqua_core::Key::Named(aqua_core::NamedKey::Up) => {
                        drop(state);
                        self.move_selection(-1);
                        return Some(true);
                    }
                    aqua_core::Key::Named(aqua_core::NamedKey::Right)
                        if event.modifiers.contains(aqua_core::Modifiers::SHIFT) =>
                    {
                        let next = next_tab(state.tab);
                        state.tab = next;
                        state.selected = None;
                        drop(state);
                        self.dirty.set(true);
                        return Some(true);
                    }
                    aqua_core::Key::Named(aqua_core::NamedKey::Left)
                        if event.modifiers.contains(aqua_core::Modifiers::SHIFT) =>
                    {
                        let next = previous_tab(state.tab);
                        state.tab = next;
                        state.selected = None;
                        drop(state);
                        self.dirty.set(true);
                        return Some(true);
                    }
                    aqua_core::Key::Char('1') => {
                        state.tab = Tab::Views;
                        state.selected = None;
                        drop(state);
                        self.dirty.set(true);
                        return Some(true);
                    }
                    aqua_core::Key::Char('2') => {
                        state.tab = Tab::Overlays;
                        state.selected = None;
                        drop(state);
                        self.dirty.set(true);
                        return Some(true);
                    }
                    aqua_core::Key::Char('3') => {
                        state.tab = Tab::Components;
                        state.selected = None;
                        drop(state);
                        self.dirty.set(true);
                        return Some(true);
                    }
                    aqua_core::Key::Named(aqua_core::NamedKey::Enter) => {
                        let selected = state.selected;
                        drop(state);
                        if let Some(id) = selected {
                            self.actions.borrow_mut().push_back(Pending::Entry(id));
                            self.dirty.set(true);
                        }
                        return Some(true);
                    }
                    aqua_core::Key::Char(_) | aqua_core::Key::Named(_) => {}
                }
            }
            if event.key == aqua_core::Key::Char('/') && !state.search_focused {
                state.search_focused = true;
                state.swallow_text = true;
                drop(state);
                self.dirty.set(true);
                return Some(true);
            }
        }
        if let InputEvent::KeyDown(event) = input
            && event.key == aqua_core::Key::Named(aqua_core::NamedKey::Escape)
        {
            if state.catalog.take().is_some() || state.stage.take().is_some() {
                drop(state);
                self.dirty.set(true);
                return Some(true);
            }
            if state.search_focused {
                state.search_focused = false;
                drop(state);
                self.dirty.set(true);
                return Some(true);
            }
            if !state.collapsed {
                state.collapsed = true;
                drop(state);
                self.dirty.set(true);
                return Some(true);
            }
            return None;
        }
        if !state.search_focused {
            return None;
        }
        if let InputEvent::TextInput { text } = input {
            if state.swallow_text {
                state.swallow_text = false;
                if text == "/" {
                    drop(state);
                    return Some(true);
                }
            }
            state.query.push_str(text);
            drop(state);
            self.dirty.set(true);
            return Some(true);
        }
        None
    }

    fn move_selection(&self, delta: isize) {
        let state = self.panel.borrow();
        let entries = inventory::of_tab(state.tab, &state.query);
        if entries.is_empty() {
            return;
        }
        let length = entries.len();
        let current = state
            .selected
            .and_then(|id| entries.iter().position(|entry| entry.id == id));
        let step = delta.unsigned_abs() % length;
        let next = match current {
            Some(index) if delta < 0 => (index + length - step) % length,
            Some(index) => (index + step) % length,
            None if delta < 0 => length - 1,
            None => 0,
        };
        let id = entries[next].id;
        drop(state);
        self.panel.borrow_mut().selected = Some(id);
        self.dirty.set(true);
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
        let shown = if panel.collapsed {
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
    owner.controller.borrow_mut().open_picker(menu, data);
    true
}

impl SectionViews for GalleryViews {
    fn take_invalidation(&mut self) -> Invalidation {
        let mut invalidation = self.root.take_invalidation();
        if self.dirty.replace(false) {
            invalidation.note(Cause::ViewEvents, true);
        }
        invalidation
    }

    fn advance_glides(&mut self, shell: &mut Shell, ui: &mut UiApp, now: aqua::Instant) -> bool {
        self.root.advance_glides(shell, ui, now)
    }

    fn glide_active(&self) -> bool {
        self.root.glide_active()
    }

    fn open_composer_images(&mut self, shell: &mut Shell, ui: &mut UiApp) -> bool {
        self.root.open_composer_images(shell, ui)
    }

    fn take_events(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        let root = self.root.take_events(shell, ui, ctx, window);
        let gallery = self.apply(shell);
        if gallery {
            ctx.request_frame(window, FrameReason::INPUT);
        }
        root | gallery
    }

    fn animate(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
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
        if let Some(consumed) = self.intercept(input) {
            return Some(consumed);
        }
        self.root.pre_input(shell, ui, input, now)
    }

    fn build(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> Result<Element, BuildError> {
        let root = self.root.build(shell, ui, window)?;
        if !self.enabled {
            return Ok(root);
        }
        let theme = shell.preferences.theme();
        let state = self.panel.borrow();
        let shown_stage = state.catalog.or(state.stage);
        #[cfg(target_arch = "wasm32")]
        let tab = state.tab;
        drop(state);
        #[cfg(target_arch = "wasm32")]
        self.publish(tab, shown_stage);
        let mut layers = aqua_ui::element::Container::new()
            .width(aqua_ui::style::Length::Pct(100.0))
            .height(aqua_ui::style::Length::Pct(100.0))
            .child(root);
        if let Some(id) = shown_stage {
            layers = layers.child(catalog::stage(&theme, id, shimmer::motion(ui)));
        }
        layers = layers.child(panel::panel(
            &theme,
            &self.panel,
            &self.actions,
            &self.dirty,
        ));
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
    ) -> bool {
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
    ) -> bool {
        self.root.input(shell, ui, ctx, window, input, consumed)
    }

    fn wake(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        self.root.wake(shell, ui, ctx, window)
    }

    fn resize_needs_rebuild(&self, shell: &Shell, window: &ObservedWindowState) -> bool {
        self.root.resize_needs_rebuild(shell, window)
    }

    fn refresh_transcript(
        &mut self,
        shell: &mut Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> bool {
        self.root.refresh_transcript(shell, ui, window)
    }

    fn refresh_sidebar_frame(
        &self,
        shell: &Shell,
        ui: &mut UiApp,
        window: &ObservedWindowState,
    ) -> bool {
        self.root.refresh_sidebar_frame(shell, ui, window)
    }

    fn refresh_sidebar(&self, shell: &Shell, ui: &mut UiApp, window: &ObservedWindowState) -> bool {
        self.root.refresh_sidebar(shell, ui, window)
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
