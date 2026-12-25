use objc2_core_graphics::{
    CGEvent, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType, CGMouseButton,
};
use serde::{Deserialize, Serialize};
use std::io::Write as _;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Down {
    pub(super) keys: Vec<u16>,
    pub(super) buttons: Vec<u32>,
}

impl Down {
    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    pub(super) fn note_key(&mut self, code: u16, down: bool) -> bool {
        let known = self.keys.contains(&code);
        if down && !known {
            self.keys.push(code);
        } else if !down {
            self.keys.retain(|held| *held != code);
        }
        known != down
    }

    pub(super) fn note_button(&mut self, button: u32, down: bool) {
        self.buttons.retain(|held| *held != button);
        if down {
            self.buttons.push(button);
        }
    }

    pub(super) fn tell_the_agent(&self) {
        let told = serde_json::to_string(self)
            .map_err(std::io::Error::other)
            .and_then(|line| writeln!(std::io::stdout(), "{line}"));
        if let Err(error) = told {
            tracing::warn!(%error, "tell the desktop agent which input is held");
        }
    }
}

pub(super) const fn release_kind(button: u32) -> CGEventType {
    match button {
        0 => CGEventType::LeftMouseUp,
        1 => CGEventType::RightMouseUp,
        _ => CGEventType::OtherMouseUp,
    }
}

pub(super) fn let_go(last: Option<&str>) {
    let Some(last) = last else { return };
    let down: Down = match serde_json::from_str(last) {
        Ok(down) => down,
        Err(error) => {
            tracing::warn!(%error, "read which input a desktop helper left held");
            return;
        }
    };
    if down.is_empty() {
        return;
    }
    tracing::warn!(
        keys = down.keys.len(),
        buttons = down.buttons.len(),
        "release input a desktop helper left held"
    );
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState);
    let at = CGEvent::location(CGEvent::new(None).as_deref());
    for button in down.buttons {
        let event = CGEvent::new_mouse_event(
            source.as_deref(),
            release_kind(button),
            at,
            CGMouseButton(button),
        );
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
    }
    for key in down.keys {
        let event = CGEvent::new_keyboard_event(source.as_deref(), key, false);
        CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
    }
}
