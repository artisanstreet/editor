use super::engine::{Display, XError};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use x11rb::protocol::{
    Event,
    xinput::{ConnectionExt as _, Device, EventMask, XIEventMask},
    xproto::Window,
};

const REPEAT: Duration = Duration::from_millis(500);

pub(super) struct Person {
    display: Display,
    sources: BTreeMap<u16, bool>,
    reported: Option<Instant>,
}

pub(super) fn physical(name: &str) -> bool {
    !name.contains("XTEST") && !name.starts_with("Artisan remote")
}

impl Person {
    pub(super) fn new(display: &Display, root: Window) -> Result<Self, XError> {
        display.xinput_xi_query_version(2, 2)?.reply()?;
        let events = XIEventMask::RAW_KEY_PRESS
            | XIEventMask::RAW_BUTTON_PRESS
            | XIEventMask::RAW_MOTION
            | XIEventMask::RAW_TOUCH_BEGIN;
        let masks = [
            EventMask {
                deviceid: Device::ALL_MASTER.into(),
                mask: vec![events],
            },
            EventMask {
                deviceid: Device::ALL.into(),
                mask: vec![XIEventMask::HIERARCHY],
            },
        ];
        display.xinput_xi_select_events(root, &masks)?.check()?;
        Ok(Self {
            display: Display::clone(display),
            sources: BTreeMap::new(),
            reported: None,
        })
    }

    fn physical(&mut self, source: u16) -> Result<bool, XError> {
        if let Some(known) = self.sources.get(&source) {
            return Ok(*known);
        }
        let devices = self.display.xinput_xi_query_device(Device::ALL)?.reply()?;
        self.sources = devices
            .infos
            .into_iter()
            .map(|info| {
                (
                    info.deviceid,
                    physical(&String::from_utf8_lossy(&info.name)),
                )
            })
            .collect();
        Ok(self.sources.get(&source).copied().unwrap_or(false))
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "x11rb lists every event of every X11 extension"
    )]
    pub(super) fn noticed(&mut self, event: &Event) -> Result<bool, XError> {
        let source = match event {
            Event::XinputRawKeyPress(event) => event.sourceid,
            Event::XinputRawButtonPress(event)
            | Event::XinputRawMotion(event) => event.sourceid,
            Event::XinputRawTouchBegin(event) => event.sourceid,
            Event::XinputHierarchy(_) => {
                self.sources.clear();
                return Ok(false);
            }
            _ => return Ok(false),
        };
        if self
            .reported
            .is_some_and(|reported| reported.elapsed() < REPEAT)
            || !self.physical(source)?
        {
            return Ok(false);
        }
        self.reported = Some(Instant::now());
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/x11/person.rs"]
mod tests;
