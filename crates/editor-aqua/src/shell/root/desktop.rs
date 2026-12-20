mod display;
mod input;
mod preferences;
mod session;
mod view;

use super::computers;
use crate::core::{Core, HostData, HostInstance, Problem, Screen};
use crate::shell::host::Shell;
use crate::ui::theme::ArtisanTheme;
use aqua::prelude::{AquaWindowId, InputEvent, ObservedWindowState};
use aqua_core::{Key, NamedKey};
use aqua_ui::element::Element;
use artisan_api::desktop::{Failure, Input, Poll, Quality, Support};
use display::{Display, Viewport};
use preferences::{LayoutKeys, Limit, Preferences, Profile};
use std::{cell::Cell, rc::Rc};
use tokio::sync::mpsc;

const INSTALL_COMMAND: &str = "ae forge install-screen";

#[derive(Default)]
pub(super) struct Desktop {
    viewer: Option<Viewer>,
    pick: Rc<Cell<Option<crate::core::HostId>>>,
}

struct Viewer {
    instance: HostInstance,
    profile: Profile,
    settings: Preferences,
    preferences_error: Option<Problem>,
    keys: input::Keys,
    mapping: Mapping,
    state: State,
    viewport: Viewport,
    action: Rc<Cell<Option<Action>>>,
}

enum State {
    Ready,
    Failed(Problem),
    Active {
        sender: session::Queue,
        updates: session::Updates,
        view: View,
    },
}

enum View {
    Connecting,
    Connected { display: Display, panel: Panel },
}

enum Panel {
    Desktop,
    Settings { transfer_error: Option<Problem> },
}

enum Mapping {
    Idle,
    Source,
    Target(input::Chord),
}

#[derive(Clone, Copy)]
enum Action {
    Back,
    Connect,
    Cancel,
    Settings,
    Resume,
    CopyCommand,
    Clipboard(input::Clipboard),
    Quality(Quality),
    Keyboard(LayoutKeys),
    Bandwidth(Limit),
    Actual(bool),
    Record,
    StopRecording,
    Remove(input::Chord),
}

impl Desktop {
    pub(super) fn recording(&self) -> bool {
        self.viewer
            .as_ref()
            .is_some_and(|viewer| !matches!(viewer.mapping, Mapping::Idle))
    }

    pub(super) fn settings(&self, core: &Core, theme: &ArtisanTheme, width: f32) -> Element {
        view::preferences(theme, core, self, width)
    }

