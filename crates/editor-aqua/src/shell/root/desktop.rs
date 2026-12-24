mod clipboard;
mod keys;
mod menus;
mod picture;
mod pointer;
mod touch;
mod typing;
mod view;
mod viewing;
mod viewport;
mod words;

pub(super) use keys::shortcut;

use super::computers;
use crate::core::{Core, ForgePath, HostData, HostId, HostInstance, Problem, Screen, SettingsPage};
use crate::shell::host::Shell;
use crate::ui::{popover::AnimatedPickerHost, theme::ArtisanTheme};
use aqua::prelude::{AquaWindowId, FrameReason, InputEvent, ObservedWindowState, WindowRequest};
use aqua::{AppCtx, UiApp};
use aqua_core::{HardwareKey, Key, KeyboardCapture, NamedKey, PointerEvent};
use aqua_ui::element::Element;
use artisan_api::desktop::{
    Failure, Keyboard, Preferences, Support,
    shared::{
        ControlCommand, DisplayId, EntryFailure, Event, HostPlatform, Modifiers, Place, Refusal,
    },
};
use editor_core::desktop::{Ended, Feed, Link, News, Order, Remote, Wish};
use std::{cell::Cell, num::NonZeroU32, rc::Rc, time::Duration};
use viewing::{Local, Menu, Reach, Shortcuts, Viewing};
use viewport::Zoom;

const SCREEN: &str = "desktop-screen";
const INSTALL: &str = "ae desktop install";
const INSTALL_OLDER: &str = "ae forge install-screen";

#[derive(Default)]
pub(super) struct Desktop {
    viewer: Option<Viewer>,
    popup: Option<(Menu, AnimatedPickerHost)>,
    capture: KeyboardCapture,
}

struct Viewer {
    host: HostId,
    route: (HostInstance, ForgePath),
    settings: Preferences,
    there: keys::Convention,
    state: State,
    action: Rc<Cell<Option<Action>>>,
    closed: Rc<Cell<bool>>,
    typed: Rc<Cell<bool>>,
}

enum State {
    Ready,
    Failed { problem: Problem, again: bool },
    Active(Box<Active>),
}

struct Active {
    remote: Remote,
    feed: Feed,
    phase: Phase,
}

