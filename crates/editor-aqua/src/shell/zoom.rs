use aqua_core::{InputEvent, Modifiers, Point};
use editor_ui::preferences::ZoomStep;

const WHEEL_STEP: f32 = 8.0;
const PINCH_STEP: f32 = 1.08;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Pass,
    Hold,
    Step(ZoomStep),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoomWheel {
    held: Modifiers,
    turned: f32,
}

impl Default for ZoomWheel {
    fn default() -> Self {
        Self {
            held: Modifiers::NONE,
            turned: 0.0,
        }
    }
}

impl ZoomWheel {
    pub fn offer(
        &mut self,
        event: &InputEvent,
        content_zooms: impl FnOnce(Point) -> bool,
    ) -> Gesture {
        match event {
            InputEvent::ModifiersChanged(modifiers) => {
                self.hold(*modifiers);
                Gesture::Pass
            }
            InputEvent::KeyDown(key) | InputEvent::KeyUp(key) => {
                self.hold(key.modifiers);
                Gesture::Pass
            }
            InputEvent::Focused(false) => {
                self.hold(Modifiers::NONE);
                Gesture::Pass
            }
            InputEvent::Scroll { at, delta, .. } => {
                if self.held.contains(Modifiers::CONTROL) && !content_zooms(*at) {
                    self.turn(delta.logical().y)
                } else {
                    Gesture::Pass
                }
            }
            InputEvent::Gesture {
                at,
                phase,
                gesture: aqua_core::Gesture::Magnify { ratio },
            } => {
                if *phase != aqua_core::Phase::Changed {
                    self.turned = 0.0;
                }
                if content_zooms(*at) {
                    self.turned = 0.0;
                    return Gesture::Pass;
                }
                match phase {
                    aqua_core::Phase::Began | aqua_core::Phase::Changed
                        if ratio.is_finite() && *ratio > 0.0 =>
                    {
                        self.turn(-ratio.ln() * WHEEL_STEP / PINCH_STEP.ln())
                    }
                    aqua_core::Phase::Began
                    | aqua_core::Phase::Changed
                    | aqua_core::Phase::Ended
                    | aqua_core::Phase::Cancelled => Gesture::Hold,
                }
            }
            InputEvent::PointerLeft
            | InputEvent::Gesture { .. }
            | InputEvent::Focused(true)
            | InputEvent::PointerMove(_)
            | InputEvent::PointerDown(..)
            | InputEvent::PointerUp(..)
            | InputEvent::PointerCancel { .. }
            | InputEvent::TextInput { .. }
            | InputEvent::Ime(_)
            | InputEvent::ImeReplace { .. }
            | InputEvent::ImeSelect { .. } => Gesture::Pass,
        }
    }

    fn hold(&mut self, modifiers: Modifiers) {
        if !modifiers.contains(Modifiers::CONTROL) {
            self.turned = 0.0;
        }
        self.held = modifiers;
    }

    fn turn(&mut self, delta: f32) -> Gesture {
        let reversed = self.turned * delta < 0.0;
        self.turned = if reversed { delta } else { self.turned + delta };
        match self.turned {
            turned if turned <= -WHEEL_STEP => self.spend(ZoomStep::In),
            turned if turned >= WHEEL_STEP => self.spend(ZoomStep::Out),
            _ => Gesture::Hold,
        }
    }

    fn spend(&mut self, step: ZoomStep) -> Gesture {
        self.turned = 0.0;
        Gesture::Step(step)
    }
}
