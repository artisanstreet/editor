use super::grant::Lease;
use crate::shared::{
    Action,
    keys::evdev,
    platform::linux::compositor::{keyboard::keysym, wheel::Steps, wire::input::button_code},
};
use artisan_api::desktop::shared::{ButtonChange, InputFailure, KeyChange, Phase, Wheel};
use ashpd::desktop::remote_desktop::{
    Axis, KeyState, NotifyKeyboardKeycodeOptions, NotifyKeyboardKeysymOptions,
    NotifyPointerAxisDiscreteOptions, NotifyPointerAxisOptions, NotifyPointerButtonOptions,
    NotifyPointerMotionAbsoluteOptions, NotifyPointerMotionOptions, NotifyTouchDownOptions,
    NotifyTouchMotionOptions, NotifyTouchUpOptions, RemoteDesktop,
};
use std::sync::Arc;

#[derive(Debug)]
pub(crate) struct Notifier {
    pub remote: RemoteDesktop,
    pub lease: Arc<Lease>,
    pub wheel: std::sync::Mutex<Steps>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub node: u32,
    pub x: f64,
    pub y: f64,
}

fn signed(value: u32) -> i32 {
    i32::try_from(value).expect("invariant: key and button codes fit in i32")
}

const fn state(down: bool) -> KeyState {
    if down {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

fn failed(error: &ashpd::Error) -> InputFailure {
    tracing::warn!(error = %diagnostics::chain(error), "send input through the portal");
    InputFailure::Failed
}

impl Notifier {
    async fn aim(&self, place: Option<Place>) -> Result<(), InputFailure> {
        let place = place.ok_or(InputFailure::Failed)?;
        self.remote
            .notify_pointer_motion_absolute(
                &self.lease,
                place.node,
                place.x,
                place.y,
                NotifyPointerMotionAbsoluteOptions::default(),
            )
            .await
            .map_err(|error| failed(&error))
    }

    async fn scroll(&self, by: Wheel) -> Result<(), ashpd::Error> {
        match by {
            Wheel::Notches120 { x, y } => {
                let (x, y) = self
                    .wheel
                    .lock()
                    .expect("invariant: wheel accumulation cannot panic")
                    .push(x, y);
                for (axis, amount) in [(Axis::Horizontal, x), (Axis::Vertical, y)] {
                    if amount != 0 {
                        self.remote
                            .notify_pointer_axis_discrete(
                                &self.lease,
                                axis,
                                amount,
                                NotifyPointerAxisDiscreteOptions::default(),
                            )
                            .await?;
                    }
                }
                Ok(())
            }
            Wheel::Pixels { x, y } => {
                self.remote
                    .notify_pointer_axis(
                        &self.lease,
                        f64::from(x),
                        f64::from(y),
                        NotifyPointerAxisOptions::default().set_finish(true),
                    )
                    .await
            }
        }
    }

    async fn touch(&self, contact: u8, place: Place, phase: Phase) -> Result<(), ashpd::Error> {
        let slot = u32::from(contact);
        let Place { node, x, y } = place;
        match phase {
            Phase::Down => {
                let options = NotifyTouchDownOptions::default();
                self.remote
                    .notify_touch_down(&self.lease, node, slot, x, y, options)
                    .await
            }
            Phase::Move => {
                let options = NotifyTouchMotionOptions::default();
                self.remote
                    .notify_touch_motion(&self.lease, node, slot, x, y, options)
                    .await
            }
            Phase::Up | Phase::Cancel => {
                self.remote
                    .notify_touch_up(&self.lease, slot, NotifyTouchUpOptions::default())
                    .await
            }
            Phase::Hover => Ok(()),
        }
    }

    async fn write(&self, text: &str) -> Result<(), ashpd::Error> {
        for letter in text.chars() {
            for down in [true, false] {
                self.remote
                    .notify_keyboard_keysym(
                        &self.lease,
                        signed(keysym(letter)),
                        state(down),
                        NotifyKeyboardKeysymOptions::default(),
                    )
                    .await?;
            }
        }
        Ok(())
    }

    pub(crate) async fn act(
        &self,
        action: Action,
        place: Option<Place>,
    ) -> Result<(), InputFailure> {
        let done = match action {
            Action::Key {
                change: KeyChange::Repeat,
                ..
            } => Ok(()),
            Action::Key { key, change } => {
                let code = evdev(key).ok_or(InputFailure::Unsupported)?;
                self.remote
                    .notify_keyboard_keycode(
                        &self.lease,
                        i32::from(code),
                        state(change == KeyChange::Down),
                        NotifyKeyboardKeycodeOptions::default(),
                    )
                    .await
            }
            Action::Text(text) => self.write(text.as_str()).await,
            Action::Move { .. } => return self.aim(place).await,
            Action::MoveBy { x, y } => {
                self.remote
                    .notify_pointer_motion(
                        &self.lease,
                        f64::from(x),
                        f64::from(y),
                        NotifyPointerMotionOptions::default(),
                    )
                    .await
            }
            Action::Button { button, change, .. } => {
                self.aim(place).await?;
                self.remote
                    .notify_pointer_button(
                        &self.lease,
                        signed(button_code(button)),
                        state(matches!(change, ButtonChange::Down { .. })),
                        NotifyPointerButtonOptions::default(),
                    )
                    .await
            }
            Action::Wheel { by, .. } => {
                self.aim(place).await?;
                self.scroll(by).await
            }
            Action::Touch { contact, phase, .. } => {
                let place = place.ok_or(InputFailure::Failed)?;
                self.touch(contact, place, phase).await
            }
            Action::Pen { .. } => return Err(InputFailure::Unsupported),
        };
        done.map_err(|error| failed(&error))
    }
}
