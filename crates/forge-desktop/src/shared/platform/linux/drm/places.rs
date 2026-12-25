use crate::shared::platform::linux::compositor::layout::{Layout, Logical, Output, Turn};
use artisan_api::desktop::shared::{DisplayId, Extent};
use desktop_service::platform::linux::device::{self, Area, Connector, Light};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Placed {
    pub id: DisplayId,
    pub connector: Connector,
    pub mode: Extent,
    pub turn: Turn,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Places {
    pub layout: Layout,
    pub placed: Vec<Placed>,
}

fn plain(connector: &str) -> String {
    connector.replacen("-A-", "-", 1)
}

fn beside(outputs: &[Output]) -> i32 {
    outputs
        .iter()
        .map(|output| output.logical.x + output.logical.width.cast_signed())
        .max()
        .unwrap_or(0)
}

const fn extent(area: Area) -> Extent {
    Extent {
        width: area.width,
        height: area.height,
    }
}

impl Places {
    pub(super) fn new(seen: &[device::Output], arranged: &Layout) -> Self {
        let mut outputs = Vec::new();
        let mut placed = Vec::new();
        for output in seen {
            let Light::Lit(area) = output.light else {
                continue;
            };
            let mode = extent(area);
            let known = arranged
                .outputs()
                .iter()
                .find(|known| plain(&known.connector) == plain(&output.connector.0));
            let (turn, logical) = known.map_or_else(
                || {
                    let logical = Logical {
                        x: beside(&outputs),
                        y: 0,
                        width: mode.width,
                        height: mode.height,
                    };
                    (Turn::default(), logical)
                },
                |known| (known.turn, known.logical),
            );
            let output_known = Output {
                connector: output.connector.0.clone(),
                label: output.name.clone(),
                hardware: output.hardware.clone(),
                mode,
                turn,
                logical,
            };
            placed.push(Placed {
                id: output_known.id(),
                connector: output.connector.clone(),
                mode,
                turn,
            });
            outputs.push(output_known);
        }
        Self {
            layout: Layout::new(outputs),
            placed,
        }
    }

    pub(super) fn find(&self, id: DisplayId) -> Option<&Placed> {
        self.placed.iter().find(|placed| placed.id == id)
    }

    pub(super) fn on(&self, connector: &Connector) -> Option<&Placed> {
        self.placed
            .iter()
            .find(|placed| placed.connector == *connector)
    }
}

pub(super) const fn upright(turn: Turn, mode: Extent, (column, line): (i32, i32)) -> (i32, i32) {
    let whole = turn.upright(mode);
    let right = whole.width.cast_signed() - 1;
    let bottom = whole.height.cast_signed() - 1;
    match (turn.mirrored, turn.quarters) {
        (false, 0) => (column, line),
        (false, 1) => (right - line, column),
        (false, 2) => (right - column, bottom - line),
        (false, _) => (line, bottom - column),
        (true, 0) => (right - column, line),
        (true, 1) => (line, column),
        (true, 2) => (column, bottom - line),
        (true, _) => (right - line, bottom - column),
    }
}

pub(super) fn turned(pixels: Vec<u8>, size: Extent, turn: Turn) -> (Vec<u8>, Extent) {
    if turn == Turn::default() {
        return (pixels, size);
    }
    let whole = turn.upright(size);
    let across = whole.width as usize;
    let mut result = vec![[0; 4]; across * whole.height as usize];
    let row = size.width as usize * 4;
    for (line, source) in (0..size.height.cast_signed()).zip(pixels.chunks_exact(row)) {
        for (column, pixel) in (0..size.width.cast_signed()).zip(source.as_chunks::<4>().0) {
            let (x, y) = upright(turn, size, (column, line));
            result[y.unsigned_abs() as usize * across + x.unsigned_abs() as usize] = *pixel;
        }
    }
    (result.into_flattened(), whole)
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/places.rs"]
mod tests;
