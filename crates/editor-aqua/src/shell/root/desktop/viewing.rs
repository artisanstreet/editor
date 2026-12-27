use super::{
    clipboard::Clipboard,
    keys::{self, Convention, Keys, Transfer},
    picture::{self, Picture, Shapes},
    pointer::{Mouse, Scrolling},
    touch::{self, Spot, Step, Touch},
    typing::Typing,
    viewport::{Layout, Viewport, Zoom},
    words::{self, Hold},
};
use crate::core::Problem;
use aqua::images::ImageAssets;
use aqua_core::{HardwareKey, InputEvent, Key, NamedKey, Point, PointerKind, ScrollDelta};
use artisan_api::desktop::{
    LayoutKeys, Preferences, Touch as TouchPreference,
    shared::{
        At, Button, ButtonChange, Capability, Cursor, Display, DisplayId, Displays, Event, Extent,
        HostPlatform, KeyChange, Modifiers, Notice, Pen, Phase, Pressure, Roster, Stage,
    },
};
use editor_core::desktop::{Link, News, Order, Remote, Status};

const NOTE_SECONDS: f64 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Local {
    Away,
    Mouse(Point),
    Trackpad { x: f32, y: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Steady,
    Interrupted,
    AwaitingApproval,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Menu {
    Displays,
    People,
    Keys,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shortcuts {
    There,
    Here,
}

pub(super) struct Note {
    pub(super) words: String,
    until: f64,
}

struct Stroke {
    contact: u64,
    at: At,
    pen: Pen,
}

pub(super) struct Viewing {
    pub(super) link: Link,
    pub(super) status: Status,
    pub(super) displays: Option<Displays>,
    pub(super) chosen: Option<DisplayId>,
    pub(super) picture: Option<Picture>,
    pub(super) shapes: Shapes,
    pub(super) viewport: Viewport,
    pub(super) local: Local,
    pub(super) line: Line,
    pub(super) menu: Option<Menu>,
    pub(super) note: Option<Note>,
    pub(super) typing: Option<Typing>,
    pub(super) shortcuts: Shortcuts,
    pub(super) clipboard: Clipboard,
    pub(super) keys: Keys,
    pub(super) toolbar_shown: bool,
    pub(super) full: bool,
    mouse: Mouse,
    stroke: Option<Stroke>,
    touch: Touch,
    fingers: Scrolling,
    pan: Option<Point>,
    pinch: Option<Point>,
    style: keys::Style,
    touching: TouchPreference,
    there: Convention,
}

pub(super) struct Reach<'a, 'b> {
    pub(super) remote: &'a Remote,
    pub(super) ctx: &'a mut aqua::AppCtx<'b>,
    pub(super) now: f64,
}

impl Viewing {
    pub(super) fn new(
        link: Link,
        status: Status,
        preferences: &Preferences,
        there: Convention,
        now: f64,
    ) -> Self {
        let zoom = if preferences.actual {
            Zoom::Actual
        } else {
            Zoom::Fit
        };
        let displays = status.displays.clone();
        let mut viewing = Self {
            link,
            status,
            displays,
            chosen: None,
            picture: None,
            shapes: Shapes::default(),
            viewport: Viewport::new(zoom),
            local: Local::Away,
            line: Line::Steady,
            menu: None,
            note: None,
            typing: None,
            shortcuts: Shortcuts::There,
            clipboard: Clipboard::default(),
            keys: Keys::new(Convention::here()),
            toolbar_shown: false,
            full: false,
            mouse: Mouse::default(),
            stroke: None,
            touch: Touch::default(),
            fingers: Scrolling::default(),
            pan: None,
            pinch: None,
            style: keys::Style::Native,
            touching: preferences.touch,
            there,
        };
        viewing.prefer(preferences);
        viewing.announce(now);
        viewing
    }

    pub(super) fn prefer(&mut self, preferences: &Preferences) {
        let here = Convention::here();
        self.style = match (&self.link, preferences.keyboard) {
            (Link::Legacy, LayoutKeys::Familiar) if self.there == Convention::Other => {
                keys::Style::Native
            }
            (Link::Legacy, LayoutKeys::Familiar) => keys::Style::MappedByHost,
            (Link::Legacy | Link::Shared(_), keyboard) => {
                keys::Style::of(keyboard, &preferences.bindings, here, self.there())
            }
        };
        self.touching = preferences.touch;
        self.keys.clear();
    }

    pub(super) fn there(&self) -> Convention {
        match &self.link {
            Link::Shared(host) if host.platform == HostPlatform::Macos => Convention::Apple,
            Link::Legacy => self.there,
            Link::Shared(_) => Convention::Other,
        }
    }

    pub(super) fn can(&self, capability: Capability) -> bool {
        match &self.link {
            Link::Shared(host) => host.capabilities.contains(&capability),
            Link::Legacy => capability == Capability::ClipboardText,
        }
    }

    pub(super) const fn roster(&self) -> &Roster {
        &self.status.roster
    }

    pub(super) const fn stage(&self) -> Stage {
        self.status.stage
    }

    pub(super) fn display(&self) -> Option<&Display> {
        let displays = self.displays.as_ref()?;
        let shown = self.picture.as_ref().map(|picture| picture.display);
        self.chosen
            .or(shown)
            .and_then(|id| displays.find(id))
            .or_else(|| Some(displays.primary()))
    }

    fn layout(&self) -> Option<(DisplayId, Extent, Layout)> {
        let picture = self.picture.as_ref()?;
        Some((
            picture.display,
            picture.extent,
            self.viewport.layout(picture.extent),
        ))
    }

    pub(super) fn say(&mut self, words: impl Into<String>, now: f64) {
        self.note = Some(Note {
            words: words.into(),
            until: now + NOTE_SECONDS,
        });
    }

    fn announce(&mut self, now: f64) {
        if self.stage().controllable()
            && let Some(message) = words::stage(self.stage())
        {
            self.say(format!("{}.", message.title), now);
        }
    }

    pub(super) fn accepts(&self) -> bool {
        self.line == Line::Steady && self.stage().controllable() && Hold::of(self.roster()).yields()
    }

    fn release_input(&mut self) {
        self.keys.clear();
        self.mouse.release();
        self.touch.cancel();
        self.stroke = None;
        self.pan = None;
    }

    pub(super) fn let_go(&mut self, remote: &Remote) {
        self.release_input();
        if self.line == Line::Steady {
            remote.send(Order::Input(Event::ReleaseAll));
        }
    }

    pub(super) fn follow(
        &mut self,
        news: News,
        assets: &ImageAssets,
        ctx: &mut aqua::AppCtx<'_>,
        now: f64,
    ) -> Result<bool, Problem> {
        match news {
            News::Connected(link) => self.link = link,
            News::AwaitingApproval { .. } => self.line = Line::AwaitingApproval,
            News::Status(status) => {
                let resumed = std::mem::replace(&mut self.line, Line::Steady) != Line::Steady;
                if let Some(displays) = &status.displays {
                    self.chosen = self
                        .chosen
                        .filter(|chosen| displays.find(*chosen).is_some());
                    self.displays = Some(displays.clone());
                }
                let echoed = self.accepts()
                    && matches!(
                        (self.status.cursor, status.cursor),
                        (Cursor::Shown { shape: before, .. }, Cursor::Shown { shape: after, .. })
                            if before == after
                    );
                let changed = resumed
                    || self.status.stage != status.stage
                    || self.status.roster != status.roster
                    || status.displays.is_some()
                    || (!echoed && self.status.cursor != status.cursor);
                let entered = self.status.stage != status.stage;
                self.status = *status;
                if entered {
                    self.announce(now);
                }
                return Ok(changed);
            }
            News::Interrupted => {
                self.line = Line::Interrupted;
                self.release_input();
            }
            News::Painted {
                display,
                extent,
                patches,
            } => {
                picture::paint(&mut self.picture, assets, display, extent, patches)?;
            }
            News::Filmed(film) => return picture::film(&mut self.picture, assets, film),
            News::Shape(shape) => self.shapes.learn(assets, shape)?,
            News::Clipboard(clip) => match self.clipboard.receive(ctx, clip) {
                Ok(true) => self.say("Copied to this device’s clipboard.", now),
                Ok(false) => {}
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "keep the remote clipboard");
                    self.say("Couldn’t put it on this device’s clipboard.", now);
                }
            },
            News::Notices(notices) => {
                let asked = self.clipboard.asked();
                for notice in notices {
                    let quiet = matches!(notice, Notice::Clipboard(_)) && !asked;
                    if !quiet {
                        let words = words::notice(notice, &self.status.roster);
                        self.say(words, now);
                    }
                }
            }
            News::Ended(_) => unreachable!("invariant: the viewer handles the end of a session"),
        }
        Ok(true)
    }

    fn send(&mut self, reach: &mut Reach<'_, '_>, event: Event) {
        match keys::transfer(&event, self.there()) {
            Some(Transfer::Paste) => match self.clipboard.offer(reach.ctx) {
                Ok(Some(clip)) => reach.remote.send(Order::WriteClipboard(clip)),
                Ok(None) => {}
                Err(error) => {
                    tracing::info!(error = %diagnostics::chain(&error), "read the local clipboard");
                }
            },
            Some(Transfer::Copy) => {
                reach.remote.send(Order::Input(event));
                self.clipboard.copied(reach.ctx);
                reach.remote.send(Order::ReadClipboard);
                return;
            }
            None => {}
        }
        reach.remote.send(Order::Input(event));
    }

    pub(super) fn send_all(
        &mut self,
        reach: &mut Reach<'_, '_>,
        events: impl IntoIterator<Item = Event>,
    ) {
        for event in events {
            self.send(reach, event);
        }
    }

    fn turned_away(&mut self, event: &InputEvent, now: f64) -> bool {
        let tried = matches!(
            event,
            InputEvent::PointerDown(..) | InputEvent::KeyDown(_) | InputEvent::TextInput { .. }
        );
        if !tried || self.line != Line::Steady {
            return false;
        }
        let words = if let Some(message) = words::stage(self.stage())
            && !self.stage().controllable()
        {
            message.detail.unwrap_or(message.title)
        } else {
            format!(
                "{}. Open the control menu to ask for it or take it.",
                words::holding(self.roster(), self.stage())
            )
        };
        self.say(words, now);
        true
    }

    fn pointer_modifiers(&self) -> Modifiers {
        let held = self.keys.on_pointer(&self.style);
        self.typing
            .as_ref()
            .map_or(held, |typing| held.with(typing.sticky))
    }

    const fn touch_style(&self, native: bool) -> touch::Style {
        match (self.touching, native) {
            (TouchPreference::Trackpad, _) => touch::Style::Trackpad,
            (TouchPreference::Direct, true) => touch::Style::Contacts,
            (TouchPreference::Direct, false) => touch::Style::Clicks,
        }
    }

    pub(super) fn holds_pointer(&self) -> bool {
        self.mouse.dragging() || self.pan.is_some()
    }

    pub(super) fn holds_contact(&self, contact: u64) -> bool {
        self.touch.holds(contact)
            || self
                .stroke
                .as_ref()
                .is_some_and(|stroke| stroke.contact == contact)
    }

    pub(super) fn uncover(&mut self, event: &InputEvent, full: bool) -> bool {
        const EDGE: f32 = 3.0;
        const BAR: f32 = 56.0;
        let (InputEvent::PointerMove(pointer) | InputEvent::PointerDown(pointer, _)) = event else {
            return false;
        };
        let reach = if self.toolbar_shown { BAR } else { EDGE };
        let shown =
            full && (self.menu.is_some() || pointer.position.y <= self.viewport.origin.y + reach);
        std::mem::replace(&mut self.toolbar_shown, shown) != shown
    }

    pub(super) fn touch_deadline(&self) -> Option<f64> {
        self.touch.deadline()
    }

    pub(super) fn expire(&mut self, now: f64) -> bool {
        self.note.take_if(|note| now >= note.until).is_some()
    }

    pub(super) fn note_deadline(&self) -> Option<f64> {
        self.note.as_ref().map(|note| note.until)
    }

    pub(super) fn tick(&mut self, reach: &mut Reach<'_, '_>) -> bool {
        let style = self.touch_style(self.can(Capability::Touch));
        let steps = self.touch.tick(style, reach.now);
        self.steps(reach, steps)
    }

    pub(super) fn hardware(&mut self, reach: &mut Reach<'_, '_>, pressed: HardwareKey) -> bool {
        if !self.accepts() {
            return false;
        }
        if self.typing.is_some() && !self.keys.commands(pressed) {
            return false;
        }
        let events = self.keys.hardware(pressed, &self.style);
        self.send_all(reach, events);
        false
    }

    pub(super) fn input(&mut self, reach: &mut Reach<'_, '_>, event: &InputEvent) -> bool {
        match event {
            InputEvent::Focused(false) => {
                self.let_go(reach.remote);
                return false;
            }
            InputEvent::PointerLeft => {
                if matches!(self.local, Local::Mouse(_)) {
                    self.local = Local::Away;
                }
                return true;
            }
            InputEvent::Gesture {
                at,
                phase,
                gesture: aqua_core::Gesture::Magnify { ratio },
            } => return self.pinched(*at, *phase, *ratio),
            InputEvent::PointerCancel { contact } => return self.cancel_contact(reach, *contact),
            InputEvent::PointerMove(pointer) if pointer.kind != PointerKind::Touch => {
                self.local = Local::Mouse(pointer.position);
            }
            InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::Scroll { .. }
            | InputEvent::Gesture { .. }
            | InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::ModifiersChanged(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(true) => {}
        }
        if self.pans(event) {
            return true;
        }
        if let InputEvent::PointerDown(pointer, _)
        | InputEvent::PointerUp(pointer, _)
        | InputEvent::PointerMove(pointer) = event
            && pointer.kind == PointerKind::Touch
        {
            return self.finger(reach, event, pointer.contact, pointer.position);
        }
        if !self.accepts() {
            self.turned_away(event, reach.now);
            return true;
        }
        match event {
            InputEvent::PointerDown(pointer, _)
            | InputEvent::PointerUp(pointer, _)
            | InputEvent::PointerMove(pointer)
                if pointer.kind == PointerKind::Pen && self.can(Capability::Pen) =>
            {
                self.pen(reach, event, pointer);
                return true;
            }
            InputEvent::KeyDown(_)
            | InputEvent::KeyUp(_)
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_) => {
                self.key(reach, event);
                return false;
            }
            InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::PointerMove(_)
            | InputEvent::Scroll { .. }
            | InputEvent::PointerCancel { .. } => {}
            InputEvent::PointerLeft
            | InputEvent::Gesture { .. }
            | InputEvent::ModifiersChanged(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. }
            | InputEvent::Focused(_) => return false,
        }
        self.point(reach, event)
    }

    fn cancel_contact(&mut self, reach: &mut Reach<'_, '_>, contact: u64) -> bool {
        if let Some(Stroke { at, pen, .. }) =
            self.stroke.take_if(|stroke| stroke.contact == contact)
        {
            self.send(
                reach,
                Event::Pen {
                    at,
                    phase: Phase::Cancel,
                    pen,
                },
            );
            return true;
        }
        if self.touch.holds(contact) {
            let style = self.touch_style(self.can(Capability::Touch));
            let steps = self.touch.interrupt(style);
            return self.steps(reach, steps);
        }
        self.pan = None;
        if self.mouse.dragging() {
            self.let_go(reach.remote);
            return true;
        }
        false
    }

    fn point(&mut self, reach: &mut Reach<'_, '_>, event: &InputEvent) -> bool {
        let Some((display, _, layout)) = self.layout() else {
            return false;
        };
        let modifiers = self.pointer_modifiers();
        let sent = self.mouse.event(
            event,
            |at| layout.within(display, at),
            |at| layout.nearest(display, at),
            modifiers,
            reach.now,
        );
        if matches!(event, InputEvent::PointerUp(..))
            && let Some(typing) = &mut self.typing
        {
            typing.spend();
        }
        if let Some(event) = sent {
            self.send(reach, event);
        }
        !matches!(event, InputEvent::Scroll { .. })
    }

    pub(super) fn pinched(&mut self, at: Point, phase: aqua_core::Phase, ratio: f32) -> bool {
        use aqua_core::Phase::{Began, Cancelled, Changed, Ended};
        let from = self.pinch.unwrap_or(at);
        self.pinch = match phase {
            Began | Changed => Some(at),
            Ended | Cancelled => None,
        };
        let Some((_, extent, _)) = self.layout() else {
            return false;
        };
        self.viewport.magnify(extent, ratio, from);
        self.viewport.pan(extent, (at.x - from.x, at.y - from.y));
        true
    }

    fn pans(&mut self, event: &InputEvent) -> bool {
        use aqua_core::PointerButton::Middle;
        let Some((_, extent, _)) = self.layout() else {
            return false;
        };
        match event {
            InputEvent::PointerDown(pointer, Middle) if self.viewport.zoom != Zoom::Fit => {
                self.pan = Some(pointer.position);
                true
            }
            InputEvent::PointerMove(pointer) => {
                let Some(last) = self.pan.as_mut() else {
                    return false;
                };
                let from = std::mem::replace(last, pointer.position);
                self.viewport.pan(
                    extent,
                    (pointer.position.x - from.x, pointer.position.y - from.y),
                );
                true
            }
            InputEvent::PointerUp(_, Middle) => self.pan.take().is_some(),
            InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::PointerCancel { .. }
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
            | InputEvent::Focused(_) => false,
        }
    }

    fn key(&mut self, reach: &mut Reach<'_, '_>, event: &InputEvent) {
        let events = match (&mut self.typing, event) {
            (Some(typing), InputEvent::KeyDown(pressed)) => match pressed.key {
                Key::Named(named) => typing.named(named),
                Key::Char(_) => Vec::new(),
            },
            (Some(_), _) => Vec::new(),
            (None, _) if self.shortcuts == Shortcuts::Here => self.keys.plain(event, &self.style),
            (None, _) => self.keys.text(event, &self.style),
        };
        self.send_all(reach, events);
    }

    pub(super) fn typed(&mut self, reach: &mut Reach<'_, '_>) {
        let accepts = self.accepts();
        let Some(typing) = &mut self.typing else {
            return;
        };
        let events = typing.changed();
        if accepts {
            self.send_all(reach, events);
        }
    }

    fn pen(
        &mut self,
        reach: &mut Reach<'_, '_>,
        event: &InputEvent,
        pointer: &aqua_core::PointerEvent,
    ) {
        use aqua_core::PointerButton::{Extra, Primary, Secondary};

        let Some((display, _, layout)) = self.layout() else {
            return;
        };
        let contact = pointer.contact;
        let (phase, eraser) = match (&self.stroke, event) {
            (None, InputEvent::PointerDown(_, Primary)) => (Phase::Down, false),
            (None, InputEvent::PointerDown(_, Extra(5))) => (Phase::Down, true),
            (Some(stroke), InputEvent::PointerUp(_, Primary | Extra(5)))
                if stroke.contact == contact =>
            {
                (Phase::Up, stroke.pen.eraser)
            }
            (
                Some(stroke),
                InputEvent::PointerMove(_)
                | InputEvent::PointerDown(_, Secondary)
                | InputEvent::PointerUp(_, Secondary),
            ) if stroke.contact == contact => (Phase::Move, stroke.pen.eraser),
            (None, InputEvent::PointerMove(_)) if pointer.buttons == 0 => (Phase::Hover, false),
            _ => return,
        };
        let at = match phase {
            Phase::Down | Phase::Hover => match layout.within(display, pointer.position) {
                Some(at) => at,
                None => return,
            },
            Phase::Move | Phase::Up | Phase::Cancel => layout.nearest(display, pointer.position),
        };
        let tilt = pointer.detail.tilt.reported();
        let pressure = pointer.detail.pressure.reported().map_or(
            if pointer.buttons == 0 { 0.0 } else { 0.5 },
            aqua_core::Pressure::get,
        );
        let pen = Pen {
            pressure: level(pressure),
            tilt_x: tilt.map_or(0, |tilt| degrees(tilt.x_degrees())),
            tilt_y: tilt.map_or(0, |tilt| degrees(tilt.y_degrees())),
            eraser,
            barrel: pointer.buttons & 2 != 0,
        };
        self.stroke =
            matches!(phase, Phase::Down | Phase::Move).then_some(Stroke { contact, at, pen });
        self.send(reach, Event::Pen { at, phase, pen });
    }

    fn finger(
        &mut self,
        reach: &mut Reach<'_, '_>,
        event: &InputEvent,
        contact: u64,
        at: Point,
    ) -> bool {
        let style = self.touch_style(self.can(Capability::Touch));
        if style == touch::Style::Trackpad {
            if !matches!(self.local, Local::Trackpad { .. })
                && let Some((_, _, layout)) = self.layout()
            {
                let (x, y) = layout.at_page(self.viewport.center());
                self.local = Local::Trackpad { x, y };
            }
        } else {
            self.local = Local::Away;
        }
        let steps = if matches!(event, InputEvent::PointerDown(..)) {
            let layout = self.layout();
            let inside = |at| {
                layout
                    .as_ref()
                    .is_some_and(|(display, _, layout)| layout.within(*display, at).is_some())
            };
            self.touch.down(style, contact, at, inside, reach.now)
        } else if matches!(event, InputEvent::PointerUp(..)) {
            self.touch.up(style, contact, at, reach.now)
        } else {
            self.touch.moved(style, contact, at, reach.now)
        };
        if !self.accepts() && self.turned_away(event, reach.now) {
            self.steps(reach, steps);
            return true;
        }
        self.steps(reach, steps)
    }

    fn steps(&mut self, reach: &mut Reach<'_, '_>, steps: Vec<Step>) -> bool {
        let changed = !steps.is_empty();
        for step in steps {
            self.step(reach, step);
        }
        changed
    }

    fn spot(&self, spot: Spot) -> Option<At> {
        let (display, extent, layout) = self.layout()?;
        Some(match (spot, self.local) {
            (Spot::Finger(at), _) => layout.nearest(display, at),
            (Spot::Pointer, Local::Trackpad { x, y }) => At {
                display,
                x: crate::measure::saturate(x),
                y: crate::measure::saturate(y),
            }
            .within(extent),
            (Spot::Pointer, Local::Away | Local::Mouse(_)) => {
                layout.nearest(display, self.viewport.center())
            }
        })
    }

    fn step(&mut self, reach: &mut Reach<'_, '_>, step: Step) {
        let Some((display, extent, layout)) = self.layout() else {
            return;
        };
        let accepts = self.accepts();
        let events = match step {
            Step::Magnify { around, ratio } => {
                self.viewport.magnify(extent, ratio, around);
                Vec::new()
            }
            Step::Pan { x, y } => {
                self.viewport.pan(extent, (x, y));
                Vec::new()
            }
            Step::Nudge { x, y } => {
                let Local::Trackpad {
                    x: from_x,
                    y: from_y,
                } = self.local
                else {
                    return;
                };
                let limit = |value: f32, length: u32| {
                    value.clamp(0.0, crate::measure::exact(length.saturating_sub(1)))
                };
                let next = (
                    limit(from_x + x / layout.scale, extent.width),
                    limit(from_y + y / layout.scale, extent.height),
                );
                self.local = Local::Trackpad {
                    x: next.0,
                    y: next.1,
                };
                self.viewport.reveal(extent, layout.on_page(next));
                self.spot(Spot::Pointer)
                    .map(|at| Event::Move { at })
                    .into_iter()
                    .collect()
            }
            Step::Move(at) => vec![Event::Move {
                at: layout.nearest(display, at),
            }],
            Step::Contact { at, phase } => vec![Event::Touch {
                contact: 0,
                at: layout.nearest(display, at),
                phase,
            }],
            Step::Wheel { spot, x, y } => {
                let modifiers = self.pointer_modifiers();
                self.spot(spot)
                    .and_then(|at| {
                        self.fingers
                            .wheel(ScrollDelta::Pixels {
                                x: x / layout.scale,
                                y: y / layout.scale,
                            })
                            .map(|by| Event::Wheel { at, by, modifiers })
                    })
                    .into_iter()
                    .collect()
            }
            Step::Button {
                spot,
                button,
                change,
            } => self.press(spot, button, change),
        };
        if accepts {
            self.send_all(reach, events);
        }
    }

    fn press(&mut self, spot: Spot, button: Button, change: ButtonChange) -> Vec<Event> {
        let modifiers = self.pointer_modifiers();
        let Some(at) = self.spot(spot) else {
            return Vec::new();
        };
        let pressed = Event::Button {
            at,
            button,
            change,
            modifiers,
        };
        match change {
            ButtonChange::Down { .. } => vec![Event::Move { at }, pressed],
            ButtonChange::Up => {
                if let Some(typing) = &mut self.typing {
                    typing.spend();
                }
                vec![pressed]
            }
        }
    }

    pub(super) fn zoom(&mut self, ratio: f32) {
        if let Some((_, extent, _)) = self.layout() {
            let around = match self.local {
                Local::Trackpad { x, y } => self.viewport.layout(extent).on_page((x, y)),
                Local::Away | Local::Mouse(_) => self.viewport.center(),
            };
            self.viewport.magnify(extent, ratio, around);
        }
    }

    pub(super) fn draws_pointer(&self) -> bool {
        self.accepts()
            && match self.status.cursor {
                Cursor::Hidden => matches!(self.link, Link::Shared(_)),
                Cursor::Shown { shape, .. } => self.shapes.knows(shape),
            }
    }

    pub(super) fn pointer(&self) -> Option<aqua_ui::element::Element> {
        let Cursor::Shown { at, shape } = self.status.cursor else {
            return None;
        };
        let (display, _, layout) = self.layout()?;
        let density = self
            .displays
            .as_ref()
            .and_then(|displays| displays.find(display))
            .map_or(1.0, |display| f32::from(display.scale.percent()) / 100.0);
        let scale = layout.scale.max(density.recip());
        let tip = match self.local {
            Local::Mouse(at) if self.accepts() => {
                layout.within(display, at)?;
                Point::new(at.x - self.viewport.origin.x, at.y - self.viewport.origin.y)
            }
            Local::Trackpad { x, y } if self.accepts() => layout.local((x, y)),
            Local::Away | Local::Mouse(_) | Local::Trackpad { .. } => {
                if at.display != display {
                    return None;
                }
                layout.local((crate::measure::exact(at.x), crate::measure::exact(at.y)))
            }
        };
        self.shapes.element(shape, tip, scale)
    }

    pub(super) fn combination(&mut self, reach: &mut Reach<'_, '_>, usages: &[u16]) {
        let press = |change| {
            move |usage: &u16| Event::Key {
                key: (*usage)
                    .try_into()
                    .expect("invariant: menu shortcuts use keyboard keys"),
                change,
                modifiers: Modifiers::NONE,
            }
        };
        let events = usages
            .iter()
            .map(press(KeyChange::Down))
            .chain(usages.iter().rev().map(press(KeyChange::Up)))
            .collect::<Vec<_>>();
        self.send_all(reach, events);
    }

    pub(super) const fn leaves_with(event: &InputEvent) -> bool {
        matches!(
            event,
            InputEvent::KeyDown(aqua_core::KeyEvent {
                key: Key::Named(NamedKey::Escape),
                repeat: false,
                ..
            })
        )
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a pen pressure from 0 to 1 becomes a whole number from 0 to 1024"
)]
fn level(pressure: f32) -> Pressure {
    Pressure::try_from((pressure.clamp(0.0, 1.0) * 1024.0).round() as u16)
        .expect("invariant: a clamped pen pressure is at most 1024")
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "pen tilt is between -90 and 90 degrees"
)]
const fn degrees(tilt: f32) -> i8 {
    tilt.clamp(-90.0, 90.0) as i8
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/viewing.rs"]
mod tests;
