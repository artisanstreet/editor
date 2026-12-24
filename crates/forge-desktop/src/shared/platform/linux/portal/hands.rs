use crate::shared::{
    Action,
    keys::evdev,
    platform::linux::{
        compositor::{
            keyboard::Keyboard,
            layout::Spot,
            wire::input::{button_code, read_keymap},
        },
        typing::chords,
    },
};
use artisan_api::desktop::shared::{ButtonChange, InputFailure, KeyChange, Obstacle, Phase, Wheel};
use futures::StreamExt as _;
use reis::{
    ei::{self, button::ButtonState, handshake::ContextType, keyboard::KeyState},
    event::{Connection, Device, DeviceCapability, EiEvent},
};
use std::{
    fs::File,
    io,
    os::{fd::OwnedFd, unix::net::UnixStream},
};
use tokio::sync::{mpsc, oneshot, watch};

const NAME: &str = "Artisan Remote Desktop";
const TEXT_PART: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum HandsError {
    #[error("start the input thread")]
    Start(#[source] io::Error),
    #[error("open the input connection")]
    Open(#[source] io::Error),
    #[error("exchange input with the compositor")]
    Exchange(#[from] reis::Error),
    #[error("send input to the compositor")]
    Send(#[source] rustix::io::Errno),
}

struct Blow {
    action: Action,
    spot: Option<Spot>,
    reply: oneshot::Sender<Result<(), InputFailure>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Hands {
    blows: mpsc::UnboundedSender<Blow>,
    outgrown: watch::Receiver<bool>,
}

struct Tool {
    device: Device,
    ready: bool,
}

struct Workshop {
    connection: Connection,
    tools: Vec<Tool>,
    sequence: u32,
    keyboard: Option<Keyboard>,
    aimed: Option<Device>,
    rested: Option<Spot>,
    outgrown: watch::Sender<bool>,
    started: tokio::time::Instant,
}

pub(crate) fn parts(text: &str, limit: usize) -> Vec<&str> {
    let mut rest = text;
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let end = rest.floor_char_boundary(limit.min(rest.len()));
        let (part, after) = rest.split_at(end);
        parts.push(part);
        rest = after;
    }
    parts
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    fn middle(self) -> Spot {
        Spot {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }

    fn holds(self, spot: Spot) -> bool {
        (self.x..self.x + self.width).contains(&spot.x)
            && (self.y..self.y + self.height).contains(&spot.y)
    }
}

fn shared_middle(from: (f64, f64), to: (f64, f64)) -> Option<f64> {
    let start = from.0.max(to.0);
    let end = (from.0 + from.1).min(to.0 + to.1);
    (start < end).then_some(f64::midpoint(start, end))
}

pub(crate) fn crossing(areas: &[Area], from: Spot, to: Spot) -> Vec<Spot> {
    let area = |spot| areas.iter().copied().find(|area| area.holds(spot));
    let (Some(old), Some(new)) = (area(from), area(to)) else {
        return Vec::new();
    };
    if old == new {
        return Vec::new();
    }
    if let Some(y) = shared_middle((old.y, old.height), (new.y, new.height)) {
        return vec![Spot { x: from.x, y }, Spot { x: to.x, y }];
    }
    shared_middle((old.x, old.width), (new.x, new.width)).map_or_else(Vec::new, |x| {
        vec![Spot { x, y: from.y }, Spot { x, y: to.y }]
    })
}

fn areas(device: &Device) -> impl Iterator<Item = Area> + '_ {
    device.regions().iter().map(|region| Area {
        x: f64::from(region.x),
        y: f64::from(region.y),
        width: f64::from(region.width),
        height: f64::from(region.height),
    })
}

fn inside(device: &Device, spot: Spot) -> bool {
    device.regions().is_empty() || areas(device).any(|area| area.holds(spot))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "libei positions are single precision"
)]
const fn narrow(spot: Spot) -> (f32, f32) {
    (spot.x as f32, spot.y as f32)
}

impl Workshop {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only a receiver gets the other events"
    )]
    fn follow(&mut self, event: EiEvent) {
        match event {
            EiEvent::SeatAdded(added) => {
                added.seat.bind_capabilities(
                    DeviceCapability::Pointer
                        | DeviceCapability::PointerAbsolute
                        | DeviceCapability::Keyboard
                        | DeviceCapability::Touch
                        | DeviceCapability::Scroll
                        | DeviceCapability::Button
                        | DeviceCapability::Text,
                );
            }
            EiEvent::DeviceAdded(added) => {
                tracing::debug!(
                    device = added.device.name(),
                    regions = ?added.device.regions(),
                    text = added.device.has_capability(DeviceCapability::Text),
                    "an input device was offered"
                );
                self.learn(&added.device);
                self.tools.push(Tool {
                    device: added.device,
                    ready: false,
                });
            }
            EiEvent::DeviceRemoved(removed) => {
                self.tools.retain(|tool| tool.device != removed.device);
                if self.aimed.as_ref() == Some(&removed.device) {
                    self.aimed = None;
                }
            }
            EiEvent::DevicePaused(paused) => {
                for tool in &mut self.tools {
                    if tool.device == paused.device {
                        tool.ready = false;
                    }
                }
            }
            EiEvent::DeviceResumed(resumed) => {
                self.sequence = self.sequence.wrapping_add(1);
                for tool in &mut self.tools {
                    if tool.device == resumed.device {
                        tool.ready = true;
                    }
                }
                resumed
                    .device
                    .device()
                    .start_emulating(resumed.serial, self.sequence);
            }
            EiEvent::KeyboardModifiers(held) => {
                if let Some(keyboard) = &mut self.keyboard {
                    keyboard.follow(held.locked, held.group);
                }
            }
            _ => {}
        }
    }

    fn learn(&mut self, device: &Device) {
        let Some(keymap) = device.keymap() else {
            return;
        };
        let read = keymap
            .fd
            .try_clone()
            .and_then(|file| read_keymap(&File::from(file), keymap.size));
        match read.map(Keyboard::new) {
            Ok(Ok(keyboard)) => self.keyboard = Some(keyboard),
            Ok(Err(error)) => {
                tracing::warn!(error = %diagnostics::chain(&error), "read the keyboard layout");
            }
            Err(error) => tracing::warn!(%error, "receive the keyboard layout"),
        }
    }

    fn tool(&self, wanted: DeviceCapability) -> Result<&Device, InputFailure> {
        let mut offered = self
            .tools
            .iter()
            .filter(|tool| tool.device.has_capability(wanted))
            .peekable();
        if offered.peek().is_none() {
            return Err(InputFailure::Unsupported);
        }
        offered
            .find(|tool| tool.ready)
            .map(|tool| &tool.device)
            .ok_or(InputFailure::Blocked(Obstacle::SystemForbids))
    }

    fn near(&self, wanted: DeviceCapability) -> Result<&Device, InputFailure> {
        match &self.aimed {
            Some(device) if device.has_capability(wanted) => Ok(device),
            Some(_) | None => self.tool(wanted),
        }
    }

    fn covering(&self, wanted: DeviceCapability, spot: Spot) -> Result<&Device, InputFailure> {
        let fallback = self.tool(wanted)?;
        Ok(self
            .tools
            .iter()
            .filter(|tool| tool.ready && tool.device.has_capability(wanted))
            .map(|tool| &tool.device)
            .find(|device| inside(device, spot))
            .unwrap_or(fallback))
    }

    fn frame(&self, device: &Device) {
        let time = u64::try_from(self.started.elapsed().as_micros())
            .expect("invariant: a session is shorter than half a million years");
        device.device().frame(self.connection.serial(), time);
    }

    fn aim(&mut self, spot: Option<Spot>) -> Result<(), InputFailure> {
        let spot = spot.ok_or(InputFailure::Failed)?;
        let device = self
            .covering(DeviceCapability::PointerAbsolute, spot)?
            .clone();
        let reachable = inside(&device, spot);
        self.outgrown
            .send_if_modified(|outgrown| std::mem::replace(outgrown, !reachable) == reachable);
        if !reachable {
            return Err(InputFailure::Failed);
        }
        let known: Vec<Area> = areas(&device).collect();
        let route = match self.rested {
            Some(rested) => crossing(&known, rested, spot),
            None => known
                .iter()
                .find(|area| area.holds(spot))
                .map(|area| area.middle())
                .into_iter()
                .collect(),
        };
        let pointer = interface::<ei::PointerAbsolute>(&device)?;
        for stop in route.into_iter().chain([spot]) {
            let (x, y) = narrow(stop);
            pointer.motion_absolute(x, y);
            self.frame(&device);
        }
        self.rested = Some(spot);
        self.aimed = Some(device);
        Ok(())
    }

    fn strike(&self, code: u16, state: KeyState) -> Result<(), InputFailure> {
        let device = self.tool(DeviceCapability::Keyboard)?;
        interface::<ei::Keyboard>(device)?.key(u32::from(code), state);
        self.frame(device);
        Ok(())
    }

    fn write(&self, text: &str) -> Result<(), InputFailure> {
        match self.tool(DeviceCapability::Text) {
            Ok(device) => {
                let writer = interface::<ei::Text>(device)?;
                for part in parts(text, TEXT_PART) {
                    writer.utf8(part);
                    self.frame(device);
                }
                Ok(())
            }
            Err(InputFailure::Unsupported) => {
                let chords = self
                    .keyboard
                    .as_ref()
                    .and_then(|keyboard| chords(keyboard, text))
                    .ok_or(InputFailure::Untypable)?;
                for chord in chords {
                    for modifier in &chord.modifiers {
                        self.strike(*modifier, KeyState::Press)?;
                    }
                    self.strike(chord.key, KeyState::Press)?;
                    self.strike(chord.key, KeyState::Released)?;
                    for modifier in chord.modifiers.iter().rev() {
                        self.strike(*modifier, KeyState::Released)?;
                    }
                }
                Ok(())
            }
            Err(failure) => Err(failure),
        }
    }

    fn scroll(&self, by: Wheel) -> Result<(), InputFailure> {
        let device = self.near(DeviceCapability::Scroll)?;
        let wheel = interface::<ei::Scroll>(device)?;
        #[expect(
            clippy::cast_precision_loss,
            reason = "a wheel moves far less than the precision of f32"
        )]
        match by {
            Wheel::Notches120 { x, y } => wheel.scroll_discrete(x, y),
            Wheel::Pixels { x, y } => wheel.scroll(x as f32, y as f32),
        }
        self.frame(device);
        Ok(())
    }

    fn touch(&self, contact: u8, spot: Option<Spot>, phase: Phase) -> Result<(), InputFailure> {
        let spot = spot.ok_or(InputFailure::Failed)?;
        let device = self.covering(DeviceCapability::Touch, spot)?;
        let screen = interface::<ei::Touchscreen>(device)?;
        let (x, y) = narrow(spot);
        let contact = u32::from(contact);
        match phase {
            Phase::Down => screen.down(contact, x, y),
            Phase::Move => screen.motion(contact, x, y),
            Phase::Cancel if screen.version() >= 2 => screen.cancel(contact),
            Phase::Up | Phase::Cancel => screen.up(contact),
            Phase::Hover => return Ok(()),
        }
        self.frame(device);
        Ok(())
    }

    fn act(&mut self, action: &Action, spot: Option<Spot>) -> Result<(), InputFailure> {
        match action {
            Action::Key { key, change } => {
                let code = evdev(*key).ok_or(InputFailure::Unsupported)?;
                match change {
                    KeyChange::Down => self.strike(code, KeyState::Press),
                    KeyChange::Up => self.strike(code, KeyState::Released),
                    KeyChange::Repeat => Ok(()),
                }
            }
            Action::Text(text) => self.write(text.as_str()),
            Action::Move { .. } => self.aim(spot),
            Action::MoveBy { x, y } => {
                let device = self.tool(DeviceCapability::Pointer)?;
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a mouse moves far less than the precision of f32"
                )]
                interface::<ei::Pointer>(device)?.motion_relative(*x as f32, *y as f32);
                self.frame(device);
                Ok(())
            }
            Action::Button { button, change, .. } => {
                self.aim(spot)?;
                let device = self.near(DeviceCapability::Button)?;
                let state = match change {
                    ButtonChange::Down { .. } => ButtonState::Press,
                    ButtonChange::Up => ButtonState::Released,
                };
                interface::<ei::Button>(device)?.button(button_code(*button), state);
                self.frame(device);
                Ok(())
            }
            Action::Wheel { by, .. } => {
                self.aim(spot)?;
                self.scroll(*by)
            }
            Action::Touch { contact, phase, .. } => self.touch(*contact, spot, *phase),
            Action::Pen { .. } => Err(InputFailure::Unsupported),
        }
    }
}

