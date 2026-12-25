use super::engine::XError;
use crate::shared::platform::linux::compositor::layout::{Layout, Logical, Output, Turn};
use artisan_api::desktop::shared::{At, DisplayId, Extent};
use x11rb::{
    protocol::{
        randr::{ConnectionExt as _, MonitorInfo, Output as RandrOutput, Rotation},
        xproto::{AtomEnum, ConnectionExt as _, Window},
    },
    resource_manager::new_from_resource_manager,
    rust_connection::RustConnection,
};

const EDID_WORDS: u32 = 64;

fn hardware(display: &RustConnection, output: RandrOutput) -> Result<String, XError> {
    let edid = display.intern_atom(false, b"EDID")?.reply()?.atom;
    let found = display
        .randr_get_output_property(output, edid, AtomEnum::ANY, 0, EDID_WORDS, false, false)?
        .reply()?;
    Ok(found.data.get(8..18).map_or_else(String::new, hex::encode))
}

fn percent(display: &RustConnection) -> Result<u32, XError> {
    let dots = new_from_resource_manager(display)?
        .and_then(
            |resources| match resources.get_value::<f64>("Xft.dpi", "") {
                Ok(dots) => dots,
                Err(error) => {
                    tracing::debug!(%error, "the X11 text size is not a number");
                    None
                }
            },
        )
        .unwrap_or(96.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to a small positive range"
    )]
    let percent = (dots * 100.0 / 96.0).round().clamp(25.0, 1000.0) as u32;
    Ok(percent)
}

fn turn(display: &RustConnection, output: RandrOutput) -> Result<Turn, XError> {
    let crtc = display.randr_get_output_info(output, 0)?.reply()?.crtc;
    if crtc == 0 {
        return Ok(Turn::default());
    }
    let rotation = display.randr_get_crtc_info(crtc, 0)?.reply()?.rotation;
    let quarters = if rotation.contains(Rotation::ROTATE90) {
        1
    } else if rotation.contains(Rotation::ROTATE180) {
        2
    } else if rotation.contains(Rotation::ROTATE270) {
        3
    } else {
        0
    };
    Ok(Turn {
        quarters,
        mirrored: rotation.intersects(Rotation::REFLECT_X | Rotation::REFLECT_Y),
    })
}

const fn along(start: i32, pixel: u32, length: u32) -> i32 {
    let last = length.saturating_sub(1);
    start + (if pixel < last { pixel } else { last }).cast_signed()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Monitor {
    pub(super) id: DisplayId,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) extent: Extent,
}

impl Monitor {
    pub(super) const fn root(&self, x: u32, y: u32) -> (i32, i32) {
        (
            along(self.x, x, self.extent.width),
            along(self.y, y, self.extent.height),
        )
    }

    fn inside(&self, x: i32, y: i32) -> Option<At> {
        let x = u32::try_from(x - self.x).ok()?;
        let y = u32::try_from(y - self.y).ok()?;
        (x < self.extent.width && y < self.extent.height).then_some(At {
            display: self.id,
            x,
            y,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Arrangement {
    monitors: Vec<Monitor>,
    pub(super) layout: Layout,
    pub(super) percent: u32,
}

impl Arrangement {
    pub(super) fn find(&self, id: DisplayId) -> Option<&Monitor> {
        self.monitors.iter().find(|monitor| monitor.id == id)
    }

    pub(super) fn first(&self) -> Option<&Monitor> {
        self.monitors.first()
    }

    pub(super) fn at(&self, x: i32, y: i32) -> Option<At> {
        self.monitors
            .iter()
            .find_map(|monitor| monitor.inside(x, y))
    }

    pub(super) fn new(percent: u32, outputs: Vec<(Output, (i32, i32))>) -> Self {
        let scaled = |length: u32| (length * 100 / percent).max(1);
        let moved = |start: i32| {
            i32::try_from(i64::from(start) * 100 / i64::from(percent))
                .expect("invariant: X11 positions are 16 bits")
        };
        let monitors = outputs
            .iter()
            .map(|(output, (x, y))| Monitor {
                id: output.id(),
                x: *x,
                y: *y,
                extent: output.pixels(),
            })
            .collect();
        let layout = outputs
            .into_iter()
            .map(|(output, (x, y))| {
                let pixels = output.pixels();
                Output {
                    logical: Logical {
                        x: moved(x),
                        y: moved(y),
                        width: scaled(pixels.width),
                        height: scaled(pixels.height),
                    },
                    ..output
                }
            })
            .collect();
        Self {
            monitors,
            layout: Layout::new(layout),
            percent,
        }
    }
}

fn output(display: &RustConnection, monitor: &MonitorInfo) -> Result<(Output, (i32, i32)), XError> {
    let name = display.get_atom_name(monitor.name)?.reply()?.name;
    let connector = String::from_utf8_lossy(&name).into_owned();
    let (hardware, turn) = match monitor.outputs.first() {
        Some(output) => (hardware(display, *output)?, turn(display, *output)?),
        None => (String::new(), Turn::default()),
    };
    let (width, height) = (u32::from(monitor.width), u32::from(monitor.height));
    let output = Output {
        connector: connector.clone(),
        label: connector,
        hardware,
        mode: turn.upright(Extent { width, height }),
        turn,
        logical: Logical {
            x: 0,
            y: 0,
            width,
            height,
        },
    };
    Ok((output, (i32::from(monitor.x), i32::from(monitor.y))))
}

pub(super) fn arrangement(display: &RustConnection, root: Window) -> Result<Arrangement, XError> {
    let mut monitors = display.randr_get_monitors(root, true)?.reply()?.monitors;
    monitors.sort_by_key(|monitor| !monitor.primary);
    let outputs: Result<Vec<_>, _> = monitors
        .iter()
        .map(|monitor| output(display, monitor))
        .collect();
    Ok(Arrangement::new(percent(display)?, outputs?))
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/x11/monitors.rs"]
mod tests;