enum Phase {
    Connecting(Option<Link>),
    AwaitingApproval {
        link: Link,
        seconds_left: Option<u16>,
    },
    Viewing(Box<Viewing>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Back,
    Connect,
    Cancel,
    CopyCommand,
    Open(Menu),
    Control(ControlCommand),
    Show(DisplayId),
    Zoom(Zoom),
    Magnify(f32),
    Combination(&'static [u16]),
    SecureAttention,
    Shortcuts(Shortcuts),
    Fetch,
    Send,
    Typing(bool),
    Soft(u16),
    Sticky(Modifiers),
    Submitted,
    Fullscreen(bool),
    Settings,
}

fn over(ui: &UiApp, at: aqua_core::Point) -> bool {
    let tree = ui.tree();
    std::iter::successors(aqua_ui::events::hit_test(tree, at), |node| {
        tree.get(*node).and_then(|record| record.parent)
    })
    .any(|node| {
        tree.get(node)
            .and_then(|record| record.debug_selector.as_deref())
            == Some(SCREEN)
    })
}

const fn pointing(event: &InputEvent) -> Option<&PointerEvent> {
    match event {
        InputEvent::PointerDown(pointer, _)
        | InputEvent::PointerUp(pointer, _)
        | InputEvent::PointerMove(pointer) => Some(pointer),
        InputEvent::PointerCancel { .. }
        | InputEvent::PointerLeft
        | InputEvent::Scroll { .. }
        | InputEvent::Gesture { .. }
        | InputEvent::KeyDown(_)
        | InputEvent::KeyUp(_)
        | InputEvent::ModifiersChanged(_)
        | InputEvent::TextInput { .. }
        | InputEvent::Ime(_)
        | InputEvent::ImeReplace { .. }
        | InputEvent::ImeSelect { .. }
        | InputEvent::Focused(_) => None,
    }
}

impl Desktop {
    fn sync(&mut self, core: &Core) {
        let Screen::RemoteDesktop { host } = core.workspace_screen() else {
            self.viewer = None;
            return;
        };
        let settings = &core.settings().preferences().remote_desktops;
        let Some(host) = core.host(host) else {
            if self
                .viewer
                .as_ref()
                .is_some_and(|viewer| viewer.host != *host)
            {
                self.viewer = None;
            }
            return;
        };
        match &mut self.viewer {
            Some(viewer) if viewer.host == host.id => viewer.keep_up(host, settings),
            Some(_) | None => self.viewer = Some(Viewer::new(host, settings)),
        }
    }

    fn viewing(&self) -> Option<&Viewing> {
        self.viewer.as_ref().and_then(Viewer::viewing)
    }

    pub(super) fn presenting(&self) -> bool {
        self.viewing().is_some()
    }

    pub(super) fn shown(&self, shell: &Shell) -> bool {
        self.presenting() && matches!(shell.core.screen(), Screen::RemoteDesktop { .. })
    }

    pub(super) fn takes_touches(&self, ui: &UiApp, at: aqua_core::Point) -> bool {
        self.viewing()
            .is_some_and(|viewing| viewing.menu.is_none() && over(ui, at))
    }

    pub(super) fn build(&mut self, shell: &Shell, window: &ObservedWindowState) -> Option<Element> {
        self.sync(&shell.core);
        if !matches!(shell.core.screen(), Screen::RemoteDesktop { .. }) {
            return None;
        }
        let viewer = self.viewer.as_mut()?;
        viewer.present(shell, window)
    }

    pub(super) fn page(&self, core: &Core, theme: &ArtisanTheme, width: f32) -> Option<Element> {
        let viewer = self.viewer.as_ref()?;
        let host = core.host(&viewer.host)?;
        let adr = view::AdrAccess::of(core.account().relay_quota());
        Some(view::page(theme, host, viewer, adr, width))
    }

    pub(super) fn dismiss(&mut self, ui: &mut UiApp, event: &InputEvent, now: f64) -> bool {
        let Some((_, popup)) = &mut self.popup else {
            return false;
        };
        if popup.is_closing() {
            return false;
        }
        match popup.request_dismissal(ui, event, now) {
            Ok(dismissed) => {
                if dismissed && let Some(viewer) = &self.viewer {
                    viewer.closed.set(true);
                }
                dismissed
            }
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not close the desktop menu");
                false
            }
        }
    }

    pub(super) fn captures(&self, ui: &UiApp, event: &InputEvent) -> bool {
        if keys::toggle(event) {
            return true;
        }
        let Some(viewing) = self.viewing().filter(|viewing| viewing.menu.is_none()) else {
            return false;
        };
        match event {
            InputEvent::PointerDown(pointer, _) => over(ui, pointer.position),
            InputEvent::PointerMove(pointer) | InputEvent::PointerUp(pointer, _) => {
                viewing.holds_pointer()
                    || viewing.holds_finger(pointer.contact)
                    || over(ui, pointer.position)
            }
            InputEvent::Scroll { at, .. } | InputEvent::Gesture { at, .. } => over(ui, *at),
            InputEvent::KeyDown(pressed) | InputEvent::KeyUp(pressed)
                if viewing.typing.is_some() =>
            {
                matches!(pressed.key, Key::Named(named) if !matches!(
                    named,
                    NamedKey::Backspace | NamedKey::Delete | NamedKey::Unidentified
                ))
            }
            InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_) => viewing.typing.is_none(),
            InputEvent::PointerCancel { .. }
            | InputEvent::PointerLeft
            | InputEvent::ModifiersChanged(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => false,
        }
    }

    pub(super) fn hardware_key(&mut self, ctx: &mut AppCtx<'_>, pressed: HardwareKey) -> bool {
        let Some(Viewer {
            state: State::Active(active),
            ..
        }) = &mut self.viewer
        else {
            return false;
        };
        let Phase::Viewing(viewing) = &mut active.phase else {
            return false;
        };
        if viewing.menu.is_some() || self.capture == KeyboardCapture::Released {
            return false;
        }
        let now = ctx.now().as_secs_f64();
        viewing.hardware(
            &mut Reach {
                remote: &active.remote,
                ctx,
                now,
            },
            pressed,
        )
    }

    pub(super) fn input(
        &mut self,
        shell: &mut Shell,
        ui: &UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
        event: &InputEvent,
        consumed: bool,
    ) -> Option<bool> {
        let core = &mut shell.core;
        if keys::toggle(event) {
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
        let escape = Viewing::leaves_with(event) && !consumed;
        if matches!(core.screen(), Screen::Computers) && escape {
            core.go_back();
            return Some(true);
        }
        if !matches!(core.screen(), Screen::RemoteDesktop { .. }) {
            return None;
        }
        let captured = self.captures(ui, event);
        let full = is_fullscreen(ctx, window);
        let viewer = self.viewer.as_mut()?;
        let State::Active(active) = &mut viewer.state else {
            return escape.then(|| {
                core.go_back();
                true
            });
        };
        let Phase::Viewing(viewing) = &mut active.phase else {
            return escape.then(|| viewer.reset());
        };
        let now = ctx.now().as_secs_f64();
        let mut reach = Reach {
            remote: &active.remote,
            ctx,
            now,
        };
        let mut changed = false;
        if viewer.typed.take() {
            viewing.typed(&mut reach);
        }
        let watched = matches!(
            event,
            InputEvent::Focused(_)
                | InputEvent::PointerLeft
                | InputEvent::PointerCancel { .. }
                | InputEvent::ModifiersChanged(_)
        );
        if captured || watched {
            changed = viewing.input(&mut reach, event);
        } else if let Some(pointer) = pointing(event)
            && matches!(viewing.local, Local::Mouse(_))
            && pointer.kind != aqua_core::PointerKind::Touch
        {
            viewing.local = Local::Away;
            changed = true;
        }
        changed |= viewing.uncover(event, full);
        self.schedule(ctx, window);
        Some(changed || !captured)
    }

    fn schedule(&self, ctx: &mut AppCtx<'_>, window: AquaWindowId) {
        let now = ctx.now().as_secs_f64();
        let deadlines = self.viewing().into_iter().flat_map(|viewing| {
            viewing
                .touch_deadline()
                .into_iter()
                .chain(viewing.note_deadline())
        });
        for deadline in deadlines {
            ctx.request_animation_deadline(
                window,
                ctx.now() + Duration::from_secs_f64((deadline - now).max(0.0)),
            );
        }
    }

    pub(super) fn animate(
        &mut self,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        let now = ctx.now().as_secs_f64();
        if let Some((_, popup)) = &mut self.popup {
            if let Err(error) = popup.advance(ui, now) {
                tracing::warn!(error = %diagnostics::chain(&error), "could not animate the desktop menu");
            }
            if !popup.is_open(ui) {
                self.popup = None;
            } else if popup.is_animating(ui) {
                ctx.request_frame(window, FrameReason::ANIMATION);
            }
        }
        let changed = if let Some(Viewer {
            state: State::Active(active),
            ..
        }) = &mut self.viewer
            && let Phase::Viewing(viewing) = &mut active.phase
        {
            viewing.expire(now)
                | viewing.tick(&mut Reach {
                    remote: &active.remote,
                    ctx,
                    now,
                })
        } else {
            false
        };
        self.schedule(ctx, window);
        changed
    }

    pub(super) fn mounted(
        &mut self,
        shell: &Shell,
        ui: &mut UiApp,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        let now = ctx.now().as_secs_f64();
        let wanted = self.viewer.as_ref().and_then(|viewer| {
            let viewing = viewer.viewing()?;
            let menu = viewing.menu?;
            let theme = shell.preferences.theme();
            let (content, mut options) = menus::build(menu, viewing, viewer, theme).into_parts();
            options.placement.align = aqua_ui::overlay::Align::Start;
            Some((menu, (content, options)))
        });
        match (self.popup.take(), wanted) {
            (Some((open, mut popup)), wanted)
                if wanted.as_ref().is_none_or(|(menu, _)| *menu != open) =>
            {
                if popup.is_open(ui) && wanted.is_none() {
                    if !popup.is_closing()
                        && let Err(error) = popup.begin_close(ui, now)
                    {
                        tracing::warn!(error = %diagnostics::chain(&error), "could not close the desktop menu");
                    }
                    self.popup = Some((open, popup));
                } else {
                    popup.dispose(ui);
                    self.open(ui, wanted, now);
                }
            }
            (Some((open, popup)), Some((_, (content, _)))) => {
                if let Err(error) = popup.refresh_content(ui, content) {
                    tracing::warn!(error = %diagnostics::chain(&error), "could not refresh the desktop menu");
                }
                self.popup = Some((open, popup));
            }
            (None, wanted) => self.open(ui, wanted, now),
            (Some(_), None) => unreachable!("invariant: a menu without content was closed above"),
        }
        if self.popup.is_some() {
            ctx.request_frame(window, FrameReason::ANIMATION);
        }
        if let Some(viewer) = &self.viewer {
            viewer.focus_typing(ui);
        }
        self.schedule(ctx, window);
    }

    fn open(
        &mut self,
        ui: &mut UiApp,
        wanted: Option<(Menu, (Element, aqua_ui::popup::PopupOptions))>,
        now: f64,
    ) {
        let Some((menu, (content, options))) = wanted else {
            return;
        };
        let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(menus::anchor(menu)));
        let Some(owner) = ui.tree().nodes_with_key(key).into_iter().next() else {
            tracing::debug!(?menu, "the desktop menu has no button to open from");
            return;
        };
        match AnimatedPickerHost::open_options(ui, owner, content, options, now) {
            Ok(popup) => self.popup = Some((menu, popup)),
            Err(error) => {
                tracing::warn!(error = %diagnostics::chain(&error), "could not open the desktop menu");
            }
        }
    }

    pub(super) fn take_events(
        &mut self,
        shell: &mut Shell,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) -> bool {
        self.sync(&shell.core);
        let changed = self.act(shell, ctx, window);
        let focused = ctx
            .window_state(window)
            .is_some_and(|state| state.focused && !state.occluded);
        let hold = focused
            && matches!(shell.core.screen(), Screen::RemoteDesktop { .. })
            && self.viewing().is_some_and(|viewing| {
                viewing.menu.is_none() && viewing.shortcuts == Shortcuts::There
            });
        let capture = if hold {
            KeyboardCapture::Held
        } else {
            KeyboardCapture::Released
        };
        if capture != self.capture {
            self.capture = capture;
            ctx.capture_keyboard(window, capture);
        }
        changed
    }

    fn act(&mut self, shell: &mut Shell, ctx: &mut AppCtx<'_>, window: AquaWindowId) -> bool {
        let Some(viewer) = self.viewer.as_mut() else {
            return false;
        };
        let mut changed = viewer.close_menu();
        let action = viewer.action.take();
        let shown = matches!(shell.core.screen(), Screen::RemoteDesktop { .. });
        if shown && action == Some(Action::Back) {
            viewer.leave_fullscreen(ctx, window);
            shell.core.go_back();
            return true;
        }
        let ready = shell.core.host(&viewer.host).is_some_and(HostData::is_live)
            && shell.core.network_available();
        let again = ready && matches!(viewer.state, State::Failed { again: true, .. });
        let connect = shown && ready && (again || action == Some(Action::Connect));
        if connect {
            let viewer = self
                .viewer
                .as_mut()
                .expect("invariant: the viewer that asked to connect is open");
            viewer.connect(&shell.core, ctx, window);
            return true;
        }
        if let Some(action) = action.filter(|_| shown) {
            viewer.perform(action, shell, ctx, window);
            changed = true;
        }
        let watching = shown
            && ctx
                .window_state(window)
                .is_none_or(|state| state.visible && !state.occluded);
        viewer.wish(watching);
        viewer.update(shell, ctx) | changed
    }
}

impl Phase {
    fn link(&self) -> Link {
        match self {
            Self::Connecting(link) => link
                .clone()
                .expect("invariant: a desktop session greets before it answers"),
            Self::AwaitingApproval { link, .. } => link.clone(),
            Self::Viewing(viewing) => viewing.link.clone(),
        }
    }
}

const fn convention(host: &HostData) -> keys::Convention {
    match (&host.desktop_place, host.desktop) {
        (Place::Here(there), _) if matches!(there.platform, HostPlatform::Macos) => {
            keys::Convention::Apple
        }
        (Place::Here(_), _) | (_, Support::Windows | Support::Wayland) => keys::Convention::Other,
        (
            Place::Unreported | Place::OnWindows { .. } | Place::Newer,
            Support::Mac | Support::MacSetupRequired | Support::Unsupported | Support::Unreported,
        ) => keys::Convention::Apple,
    }
}

fn is_fullscreen(ctx: &AppCtx<'_>, window: AquaWindowId) -> bool {
    ctx.window_state(window)
        .is_some_and(|state| state.fullscreen)
}

fn fullscreen(ctx: &mut AppCtx<'_>, window: AquaWindowId, full: bool) {
    if let Err(error) = ctx.request_window(WindowRequest::SetFullscreen(window, full)) {
        tracing::warn!(error = %diagnostics::chain(&error), "could not change full screen");
    }
}

fn learn(shell: &mut Shell, host: &HostId, ended: &Ended) {
    let support = match ended {
        Ended::Legacy(Failure::Permissions | Failure::Busy) => Support::Mac,
        Ended::Legacy(Failure::Unsupported) => Support::Unsupported,
        Ended::Legacy(Failure::Disabled)
        | Ended::Refused(Refusal::Entry(EntryFailure::ServiceMissing)) => Support::MacSetupRequired,
        Ended::Legacy(
            Failure::PlusRequired
            | Failure::Expired
            | Failure::Declined
            | Failure::ApprovalExpired
            | Failure::DesktopUnavailable
            | Failure::PortalUnavailable
            | Failure::Input
            | Failure::Capture,
        )
        | Ended::Refused(_)
        | Ended::Connection(_)
        | Ended::Silent
        | Ended::Protocol(_) => return,
    };
    remember(shell, host, support);
}

fn remember(shell: &mut Shell, host: &HostId, support: Support) {
    if let Some(host) = shell.core.host_mut(host)
        && !(support == Support::Mac && matches!(host.desktop, Support::Windows | Support::Wayland))
    {
        host.desktop = support;
    }
}

impl Viewer {
    fn new(host: &HostData, settings: &Preferences) -> Self {
        Self {
            host: host.id.clone(),
            route: (host.instance(), host.client.path()),
            settings: settings.clone(),
            there: convention(host),
            state: State::Ready,
            action: Rc::default(),
            closed: Rc::default(),
            typed: Rc::default(),
        }
    }

