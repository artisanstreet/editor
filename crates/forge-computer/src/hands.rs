use crate::{
    command::{Button, Direction},
    keys::{Chord, Press},
    screen::{Area, Point},
    task::{Act, Aim, Whereabouts},
};
use artisan_api::desktop::shared::{
    At, Button as Mouse, ButtonChange, Display, Displays, Event, KeyChange, Modifiers, PhysicalKey,
    TypedText, Wheel,
};
use std::{num::NonZeroU8, time::Duration};

const ARRIVE: Duration = Duration::from_millis(60);
const HOLD: Duration = Duration::from_millis(30);
const NOTCH: Duration = Duration::from_millis(20);
const DRAG_STEP: Duration = Duration::from_millis(20);
const DRAG_STEPS: u8 = 20;
const TEXT_PART: usize = 32;
const TEXT_REST: Duration = Duration::from_millis(15);
const NOTCH_UNITS: i32 = 120;
const SCALE_STEPS: f64 = 120.0;
const ENTER: u16 = 0x28;
const TAB: u16 = 0x2b;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Beat {
    pub(crate) events: Vec<Event>,
    pub(crate) rest: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum OutOfReach {
    #[error(
        "The app doesn't say where this element is, so nothing was done. Look with a picture and use its coordinates."
    )]
    NoPlace,
    #[error(
        "Another window stays on top of this place, so nothing was done. Move or close that window, or work somewhere else in this one."
    )]
    Covered,
    #[error("This place is outside the screen, so nothing was done.")]
    OffScreen,
    #[error("The text holds a character that can't be typed, so nothing was done.")]
    Untypable,
    #[error("This only works through the app itself, not with the mouse and keyboard.")]
    NotByHand,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ground<'a> {
    pub(crate) window: Area,
    pub(crate) picture: (f64, f64),
    pub(crate) above: &'a [Area],
    pub(crate) displays: &'a Displays,
}

fn scale(display: &Display) -> f64 {
    let percent = f64::from(display.scale.percent());
    (percent / 100.0 * SCALE_STEPS).round() / SCALE_STEPS
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the pixel was checked to be inside the display"
)]
fn pixel(display: &Display, spot: Point) -> Option<At> {
    let scale = scale(display);
    let x = (spot.x - f64::from(display.position.x)) * scale;
    let y = (spot.y - f64::from(display.position.y)) * scale;
    let inside = (0.0..f64::from(display.pixels.width)).contains(&x)
        && (0.0..f64::from(display.pixels.height)).contains(&y);
    inside.then_some(At {
        display: display.id,
        x: x as u32,
        y: y as u32,
    })
}

impl Ground<'_> {
    fn at(&self, point: Point) -> Result<At, OutOfReach> {
        let (width, height) = self.picture;
        let spot = Point {
            x: (point.x / width).mul_add(self.window.width, self.window.x),
            y: (point.y / height).mul_add(self.window.height, self.window.y),
        };
        if self.above.iter().any(|area| area.holds(spot)) {
            return Err(OutOfReach::Covered);
        }
        self.displays
            .all()
            .iter()
            .find_map(|display| pixel(display, spot))
            .ok_or(OutOfReach::OffScreen)
    }

    fn aim(&self, aim: &Aim) -> Result<At, OutOfReach> {
        match aim {
            Aim::Pixel(point)
            | Aim::Element {
                at: Whereabouts::Centre(point),
                ..
            } => self.at(*point),
            Aim::Element {
                at: Whereabouts::Unknown | Whereabouts::Misreported,
                ..
            } => Err(OutOfReach::NoPlace),
        }
    }
}

const fn beat(events: Vec<Event>, rest: Duration) -> Beat {
    Beat { events, rest }
}

const fn mouse(button: Button) -> Mouse {
    match button {
        Button::Left => Mouse::Left,
        Button::Right => Mouse::Right,
        Button::Middle => Mouse::Middle,
    }
}

const fn press(at: At, button: Mouse, change: ButtonChange) -> Event {
    Event::Button {
        at,
        button,
        change,
        modifiers: Modifiers::NONE,
    }
}

fn arrive(at: At) -> [Beat; 2] {
    let beside = At {
        x: at.x.checked_sub(1).unwrap_or(at.x + 1),
        ..at
    };
    [
        beat(vec![Event::Move { at: beside }], HOLD),
        beat(vec![Event::Move { at }], ARRIVE),
    ]
}

fn click(at: At, button: Button, count: u8) -> Vec<Beat> {
    let button = mouse(button);
    arrive(at)
        .into_iter()
        .chain(
            (1..=count)
                .filter_map(NonZeroU8::new)
                .flat_map(move |clicks| {
                    [
                        beat(vec![press(at, button, ButtonChange::Down { clicks })], HOLD),
                        beat(vec![press(at, button, ButtonChange::Up)], HOLD),
                    ]
                }),
        )
        .collect()
}

fn physical(usage: u16) -> PhysicalKey {
    PhysicalKey::try_from(usage).expect("invariant: every named key is on a keyboard")
}

