use super::{
    eye::Scenery,
    keymap::{Groups, Keymap},
    side::Kind,
};
use crate::shared::{
    Action,
    keys::evdev,
    platform::{
        Input,
        linux::{compositor::keyboard::Chord, typing::chords, x11::NOTCH_PIXELS},
    },
};
use artisan_api::desktop::shared::{
    At, Button, ButtonChange, Displays, InputFailure, KeyChange, Obstacle, Pen, Phase, Wheel,
};
use desktop_service::platform::linux::device::{
    CONTACTS, Channel, ChannelError, DeviceRefusal, Gesture, LAYOUT_RANGE, MouseButton, Place,
    Stylus, Tip,
};
use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const SETTLED: std::ops::Range<Duration> = Duration::from_millis(60)..Duration::from_secs(2);
const PACE: Duration = Duration::from_millis(6);
const TOGETHER: usize = 4;
const CAPS_LOCK: u16 = 58;

#[derive(Debug)]
struct Aimed {
    connector: String,
    at: (i32, i32),
    since: Instant,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Aim {
    aimed: Arc<Mutex<Option<Aimed>>>,
    caps_lock: Arc<AtomicBool>,
}

impl Aim {
    fn set(&self, aimed: Option<Aimed>) {
        *self.aimed.lock().unwrap_or_else(PoisonError::into_inner) = aimed;
    }

    pub(super) fn settled(&self, connector: &str) -> Option<(i32, i32)> {
        self.aimed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|aimed| {
                aimed.connector == connector && SETTLED.contains(&aimed.since.elapsed())
            })
            .map(|aimed| aimed.at)
    }

    pub(super) fn note_caps_lock(&self, on: bool) {
        self.caps_lock.store(on, Ordering::Relaxed);
    }
}

#[derive(Debug)]
pub struct Fingers {
    channel: Arc<Mutex<Channel>>,
    scenery: Scenery,
    aim: Aim,
    groups: Groups,
    keymap: Option<Keymap>,
}

const fn mouse(button: Button) -> MouseButton {
    match button {
        Button::Left => MouseButton::Left,
        Button::Right => MouseButton::Right,
        Button::Middle => MouseButton::Middle,
        Button::Back => MouseButton::Back,
        Button::Forward => MouseButton::Forward,
    }
}

pub(super) fn place(numerator: (u32, u32), whole: (u32, u32)) -> Place {
    let along = |value: u32, whole: u32| {
        let scaled = u64::from(value) * u64::from(LAYOUT_RANGE) / u64::from(whole.max(1));
        u16::try_from(scaled.min(u64::from(LAYOUT_RANGE)))
            .expect("invariant: the place was limited to the range")
    };
    Place {
        x: along(numerator.0, whole.0),
        y: along(numerator.1, whole.1),
    }
}

fn stylus(place: Place, phase: Phase, pen: Pen) -> Stylus {
    Stylus {
        place,
        tip: match phase {
            Phase::Hover | Phase::Up => Tip::Near,
            Phase::Down | Phase::Move => Tip::Touching {
                pressure: u16::from(pen.pressure),
            },
            Phase::Cancel => Tip::Away,
        },
        tilt_x: pen.tilt_x,
        tilt_y: pen.tilt_y,
        eraser: pen.eraser,
        barrel: pen.barrel,
    }
}

fn strike(chord: &Chord) -> Vec<Gesture> {
    let key = |code: &u16, down| Gesture::Key { code: *code, down };
    chord
        .modifiers
        .iter()
        .map(|code| key(code, true))
        .chain([key(&chord.key, true), key(&chord.key, false)])
        .chain(chord.modifiers.iter().rev().map(|code| key(code, false)))
        .collect()
}

impl Fingers {
    pub(super) fn new(channel: Channel, scenery: Scenery, aim: Aim, kind: Kind) -> Self {
        Self {
            channel: Arc::new(Mutex::new(channel)),
            scenery,
            aim,
            groups: Groups::new(kind),
            keymap: None,
        }
    }

    async fn send(&self, gestures: Vec<Gesture>) -> Result<(), InputFailure> {
        let channel = Arc::clone(&self.channel);
        let sent = tokio::task::spawn_blocking(move || {
            channel
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .act(gestures)
        })
        .await
        .expect("invariant: sending input does not panic");
        sent.map_err(|error| match error {
            ChannelError::Refused(DeviceRefusal::AnotherSession) => {
                InputFailure::Blocked(Obstacle::AnotherAccount)
            }
            error @ (ChannelError::Connect { .. }
            | ChannelError::Send(_)
            | ChannelError::Receive(_)
            | ChannelError::Refused(_)
            | ChannelError::Mismatch) => {
                tracing::warn!(error = %diagnostics::chain(&error), "send input");
                InputFailure::Failed
            }
        })
    }