    fn keep_up(&mut self, host: &HostData, settings: &Preferences) {
        self.there = convention(host);
        let route = (host.instance(), host.client.path());
        if self.route != route {
            self.route = route;
            if let State::Active(active) = &self.state {
                active.remote.travel(host.client.clone());
            }
        }
        if self.settings == *settings {
            return;
        }
        let resized = self.settings.actual != settings.actual;
        self.settings.clone_from(settings);
        if let State::Active(active) = &mut self.state
            && let Phase::Viewing(viewing) = &mut active.phase
        {
            viewing.let_go(&active.remote);
            viewing.prefer(settings);
            if resized {
                viewing.viewport.zoom = if settings.actual {
                    Zoom::Actual
                } else {
                    Zoom::Fit
                };
            }
        }
    }

    fn viewing(&self) -> Option<&Viewing> {
        match &self.state {
            State::Active(active) => match &active.phase {
                Phase::Viewing(viewing) => Some(viewing),
                Phase::Connecting(_) | Phase::AwaitingApproval { .. } => None,
            },
            State::Ready | State::Failed { .. } => None,
        }
    }

    fn viewing_mut(&mut self) -> Option<(&Remote, &mut Viewing)> {
        match &mut self.state {
            State::Active(active) => match &mut active.phase {
                Phase::Viewing(viewing) => Some((&active.remote, viewing)),
                Phase::Connecting(_) | Phase::AwaitingApproval { .. } => None,
            },
            State::Ready | State::Failed { .. } => None,
        }
    }