const fn stroke(key: PhysicalKey, change: KeyChange) -> Event {
    Event::Key {
        key,
        change,
        modifiers: Modifiers::NONE,
    }
}

fn typed(text: &str) -> Result<Event, OutOfReach> {
    TypedText::try_from(text.to_owned())
        .map(Event::Text)
        .map_err(|error| {
            tracing::debug!(%error, "type text by hand");
            OutOfReach::Untypable
        })
}

fn tap(usage: u16) -> Vec<Beat> {
    let key = physical(usage);
    vec![
        beat(vec![stroke(key, KeyChange::Down)], HOLD),
        beat(vec![stroke(key, KeyChange::Up)], HOLD),
    ]
}

fn chord(chord: &Chord) -> Result<Vec<Beat>, OutOfReach> {
    let held: Vec<PhysicalKey> = chord.held().map(physical).collect();
    let down = held
        .iter()
        .map(|key| beat(vec![stroke(*key, KeyChange::Down)], HOLD));
    let up = held
        .iter()
        .rev()
        .map(|key| beat(vec![stroke(*key, KeyChange::Up)], HOLD));
    let middle = match chord.press() {
        Press::Key(usage) => tap(usage),
        Press::Letter(letter) => vec![beat(vec![typed(&letter.to_string())?], HOLD)],
    };
    Ok(down.chain(middle).chain(up).collect())
}

fn write(text: &str) -> Result<Vec<Beat>, OutOfReach> {
    let mut beats = Vec::new();
    let mut part = String::new();
    let flush = |part: &mut String, beats: &mut Vec<Beat>| {
        if !part.is_empty() {
            beats.push(beat(vec![typed(part)?], TEXT_REST));
            part.clear();
        }
        Ok(())
    };
    for letter in text.replace("\r\n", "\n").chars() {
        match letter {
            '\n' | '\t' => {
                flush(&mut part, &mut beats)?;
                beats.extend(tap(if letter == '\n' { ENTER } else { TAB }));
            }
            letter => {
                part.push(letter);
                if part.chars().count() >= TEXT_PART {
                    flush(&mut part, &mut beats)?;
                }
            }
        }
    }
    flush(&mut part, &mut beats)?;
    Ok(beats)
}

fn scroll(at: At, direction: Direction, amount: u16) -> Vec<Beat> {
    let (x, y) = match direction {
        Direction::Up => (0, -NOTCH_UNITS),
        Direction::Down => (0, NOTCH_UNITS),
        Direction::Left => (-NOTCH_UNITS, 0),
        Direction::Right => (NOTCH_UNITS, 0),
    };
    let notch = Event::Wheel {
        at,
        by: Wheel::Notches120 { x, y },
        modifiers: Modifiers::NONE,
    };
    arrive(at)
        .into_iter()
        .chain((0..amount).map(|_| beat(vec![notch.clone()], NOTCH)))
        .collect()
}

fn drag(ground: &Ground<'_>, from: Point, to: Point) -> Result<Vec<Beat>, OutOfReach> {
    let (start, end) = (ground.at(from)?, ground.at(to)?);
    let mut beats = vec![
        beat(vec![Event::Move { at: start }], ARRIVE),
        beat(
            vec![press(
                start,
                Mouse::Left,
                ButtonChange::Down {
                    clicks: NonZeroU8::MIN,
                },
            )],
            ARRIVE,
        ),
    ];
    for step in 1..=DRAG_STEPS {
        let part = f64::from(step) / f64::from(DRAG_STEPS);
        let at = ground.at(Point {
            x: (to.x - from.x).mul_add(part, from.x),
            y: (to.y - from.y).mul_add(part, from.y),
        })?;
        beats.push(beat(vec![Event::Move { at }], DRAG_STEP));
    }
    beats.push(beat(vec![Event::Move { at: end }], ARRIVE));
    beats.push(beat(vec![press(end, Mouse::Left, ButtonChange::Up)], HOLD));
    Ok(beats)
}

pub(crate) fn paste(terminal: bool) -> Result<Vec<Beat>, OutOfReach> {
    chord(&Chord::paste(terminal))
}

pub(crate) fn beats(act: &Act, ground: &Ground<'_>) -> Result<Vec<Beat>, OutOfReach> {
    match act {
        Act::Click { aim, button, count } => Ok(click(ground.aim(aim)?, *button, *count)),
        Act::Type { text, into } => {
            let mut beats = match into {
                Some(aim) => {
                    let mut beats = click(ground.aim(aim)?, Button::Left, 1);
                    beats.extend(chord(&Chord::end_of_text())?);
                    beats
                }
                None => Vec::new(),
            };
            beats.extend(write(text)?);
            Ok(beats)
        }
        Act::Keys(keys) => chord(keys),
        Act::Scroll {
            aim,
            direction,
            amount,
            ..
        } => Ok(scroll(ground.aim(aim)?, *direction, *amount)),
        Act::Drag { from, to } => drag(ground, *from, *to),
        Act::Set { .. } | Act::Menu(_) => Err(OutOfReach::NotByHand),
    }
}

#[cfg(test)]
#[path = "../tests/hands.rs"]
mod tests;