    fn sync(&mut self, shell: &Shell) {
        let core = &shell.core;
        let editing = matches!(
            core.screen(),
            Screen::Settings(crate::core::SettingsPage::RemoteDesktops)
        ) || (matches!(core.screen(), Screen::Settings(_))
            && shell
                .entry
                .workspace()
                .is_some_and(|workspace| workspace.settings.searching()));
        let host = if editing {
            self.viewer
                .as_ref()
                .and_then(|viewer| core.host(&viewer.profile.host))
                .filter(|host| host.desktop != Support::Unsupported)
                .or_else(|| {
                    core.hosts()
                        .map(|(_, host)| host)
                        .find(|host| host.desktop != Support::Unsupported)
                })
        } else if let Screen::RemoteDesktop { host } = core.workspace_screen() {
            core.host(host)
        } else {
            None
        };
        match host {
            None => self.viewer = None,
            Some(host)
                if !self
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer.current(host)) =>
            {
                self.viewer = Some(Viewer::new(host, core.files()));
            }
            Some(host) => {
                let viewer = self
                    .viewer
                    .as_mut()
                    .expect("invariant: a matching desktop viewer exists");
                if editing {
                    if matches!(viewer.state, State::Active { .. }) {
                        viewer.reset();
                    }
                } else if !host.is_live() || !matches!(core.screen(), Screen::RemoteDesktop { .. })
                {
                    viewer.reset();
                } else {
                    viewer.mapping = Mapping::Idle;
                }
            }
        }
    }

    pub(super) fn presenting(&self) -> bool {
        self.viewer.as_ref().is_some_and(Viewer::presenting)
    }

    pub(super) fn build(&mut self, shell: &Shell, window: &ObservedWindowState) -> Option<Element> {
        self.sync(shell);
        let viewer = self.viewer.as_mut()?;
        if !viewer.presenting() {
            return None;
        }
        let host = shell
            .core
            .host_if_instance(&viewer.profile.host, viewer.instance)?;
        let theme = shell.preferences.theme();
        let width = crate::measure::narrow(window.inner_size.width * window.zoom)
            - crate::shell::layout::caption_controls(&theme).w;
        let toolbar = view::toolbar(&theme, &host.name, width, &viewer.action);
        let titlebar = shell.titlebar.with_tools(&theme, window, Some(toolbar));
        viewer.display(&theme, window, titlebar)
    }

    pub(super) fn page(&self, core: &Core, theme: &ArtisanTheme, width: f32) -> Option<Element> {
        let viewer = self.viewer.as_ref()?;
        let Screen::RemoteDesktop { host } = core.workspace_screen() else {
            return None;
        };
        let host = core
            .host_if_instance(host, viewer.instance)
            .filter(|host| viewer.current(host))?;
        Some(view::page(theme, host, viewer, width))
    }

    pub(super) fn captures(&self, event: &InputEvent) -> bool {
        let keys = matches!(
            event,
            InputEvent::KeyDown(_)
                | InputEvent::KeyUp(_)
                | InputEvent::TextInput { .. }
                | InputEvent::Ime(_)
        );
        input::toggle(event)
            || self.viewer.as_ref().is_some_and(|viewer| {
                (viewer.presenting() && (keys || matches!(event, InputEvent::Scroll { .. })))
                    || (keys && !matches!(viewer.mapping, Mapping::Idle))
            })
    }

    pub(super) fn input(
        &mut self,
        shell: &mut Shell,
        ctx: &mut aqua::AppCtx<'_>,
        event: &InputEvent,
        consumed: bool,
    ) -> Option<bool> {
        let core = &mut shell.core;
        let escape = matches!(event, InputEvent::KeyDown(key) if key.key == Key::Named(NamedKey::Escape) && !key.repeat && key.modifiers.is_empty());
        if let Some(viewer) = self.viewer.as_mut()
            && !matches!(viewer.mapping, Mapping::Idle)
            && matches!(event, InputEvent::KeyDown(key) if !key.repeat)
        {
            return Some(viewer.record(event, escape));
        }
        if input::toggle(event) {
            if matches!(
                core.screen(),
                Screen::Computers | Screen::RemoteDesktop { .. }
            ) {
                core.go_back();
            } else {
                core.navigate(Screen::Computers);
            }
            return Some(true);
        }
        if matches!(core.screen(), Screen::Computers) && escape && !consumed {
            core.go_back();
            return Some(true);
        }
        let Screen::RemoteDesktop { host } = core.screen() else {
            return None;
        };
        let viewer = self.viewer.as_mut()?;
        let host = core
            .host_if_instance(host, viewer.instance)
            .filter(|host| viewer.current(host))?;
        if viewer.presenting() {
            if !host.is_live() {
                viewer.reset();
                return Some(true);
            }
            if let Some(transfer) = input::clipboard(event) {
                if matches!(event, InputEvent::KeyDown(key) if !key.repeat) {
                    viewer.clipboard(ctx, transfer);
                }
                return Some(true);
            }
            return Some(viewer.forward(event));
        }
        if !consumed && escape {
            match &viewer.state {
                State::Active {
                    view: View::Connecting,
                    ..
                } => {
                    viewer.reset();
                }
                State::Active { .. } => viewer.panel(Panel::Desktop),
                State::Ready | State::Failed(_) => core.go_back(),
            }
            return Some(true);
        }
        None
    }

    pub(super) fn take_events(
        &mut self,
        shell: &mut Shell,
        ctx: &mut aqua::AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        if let Some(id) = self.pick.take()
            && let Some(host) = shell.core.host(&id)
        {
            self.viewer = Some(Viewer::new(host, shell.core.files()));
            return true;
        }
        let Some(viewer) = self.viewer.as_mut() else {
            return false;
        };
        let action = viewer.action.take();
        let core = &mut shell.core;
        let editing = matches!(core.screen(), Screen::Settings(_));
        if !editing
            && !matches!(core.screen(), Screen::RemoteDesktop { host } if *host == viewer.profile.host)
        {
            return false;
        }
        if matches!(action, Some(Action::Back)) {
            core.go_back();
            return true;
        }
        let Some(host) = core
            .host_if_instance(&viewer.profile.host, viewer.instance)
            .filter(|host| viewer.current(host) && (editing || host.is_live()))
        else {
            return viewer.reset();
        };
        if let Some(action) = action {
            match action {
                Action::Back => {
                    unreachable!("invariant: desktop navigation was handled before dispatch")
                }
                Action::Connect => {
                    if host.desktop == Support::Unsupported {
                        return true;
                    }
                    viewer.connect(host, core.clock());
                    if let State::Active { updates, .. } = &viewer.state {
                        ctx.bind_mailbox(window, &updates.wake);
                    }
                }
                Action::Cancel => {
                    viewer.reset();
                }
                Action::Settings => viewer.panel(Panel::Settings {
                    transfer_error: None,
                }),
                Action::Resume => viewer.panel(Panel::Desktop),
                Action::CopyCommand => {
                    if let Err(error) = ctx.clipboard().set_text(INSTALL_COMMAND.to_owned()) {
                        shell
                            .failures
                            .copy(crate::shell::action_failure::CopySubject::Code, &error);
                    }
                }
                Action::Clipboard(transfer) => viewer.clipboard(ctx, transfer),
                Action::Record => viewer.mapping = Mapping::Source,
                Action::StopRecording => viewer.mapping = Mapping::Idle,
                Action::Quality(quality) => {
                    viewer.settings.quality = quality;
                    viewer.save();
                }
                Action::Keyboard(keyboard) => {
                    viewer.settings.keyboard = keyboard;
                    viewer.save();
                }
                Action::Bandwidth(limit) => {
                    viewer.settings.limit = limit;
                    viewer.save();
                }
                Action::Actual(actual) => {
                    viewer.settings.actual = actual;
                    viewer.viewport = Viewport::default();
                    viewer.save();
                }
                Action::Remove(chord) => {
                    viewer.settings.bindings.retain(|(from, _)| *from != chord);
                    viewer.save();
                }
            }
        }
        viewer.update(shell, ctx) || action.is_some()
    }
}