    fn reset(&mut self) -> bool {
        let changed = matches!(self.state, State::Active(_));
        self.state = State::Ready;
        changed
    }

    fn close_menu(&mut self) -> bool {
        self.closed.take()
            && self
                .viewing_mut()
                .is_some_and(|(_, viewing)| viewing.menu.take().is_some())
    }

    fn desired(&self, watching: bool) -> Wish {
        let viewing = self.viewing();
        Wish {
            display: viewing.and_then(|viewing| viewing.chosen),
            quality: self.settings.quality,
            mbps: self.settings.limit.mbps().and_then(NonZeroU32::new),
            keyboard: match (self.there, self.settings.keyboard.mode()) {
                (keys::Convention::Other, Keyboard::Familiar) => Keyboard::Native,
                (keys::Convention::Apple | keys::Convention::Other, keyboard) => keyboard,
            },
            watching,
        }
    }

    fn wish(&self, watching: bool) {
        if let State::Active(active) = &self.state {
            active.remote.wish(self.desired(watching));
        }
    }

    fn connect(&mut self, core: &Core, ctx: &AppCtx<'_>, window: AquaWindowId) {
        if matches!(self.state, State::Active(_)) {
            return;
        }
        let host = core
            .host(&self.host)
            .expect("invariant: a live Forge was checked before connecting");
        let (remote, feed) = editor_core::desktop::connect(
            host.client.clone(),
            core.device_name().to_owned(),
            self.desired(true),
        );
        ctx.bind_mailbox(window, &feed.wake);
        self.state = State::Active(Box::new(Active {
            remote,
            feed,
            phase: Phase::Connecting(None),
        }));
    }

