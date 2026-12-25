use aqua_core::{InputEvent, Point, PointerButton, ScrollDelta};
use artisan_api::desktop::shared::{At, Button, ButtonChange, Event, Modifiers, Wheel};
use std::{collections::BTreeSet, num::NonZeroU8};

const AGAIN: f64 = 0.5;
const REACH: f32 = 5.0;
const NOTCH: f32 = 120.0;

#[derive(Clone, Copy, Debug)]
struct Click {
    button: Button,
    at: Point,
    since: f64,
    count: NonZeroU8,
}

#[derive(Debug, Default)]
pub(super) struct Clicks(Option<Click>);

impl Clicks {
    pub(super) fn press(&mut self, button: Button, at: Point, now: f64, reach: f32) -> NonZeroU8 {
        let count = match self.0 {
            Some(last)
                if last.button == button
                    && now - last.since <= AGAIN
                    && (last.at.x - at.x).hypot(last.at.y - at.y) <= reach =>
            {
                last.count.saturating_add(1)
            }
            Some(_) | None => NonZeroU8::MIN,
        };
        self.0 = Some(Click {
            button,
            at,
            since: now,
            count,
        });
        count
    }
}

#[derive(Debug, Default)]
struct Remainder(f32, f32);

impl Remainder {
    fn add(&mut self, x: f32, y: f32) -> Option<(i32, i32)> {
        let split = |rest: &mut f32, by: f32| {
            let total = *rest + by;
            let whole = whole(total);
            *rest = total.fract();
            whole
        };
        let by = (split(&mut self.0, x), split(&mut self.1, y));
        (by != (0, 0)).then_some(by)
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "scroll distances are whole after truncation and saturate far beyond any wheel"
)]
const fn whole(value: f32) -> i32 {
    value.trunc() as i32
}

#[derive(Debug, Default)]
pub(super) struct Scrolling {
    pixels: Remainder,
    notches: Remainder,
}

impl Scrolling {
    pub(super) fn wheel(&mut self, delta: ScrollDelta) -> Option<Wheel> {
        match delta {
            ScrollDelta::Pixels { x, y } => {
                self.pixels.add(x, y).map(|(x, y)| Wheel::Pixels { x, y })
            }
            ScrollDelta::Lines { x, y } => self
                .notches
                .add(x * NOTCH, y * NOTCH)
                .map(|(x, y)| Wheel::Notches120 { x, y }),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Mouse {
    clicks: Clicks,
    scrolling: Scrolling,
    held: BTreeSet<Button>,
}

pub(super) const fn button(pressed: PointerButton) -> Option<Button> {
    match pressed {
        PointerButton::Primary => Some(Button::Left),
        PointerButton::Secondary => Some(Button::Right),
        PointerButton::Middle => Some(Button::Middle),
        PointerButton::Extra(3) => Some(Button::Back),
        PointerButton::Extra(4) => Some(Button::Forward),
        PointerButton::Extra(_) => None,
    }
}

impl Mouse {
    pub(super) fn release(&mut self) {
        self.held.clear();
    }

    pub(super) fn dragging(&self) -> bool {
        !self.held.is_empty()
    }

    pub(super) fn event(
        &mut self,
        event: &InputEvent,
        within: impl Fn(Point) -> Option<At>,
        nearest: impl Fn(Point) -> At,
        modifiers: Modifiers,
        now: f64,
    ) -> Option<Event> {
        match event {
            InputEvent::PointerMove(pointer) => {
                let at = if self.dragging() {
                    Some(nearest(pointer.position))
                } else {
                    within(pointer.position)
                };
                at.map(|at| Event::Move { at })
            }
            InputEvent::PointerDown(pointer, pressed) => {
                let button = button(*pressed)?;
                let at = within(pointer.position)?;
                let clicks = self.clicks.press(button, pointer.position, now, REACH);
                self.held.insert(button);
                Some(Event::Button {
                    at,
                    button,
                    change: ButtonChange::Down { clicks },
                    modifiers,
                })
            }
            InputEvent::PointerUp(pointer, pressed) => {
                let button = button(*pressed)?;
                if !self.held.remove(&button) {
                    return None;
                }
                Some(Event::Button {
                    at: nearest(pointer.position),
                    button,
                    change: ButtonChange::Up,
                    modifiers,
                })
            }
            InputEvent::Scroll { at, delta, .. } => {
                let at = within(*at)?;
                Some(Event::Wheel {
                    at,
                    by: self.scrolling.wheel(*delta)?,
                    modifiers,
                })
            }
            InputEvent::PointerCancel { .. } => {
                self.release();
                Some(Event::ReleaseAll)
            }
            InputEvent::PointerLeft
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
}

#[cfg(test)]
#[path = "../../../../tests/shell/root/desktop/pointer.rs"]
mod tests;