    fn place(&self, at: At) -> Result<Place, InputFailure> {
        let places = self.scenery.borrow().clone();
        let spot = places.layout.spot(at).ok_or(InputFailure::Failed)?;
        let part = places.layout.fraction(spot).ok_or(InputFailure::Failed)?;
        if let Some(placed) = places.find(at.display) {
            self.aim.set(Some(Aimed {
                connector: placed.connector.0.clone(),
                at: (at.x.cast_signed(), at.y.cast_signed()),
                since: Instant::now(),
            }));
        }
        Ok(place((part.x, part.y), (part.width, part.height)))
    }

    fn direct(&self, at: At) -> Result<Place, InputFailure> {
        let places = self.scenery.borrow().clone();
        if places.placed.len() > 1 && !self.groups.kind().spans_touch() {
            return Err(InputFailure::Unsupported);
        }
        self.aim.set(None);
        let spot = places.layout.spot(at).ok_or(InputFailure::Failed)?;
        let part = places.layout.fraction(spot).ok_or(InputFailure::Failed)?;
        Ok(place((part.x, part.y), (part.width, part.height)))
    }

    async fn known(&mut self) -> Result<&mut Keymap, InputFailure> {
        let keymap = match self.keymap.take() {
            Some(keymap) if keymap.fresh() => keymap,
            earlier => Keymap::learn(self.groups.kind(), earlier).await.map_err(|error| {
                tracing::warn!(error = %diagnostics::chain(&error), "learn the keyboard layout");
                InputFailure::Failed
            })?,
        };
        Ok(self.keymap.insert(keymap))
    }

    async fn write(&mut self, text: &str) -> Result<(), InputFailure> {
        let group = self.groups.active().await;
        let capital = self.aim.caps_lock.load(Ordering::Relaxed);
        let keyboard = self.known().await?.ready(group, capital);
        let chords = chords(keyboard, text).ok_or(InputFailure::Untypable)?;
        for some in chords.chunks(TOGETHER) {
            self.send(some.iter().flat_map(strike).collect()).await?;
            tokio::time::sleep(PACE).await;
        }
        Ok(())
    }

    async fn key(&mut self, code: u16, down: bool) -> Result<(), InputFailure> {
        self.send(vec![Gesture::Key { code, down }]).await?;
        if self.keymap.is_none() && code != CAPS_LOCK {
            self.known().await.map(|_| ())?;
        }
        if let Some(keymap) = &mut self.keymap {
            keymap.pressed(code, down);
        }
        Ok(())
    }
}

impl Input for Fingers {
    async fn apply(&mut self, action: Action, _displays: &Displays) -> Result<(), InputFailure> {
        match action {
            Action::Key { key, change } => {
                let code = evdev(key).ok_or(InputFailure::Unsupported)?;
                match change {
                    KeyChange::Down => self.key(code, true).await,
                    KeyChange::Up => self.key(code, false).await,
                    KeyChange::Repeat => Ok(()),
                }
            }
            Action::Text(text) => self.write(text.as_str()).await,
            Action::Move { at } => {
                let place = self.place(at)?;
                self.send(vec![Gesture::Point(place)]).await
            }
            Action::MoveBy { x, y } => {
                self.aim.set(None);
                self.send(vec![Gesture::Nudge { x, y }]).await
            }
            Action::Button { at, button, change } => {
                let point = Gesture::Point(self.place(at)?);
                let press = Gesture::Button {
                    button: mouse(button),
                    down: matches!(change, ButtonChange::Down { .. }),
                };
                self.send(vec![point, press]).await
            }
            Action::Wheel { at, by } => {
                let point = Gesture::Point(self.place(at)?);
                let (x, y) = match by {
                    Wheel::Notches120 { x, y } => (x, y),
                    Wheel::Pixels { x, y } => (
                        x.saturating_mul(120) / NOTCH_PIXELS,
                        y.saturating_mul(120) / NOTCH_PIXELS,
                    ),
                };
                self.send(vec![point, Gesture::Wheel { x, y }]).await
            }
            Action::Touch { contact, at, phase } => {
                if contact >= CONTACTS {
                    return Err(InputFailure::Unsupported);
                }
                let place = match phase {
                    Phase::Hover => return Ok(()),
                    Phase::Down | Phase::Move => Some(self.direct(at)?),
                    Phase::Up | Phase::Cancel => None,
                };
                self.send(vec![Gesture::Finger { contact, place }]).await
            }
            Action::Pen { at, phase, pen } => {
                let place = self.direct(at)?;
                self.send(vec![Gesture::Pen(stylus(place, phase, pen))])
                    .await
            }
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/fingers.rs"]
mod tests;