fn interface<T: ei::Interface>(device: &Device) -> Result<T, InputFailure> {
    device.interface().ok_or(InputFailure::Unsupported)
}

#[expect(
    clippy::future_not_send,
    reason = "the input connection stays on its own thread"
)]
async fn work(
    pipe: OwnedFd,
    mut blows: mpsc::UnboundedReceiver<Blow>,
    outgrown: watch::Sender<bool>,
) -> Result<(), HandsError> {
    let stream = UnixStream::from(pipe);
    stream.set_nonblocking(true).map_err(HandsError::Open)?;
    let context = ei::Context::new(stream).map_err(HandsError::Open)?;
    let (connection, mut events) = context.handshake_tokio(NAME, ContextType::Sender).await?;
    let mut workshop = Workshop {
        connection,
        tools: Vec::new(),
        sequence: 0,
        keyboard: None,
        aimed: None,
        rested: None,
        outgrown,
        started: tokio::time::Instant::now(),
    };
    loop {
        workshop.connection.flush().map_err(HandsError::Send)?;
        tokio::select! {
            biased;
            event = events.next() => match event {
                Some(event) => workshop.follow(event?),
                None => return Ok(()),
            },
            blow = blows.recv() => {
                let Some(Blow { action, spot, reply }) = blow else {
                    return Ok(());
                };
                if reply.send(workshop.act(&action, spot)).is_err() {
                    tracing::debug!("the sender of desktop input left");
                }
            }
        }
    }
}