impl Viewer {
    fn new(host: &HostData, files: &crate::core::EditorFiles) -> Self {
        let profile = Profile::new(host.id.clone(), host.client.path(), files);
        let (settings, preferences_error) = match profile.load() {
            Ok(settings) => (settings, None),
            Err(error) => (
                Preferences::default(),
                Some(Problem::caused_by(
                    "Couldn’t load the saved desktop settings.",
                    &error,
                )),
            ),
        };
        Self {
            instance: host.instance(),
            profile,
            settings,
            preferences_error,
            keys: input::Keys::default(),
            mapping: Mapping::Idle,
            state: State::Ready,
            viewport: Viewport::default(),
            action: Rc::default(),
        }
    }

    fn current(&self, host: &HostData) -> bool {
        self.profile.host == host.id
            && self.instance == host.instance()
            && self.profile.path == host.client.path()
    }

    fn connected(&self) -> bool {
        matches!(
            self.state,
            State::Active {
                view: View::Connected { .. },
                ..
            }
        )
    }

    fn presenting(&self) -> bool {
        matches!(
            self.state,
            State::Active {
                view: View::Connected {
                    panel: Panel::Desktop,
                    ..
                },
                ..
            }
        )
    }

    fn reset(&mut self) -> bool {
        let changed =
            matches!(self.state, State::Active { .. }) || !matches!(self.mapping, Mapping::Idle);
        if changed {
            self.state = State::Ready;
            self.keys.clear();
            self.mapping = Mapping::Idle;
            self.viewport = Viewport::default();
        }
        changed
    }

    fn connect(&mut self, host: &HostData, clock: &crate::core::Clock) {
        if !matches!(self.state, State::Active { .. }) {
            self.mapping = Mapping::Idle;
            self.keys.clear();
            let (sender, updates) =
                session::start(host.client.clone(), self.poll(Vec::new()), clock.clone());
            self.state = State::Active {
                sender,
                updates,
                view: View::Connecting,
            };
        }
    }

    fn panel(&mut self, next: Panel) {
        if let State::Active {
            view: View::Connected { panel, .. },
            ..
        } = &mut self.state
        {
            *panel = next;
            self.mapping = Mapping::Idle;
            self.keys.clear();
            self.viewport.release();
            self.send(Input::Reset);
        }
    }

    fn save(&mut self) {
        self.mapping = Mapping::Idle;
        self.preferences_error = self
            .profile
            .save(self.settings.clone())
            .err()
            .map(|error| Problem::caused_by("Couldn’t save the desktop settings.", &error));
        self.keys.clear();
        self.send(Input::Reset);
    }

    fn record(&mut self, event: &InputEvent, escape: bool) -> bool {
        if escape {
            self.mapping = Mapping::Idle;
            return true;
        }
        let Some(chord) = input::Chord::shortcut(event) else {
            return false;
        };
        match self.mapping {
            Mapping::Source => self.mapping = Mapping::Target(chord),
            Mapping::Target(source) => {
                self.settings.bindings.retain(|(from, _)| *from != source);
                if source != chord {
                    self.settings.bindings.push((source, chord));
                }
                self.save();
            }
            Mapping::Idle => unreachable!("invariant: shortcut capture is in progress"),
        }
        true
    }

