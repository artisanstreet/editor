use super::Wire;
use crate::shared::platform::linux::compositor::layout::{Layout, Logical, Output, Turn};
use artisan_api::desktop::shared::Extent;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    protocol::wl_output::{self, WlOutput},
};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};
use wayland_protocols_wlr::output_power_management::v1::client::zwlr_output_power_v1::{
    self, Mode, ZwlrOutputPowerV1,
};

#[derive(Debug)]
pub(crate) struct OutputSlot {
    pub proxy: WlOutput,
    details: Option<ZxdgOutputV1>,
    power: Option<ZwlrOutputPowerV1>,
    pub asleep: bool,
    connector: String,
    description: String,
    hardware: String,
    corner: (i32, i32),
    factor: u32,
    mode: Option<Extent>,
    turn: Turn,
    place: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
    complete: bool,
}

impl OutputSlot {
    pub(crate) fn new(proxy: WlOutput) -> Self {
        Self {
            proxy,
            details: None,
            power: None,
            asleep: false,
            connector: String::new(),
            description: String::new(),
            hardware: String::new(),
            corner: (0, 0),
            factor: 1,
            mode: None,
            turn: Turn::default(),
            place: None,
            size: None,
            complete: false,
        }
    }

    pub(super) fn wake(&self) {
        if self.asleep
            && let Some(power) = &self.power
        {
            power.set_mode(Mode::On);
        }
    }

    pub(crate) fn finished(&self) -> Option<Output> {
        let mode = self.mode.filter(|_| self.complete)?;
        let upright = self.turn.upright(mode);
        let (x, y) = self.place.unwrap_or(self.corner);
        let (width, height) = self
            .size
            .unwrap_or((upright.width / self.factor, upright.height / self.factor));
        let connector = if self.connector.is_empty() {
            format!("output-{}", self.proxy.id().protocol_id())
        } else {
            self.connector.clone()
        };
        let label = if self.description.is_empty() {
            connector.clone()
        } else {
            self.description.clone()
        };
        Some(Output {
            connector,
            label,
            hardware: self.hardware.clone(),
            mode,
            turn: self.turn,
            logical: Logical {
                x,
                y,
                width,
                height,
            },
        })
    }

    fn release(&self) {
        if let Some(details) = &self.details {
            details.destroy();
        }
        if let Some(power) = &self.power {
            power.destroy();
        }
        if self.proxy.version() >= 3 {
            self.proxy.release();
        }
    }
}

impl Wire {
    pub(super) fn output_removed(&mut self, name: u32) {
        self.cursors.remove(&name);
        self.cursor.forget(name);
        if let Some(slot) = self.outputs.remove(&name) {
            slot.release();
        }
    }

    pub(super) fn lay_out(&mut self) {
        for (name, slot) in &mut self.outputs {
            if slot.details.is_none()
                && let Some(manager) = &self.globals.xdg_outputs
            {
                slot.complete = false;
                slot.details = Some(manager.get_xdg_output(&slot.proxy, &self.queue, *name));
            }
            if slot.power.is_none()
                && let Some(manager) = &self.globals.power
            {
                slot.power = Some(manager.get_output_power(&slot.proxy, &self.queue, *name));
            }
        }
        self.follow_cursors();
        if self.outputs.values().any(|slot| !slot.complete) {
            return;
        }
        let layout = Layout::new(
            self.outputs
                .values()
                .filter_map(OutputSlot::finished)
                .collect(),
        );
        if self.published && layout == self.layout {
            return;
        }
        self.published = true;
        self.layout = layout;
        self.drop_missing_screens();
        self.view.send_modify(|view| {
            view.displays = self.layout.displays();
            view.layout = Some(self.layout.clone());
        });
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<WlOutput, u32> for Wire {
    fn event(
        wire: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        name: &u32,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        let Some(slot) = wire.outputs.get_mut(name) else {
            tracing::debug!(output = name, "an event for a display that is gone");
            return;
        };
        match event {
            wl_output::Event::Geometry {
                x,
                y,
                make,
                model,
                transform,
                ..
            } => {
                slot.corner = (x, y);
                slot.hardware = format!("{make}|{model}");
                let raw = match transform {
                    WEnum::Value(value) => u32::from(value),
                    WEnum::Unknown(value) => value,
                };
                if let Some(turn) = Turn::from_wire(raw) {
                    slot.turn = turn;
                }
            }
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                slot.mode = u32::try_from(width)
                    .ok()
                    .zip(u32::try_from(height).ok())
                    .map(|(width, height)| Extent { width, height });
            }
            wl_output::Event::Scale { factor } => {
                slot.factor = u32::try_from(factor).map_or(1, |factor| factor.max(1));
            }
            wl_output::Event::Name { name } => slot.connector = name,
            wl_output::Event::Description { description } => slot.description = description,
            wl_output::Event::Done => slot.complete = true,
            _ => {}
        }
        if output.version() < 2 {
            slot.complete = true;
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<ZxdgOutputV1, u32> for Wire {
    fn event(
        wire: &mut Self,
        details: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        name: &u32,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        let Some(slot) = wire.outputs.get_mut(name) else {
            tracing::debug!(output = name, "details of a display that is gone");
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => slot.place = Some((x, y)),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                slot.size = u32::try_from(width).ok().zip(u32::try_from(height).ok());
            }
            zxdg_output_v1::Event::Name { name } if slot.connector.is_empty() => {
                slot.connector = name;
            }
            zxdg_output_v1::Event::Description { description } if slot.description.is_empty() => {
                slot.description = description;
            }
            zxdg_output_v1::Event::Done if details.version() < 3 => slot.complete = true,
            _ => {}
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "newer versions of the protocol add events"
)]
impl Dispatch<ZwlrOutputPowerV1, u32> for Wire {
    fn event(
        wire: &mut Self,
        power: &ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        name: &u32,
        _connection: &Connection,
        _queue: &QueueHandle<Self>,
    ) {
        let Some(slot) = wire.outputs.get_mut(name) else {
            tracing::debug!(output = name, "power of a display that is gone");
            return;
        };
        match event {
            zwlr_output_power_v1::Event::Mode {
                mode: WEnum::Value(mode),
            } => slot.asleep = mode == Mode::Off,
            zwlr_output_power_v1::Event::Failed => {
                power.destroy();
                slot.asleep = false;
            }
            _ => {}
        }
    }
}
