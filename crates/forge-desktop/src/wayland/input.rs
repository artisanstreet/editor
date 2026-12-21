use super::portal::Portal;
use crate::{controls::Action, frame::Size};
use artisan_api::desktop::Button;
use ashpd::desktop::remote_desktop::{
    KeyState, NotifyKeyboardKeycodeOptions, NotifyKeyboardKeysymOptions, NotifyPointerAxisOptions,
    NotifyPointerButtonOptions, NotifyPointerMotionAbsoluteOptions,
};

const fn key_state(down: bool) -> KeyState {
    if down {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

fn symbol(character: char) -> i32 {
    let value = i32::try_from(u32::from(character))
        .expect("invariant: Unicode scalar values fit an XKB keysym");
    if value <= 255 {
        value
    } else {
        0x0100_0000 | value
    }
}

fn coordinates(point: (u32, u32), size: Size, logical: Option<(i32, i32)>) -> (f64, f64) {
    let (x, y) = point;
    let (width, height) = size.dimensions();
    match logical {
        Some((w, h)) => (
            f64::from(x) * f64::from(w) / f64::from(width),
            f64::from(y) * f64::from(h) / f64::from(height),
        ),
        None => (f64::from(x), f64::from(y)),
    }
}

impl Portal {
    pub(super) async fn input(&self, size: Size, action: Action) -> Result<(), ashpd::Error> {
        let session = &self.session;
        let remote = &self.remote;
        match action {
            Action::Move(x, y) => {
                let (x, y) = coordinates((x, y), size, self.logical);
                remote
                    .notify_pointer_motion_absolute(
                        session,
                        self.node,
                        x,
                        y,
                        NotifyPointerMotionAbsoluteOptions::default(),
                    )
                    .await
            }
            Action::Button(button, down) => {
                let code = match button {
                    Button::Left => 0x110,
                    Button::Right => 0x111,
                    Button::Middle => 0x112,
                };
                remote
                    .notify_pointer_button(
                        session,
                        code,
                        key_state(down),
                        NotifyPointerButtonOptions::default(),
                    )
                    .await
            }
            Action::Wheel(x, y) => {
                remote
                    .notify_pointer_axis(
                        session,
                        f64::from(x),
                        f64::from(y),
                        NotifyPointerAxisOptions::default().set_finish(true),
                    )
                    .await
            }
            Action::Key(key, down) => {
                remote
                    .notify_keyboard_keycode(
                        session,
                        key.evdev(),
                        key_state(down),
                        NotifyKeyboardKeycodeOptions::default(),
                    )
                    .await
            }
            Action::Text(text) => {
                for ch in text.chars() {
                    for state in [KeyState::Pressed, KeyState::Released] {
                        remote
                            .notify_keyboard_keysym(
                                session,
                                symbol(ch),
                                state,
                                NotifyKeyboardKeysymOptions::default(),
                            )
                            .await?;
                    }
                }
                Ok(())
            }
            Action::Read | Action::Write(_) => {
                unreachable!("clipboard actions are handled by the portal's clipboard service")
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/wayland/input.rs"]
mod tests;