    fn clipboard(&mut self, ctx: &mut aqua::AppCtx<'_>, transfer: input::Clipboard) {
        match transfer {
            input::Clipboard::Fetch => self.send(Input::ReadClipboard),
            input::Clipboard::Send => match ctx.clipboard().get_text() {
                Ok(Some(text)) if text.len() <= 8192 => self.send(Input::WriteClipboard { text }),
                Ok(Some(_)) => self.clipboard_error(Problem::new("Clipboard text exceeds 8 KiB.")),
                Ok(None) => self.clipboard_error(Problem::new(
                    "Copy text on this computer before sending it.",
                )),
                Err(error) => self.clipboard_error(Problem::caused_by(
                    "Couldn’t read the local clipboard.",
                    &error,
                )),
            },
        }
    }

    fn clipboard_error(&mut self, problem: Problem) {
        self.panel(Panel::Settings {
            transfer_error: Some(problem),
        });
    }

    fn update(&mut self, shell: &mut Shell, ctx: &mut aqua::AppCtx<'_>) -> bool {
        let State::Active { updates, view, .. } = &mut self.state else {
            return false;
        };
        let delivery = updates.next();
        let support = match &delivery {
            Ok(Ok(session::Delivery::Image { .. })) if matches!(view, View::Connecting) => {
                Some(Support::Mac)
            }
            Ok(Err(session::Error::Host(Failure::Permissions | Failure::Busy))) => {
                Some(Support::Mac)
            }
            Ok(Err(session::Error::Host(Failure::Unsupported))) => Some(Support::Unsupported),
            Ok(Err(session::Error::Host(Failure::Disabled))) => Some(Support::MacSetupRequired),
            _ => None,
        };
        if let Some(support) = support {
            let host = shell
                .core
                .host_mut_if_instance(&self.profile.host, self.instance)
                .expect("invariant: desktop updates belong to the current live Forge");
            host.desktop = support;
        }
        match delivery {
            Ok(Ok(session::Delivery::Clipboard(text))) => {
                if let Err(error) = ctx.clipboard().set_text(text) {
                    self.clipboard_error(Problem::caused_by(
                        "Couldn’t update the local clipboard.",
                        &error,
                    ));
                }
            }
            Ok(Ok(session::Delivery::Image {
                width,
                height,
                patches,
            })) => {
                if let Err(problem) = view.apply(shell.images(), width, height, patches) {
                    self.state = State::Failed(problem);
                }
            }
            Ok(Err(error)) => {
                self.state = State::Failed(problem(&error));
            }
            Err(mpsc::error::TryRecvError::Empty) => return false,
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.state = State::Failed(Problem::new("The desktop connection closed."));
            }
        }
        true
    }

    fn poll(&self, events: Vec<Input>) -> Poll {
        Poll {
            capture: !matches!(
                self.state,
                State::Active {
                    view: View::Connected {
                        panel: Panel::Settings { .. },
                        ..
                    },
                    ..
                }
            ),
            quality: self.settings.quality,
            keyboard: self.settings.keyboard.mode(),
            mbps: self.settings.limit.mbps(),
            events,
        }
    }

    fn send(&mut self, event: Input) {
        if let State::Active { sender, .. } = &self.state
            && let Err(error) = sender.push(self.poll(vec![event]))
        {
            self.state = State::Failed(Problem::caused_by("Desktop input stopped.", &error));
        }
    }
}

fn problem(error: &session::Error) -> Problem {
    match error {
        session::Error::Host(Failure::Unsupported) => Problem::new(
            "This computer can run threads, but desktop sharing requires a Mac with Artisan Screen.",
        ),
        session::Error::Host(Failure::Disabled) => {
            Problem::new("Artisan Screen couldn’t start. Finish setup on the Mac, then try again.")
        }
        session::Error::Host(Failure::Permissions) => Problem::new(
            "On the Mac, open System Settings and allow Screen Recording and Accessibility for Artisan Screen under Privacy & Security.",
        ),
        session::Error::Host(Failure::PlusRequired) => Problem::new(
            "Remote desktop over ADR requires Plus. Connect directly to use remote desktop without a subscription.",
        ),
        session::Error::Host(reason) => Problem::new(reason.to_string()),
        session::Error::Connection(source) => {
            Problem::calling_forge("Couldn’t open the remote desktop.", source)
        }
        session::Error::Timeout(_) => Problem::caused_by(
            "The desktop stopped responding. Check the connection and try again.",
            error,
        ),
        session::Error::Invalid | session::Error::Image(_) => {
            Problem::caused_by("Couldn’t display the remote screen.", error)
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/shell/root/desktop.rs"]
mod tests;