    fn leave_fullscreen(&self, ctx: &mut AppCtx<'_>, window: AquaWindowId) {
        if self.viewing().is_some() && is_fullscreen(ctx, window) {
            fullscreen(ctx, window, false);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive match from every control to what it does"
    )]
    fn perform(
        &mut self,
        action: Action,
        shell: &mut Shell,
        ctx: &mut AppCtx<'_>,
        window: AquaWindowId,
    ) {
        match action {
            Action::Back => {
                unreachable!("invariant: leaving the desktop was handled before other actions")
            }
            Action::Connect => return,
            Action::Cancel => {
                self.reset();
                return;
            }
            Action::CopyCommand => {
                let command = shell
                    .core
                    .host(&self.host)
                    .map_or(INSTALL, view::install_command);
                if let Err(error) = ctx.clipboard().set_text(command.to_owned()) {
                    shell
                        .failures
                        .copy(crate::shell::action_failure::CopySubject::Code, &error);
                }
                return;
            }
            Action::Settings => {
                shell
                    .core
                    .navigate(Screen::Settings(SettingsPage::RemoteDesktops));
                return;
            }
            Action::Fullscreen(full) => {
                fullscreen(ctx, window, full);
                return;
            }
            Action::Open(_)
            | Action::Control(_)
            | Action::Show(_)
            | Action::Zoom(_)
            | Action::Magnify(_)
            | Action::Combination(_)
            | Action::SecureAttention
            | Action::Shortcuts(_)
            | Action::Fetch
            | Action::Send
            | Action::Typing(_)
            | Action::Soft(_)
            | Action::Sticky(_)
            | Action::Submitted => {}
        }
        let Some((remote, viewing)) = self.viewing_mut() else {
            return;
        };
        let now = ctx.now().as_secs_f64();
        let mut reach = Reach { remote, ctx, now };
        match action {
            Action::Open(menu) => {
                viewing.let_go(remote);
                viewing.menu = Some(menu);
            }
            Action::Control(command) => remote.send(Order::Control(command)),
            Action::Show(display) => {
                viewing.let_go(remote);
                viewing.chosen = Some(display);
            }
            Action::Zoom(zoom) => viewing.viewport.zoom = zoom,
            Action::Magnify(ratio) => viewing.zoom(ratio),
            Action::Combination(usages) if viewing.accepts() => {
                viewing.combination(&mut reach, usages);
            }
            Action::SecureAttention if viewing.accepts() => {
                remote.send(Order::Input(Event::SecureAttention));
            }
            Action::Shortcuts(shortcuts) => {
                viewing.let_go(remote);
                viewing.shortcuts = shortcuts;
            }
            Action::Fetch => {
                viewing.clipboard.ask();
                remote.send(Order::ReadClipboard);
            }
            Action::Send => match viewing.clipboard.force(reach.ctx) {
                Ok(Some(clip)) => {
                    remote.send(Order::WriteClipboard(clip));
                    viewing.say("Sent to the computer’s clipboard.", now);
                }
                Ok(None) => {
                    viewing.say(
                        "Copy text or an image on this device before sending it.",
                        now,
                    );
                }
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "read the local clipboard");
                    viewing.say("Couldn’t read this device’s clipboard.", now);
                }
            },
            Action::Typing(open) => {
                viewing.typing = open.then(typing::Typing::new);
            }
            Action::Soft(usage) if viewing.accepts() => {
                let events = viewing
                    .typing
                    .as_mut()
                    .map_or_else(Vec::new, |typing| typing.press(usage));
                viewing.send_all(&mut reach, events);
            }
            Action::Submitted if viewing.accepts() => {
                let events = viewing
                    .typing
                    .as_mut()
                    .map_or_else(Vec::new, |typing| typing.named(NamedKey::Enter));
                viewing.send_all(&mut reach, events);
            }
            Action::Sticky(modifier) => {
                if let Some(typing) = &mut viewing.typing {
                    typing.toggle(modifier);
                }
            }
            Action::Combination(_)
            | Action::SecureAttention
            | Action::Soft(_)
            | Action::Submitted => {
                let words = words::holding(viewing.roster(), viewing.stage());
                viewing.say(format!("{words}."), now);
            }
            Action::Back
            | Action::Connect
            | Action::Cancel
            | Action::CopyCommand
            | Action::Settings
            | Action::Fullscreen(_) => {
                unreachable!("invariant: actions outside a session were handled above")
            }
        }
    }

    fn update(&mut self, shell: &mut Shell, ctx: &mut AppCtx<'_>) -> bool {
        let State::Active(active) = &mut self.state else {
            return false;
        };
        let now = ctx.now().as_secs_f64();
        let mut changed = false;
        for news in active.feed.take() {
            let ended = match (news, &mut active.phase) {
                (News::Ended(ended), phase) => {
                    let viewed = matches!(phase, Phase::Viewing(_));
                    learn(shell, &self.host, &ended);
                    Some((words::problem(&ended), viewed && words::recovers(&ended)))
                }
                (news, Phase::Viewing(viewing)) => {
                    match viewing.follow(news, shell.images(), ctx, now) {
                        Ok(moved) => {
                            changed |= moved;
                            None
                        }
                        Err(problem) => Some((problem, false)),
                    }
                }
                (News::Connected(link), phase) => {
                    *phase = Phase::Connecting(Some(link));
                    changed = true;
                    None
                }
                (News::AwaitingApproval { seconds_left }, phase) => {
                    *phase = Phase::AwaitingApproval {
                        link: phase.link(),
                        seconds_left,
                    };
                    changed = true;
                    None
                }
                (News::Status(status), phase) => {
                    let link = phase.link();
                    if matches!(link, Link::Legacy) {
                        remember(shell, &self.host, Support::Mac);
                    }
                    *phase = Phase::Viewing(Box::new(Viewing::new(
                        link,
                        *status,
                        &self.settings,
                        self.there,
                        now,
                    )));
                    changed = true;
                    None
                }
                (News::Interrupted, _) => None,
                (
                    News::Painted { .. }
                    | News::Filmed(_)
                    | News::Shape(_)
                    | News::Clipboard(_)
                    | News::Notices(_),
                    _,
                ) => unreachable!(
                    "invariant: {} reports its status before anything about its screen",
                    self.host.0
                ),
            };
            if let Some((problem, again)) = ended {
                self.state = State::Failed { problem, again };
                return true;
            }
        }
        changed
    }

    fn focus_typing(&self, ui: &mut UiApp) {
        if self
            .viewing()
            .is_some_and(|viewing| viewing.typing.is_some())
        {
            let key = aqua_ui::tree::hash_key(aqua_ui::element::Key::from(view::TYPING));
            if let Some(field) = ui.tree().nodes_with_key(key).into_iter().next()
                && ui.tree().focused() != Some(field)
            {
                ui.tree_mut().set_focused(Some(field));
            }
        }
    }
}