impl Hands {
    pub(crate) fn open(pipe: OwnedFd) -> Result<Self, HandsError> {
        let (blows, inbox) = mpsc::unbounded_channel();
        let (sizes, outgrown) = watch::channel(false);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(HandsError::Start)?;
        std::thread::Builder::new()
            .name("desktop-input".to_owned())
            .spawn(move || {
                if let Err(error) = runtime.block_on(work(pipe, inbox, sizes)) {
                    tracing::warn!(error = %diagnostics::chain(&error), "the input connection ended");
                }
            })
            .map_err(HandsError::Start)?;
        Ok(Self { blows, outgrown })
    }

    pub(crate) fn is_outgrown(&self) -> bool {
        *self.outgrown.borrow()
    }

    pub(crate) async fn outgrow(&self) {
        let mut outgrown = self.outgrown.clone();
        if outgrown.wait_for(|outgrown| *outgrown).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    pub(crate) async fn act(&self, action: Action, spot: Option<Spot>) -> Result<(), InputFailure> {
        let (reply, answer) = oneshot::channel();
        let gone = || {
            tracing::debug!("the input connection is closed");
            InputFailure::Failed
        };
        if self
            .blows
            .send(Blow {
                action,
                spot,
                reply,
            })
            .is_err()
        {
            return Err(gone());
        }
        match answer.await {
            Ok(result) => result,
            Err(error) => {
                tracing::debug!(%error, "the input connection closed");
                Err(gone())
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/portal/hands.rs"]
mod tests;
