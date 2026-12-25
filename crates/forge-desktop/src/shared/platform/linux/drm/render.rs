use super::compose::{Canvas, readable};
use artisan_api::desktop::shared::Extent;
use desktop_service::platform::linux::device::{Blend, Layer, Levels, Matrix, Slab, Turn};
use memmap2::MmapOptions;
use rustix::{
    fs::{SeekFrom, seek},
    ioctl::{Opcode, Setter, ioctl, opcode},
};
use std::{
    os::fd::{AsFd, AsRawFd, OwnedFd},
    ptr::NonNull,
};

const SYNC: Opcode = opcode::write::<u64>(b'b', 0);
const READ_STARTS: u64 = 1;
const READ_ENDS: u64 = 1 | 4;
const LINEAR: u64 = 0;
const UNSTATED: u64 = 0x00ff_ffff_ffff_ffff;

#[derive(Debug, thiserror::Error)]
pub(super) enum RenderError {
    #[error("measure picture memory")]
    Measure(#[source] rustix::io::Errno),
    #[error("map {bytes} bytes of picture memory")]
    Map {
        bytes: usize,
        #[source]
        source: std::io::Error,
    },
    #[error("the picture memory is smaller than its layout")]
    Short,
    #[error("layer {framebuffer} came with {memory} buffers for {slabs} planes")]
    Memory {
        framebuffer: u32,
        memory: usize,
        slabs: usize,
    },
    #[error(
        "no graphics driver reads this picture memory ({step}, format {format:#x}, layout {modifier:x?})"
    )]
    Driver {
        step: &'static str,
        format: u32,
        modifier: Option<u64>,
    },
}

#[repr(C)]
struct RawLayer {
    memory: [i32; 4],
    offsets: [u32; 4],
    pitches: [u32; 4],
    planes: u32,
    format: u32,
    width: u32,
    height: u32,
    modifier: u64,
    tiled: i32,
    matrix: i32,
    full_range: i32,
    blend: i32,
    alpha: f32,
    corners: [f32; 8],
    samples: [f32; 8],
}

#[repr(C)]
struct RawRenderer {
    private: [u8; 0],
}

unsafe extern "C" {
    fn artisan_renderer_open(
        index: i32,
        opened: *mut *mut RawRenderer,
        software: *mut i32,
        count: *mut i32,
    ) -> i32;
    fn artisan_renderer_draw(
        renderer: *mut RawRenderer,
        layers: *const RawLayer,
        count: u32,
        width: u32,
        height: u32,
        background: f32,
        pixels: *mut u8,
    ) -> i32;
    fn artisan_renderer_close(renderer: *mut RawRenderer);
}

#[derive(Debug)]
struct Driver {
    raw: NonNull<RawRenderer>,
    software: bool,
}

unsafe impl Send for Driver {}

impl Drop for Driver {
    fn drop(&mut self) {
        unsafe { artisan_renderer_close(self.raw.as_ptr()) };
    }
}

const fn step(number: i32) -> &'static str {
    match number {
        1 => "the EGL library is missing",
        2 => "no graphics device",
        3 => "no graphics context",
        4 => "the shader did not compile",
        5 => "no drawing target",
        6 => "the memory was not imported",
        _ => "drawing failed",
    }
}

impl Driver {
    fn all() -> Vec<Self> {
        let mut drivers = Vec::new();
        let (mut index, mut count) = (0, 1);
        while index < count {
            let mut opened = std::ptr::null_mut();
            let mut software = 0;
            let failed = unsafe {
                artisan_renderer_open(index, &raw mut opened, &raw mut software, &raw mut count)
            };
            if let Some(raw) = NonNull::new(opened).filter(|_| failed == 0) {
                drivers.push(Self {
                    raw,
                    software: software != 0,
                });
            } else {
                tracing::info!(index, reason = step(failed), "skip a graphics driver");
            }
            index += 1;
        }
        drivers.sort_by_key(|driver| driver.software);
        drivers
    }
}

#[derive(Debug)]
struct Mapped<'a> {
    memory: &'a OwnedFd,
    map: memmap2::Mmap,
}

fn sync(memory: impl AsFd, flags: u64) {
    if let Err(error) = unsafe { ioctl(memory, Setter::<SYNC, u64>::new(flags)) } {
        tracing::trace!(%error, "picture memory needs no synchronisation");
    }
}

impl<'a> Mapped<'a> {
    fn new(memory: &'a OwnedFd, layer: &Layer) -> Result<Self, RenderError> {
        let Slab { offset, pitch } = layer.buffer.slabs[0];
        let bytes = offset as usize + pitch as usize * layer.buffer.area.height as usize;
        let size = seek(memory, SeekFrom::End(0)).map_err(RenderError::Measure)?;
        if u64::try_from(bytes).expect("invariant: usize fits in u64") > size {
            return Err(RenderError::Short);
        }
        let map = unsafe { MmapOptions::new().len(bytes).map(memory) }
            .map_err(|source| RenderError::Map { bytes, source })?;
        sync(memory, READ_STARTS);
        Ok(Self { memory, map })
    }
}

impl Drop for Mapped<'_> {
    fn drop(&mut self) {
        sync(self.memory, READ_ENDS);
    }
}

#[derive(Debug, Default)]
pub(super) struct Renderer {
    drivers: Option<Vec<Driver>>,
}

fn share<'a>(
    layers: &'a [Layer],
    memory: &'a [OwnedFd],
) -> Result<Vec<(&'a Layer, &'a [OwnedFd])>, RenderError> {
    let mut rest = memory;
    layers
        .iter()
        .map(|layer| {
            let slabs = layer.buffer.slabs.len();
            let (own, others) = rest
                .split_at_checked(slabs)
                .filter(|_| (1..=4).contains(&slabs))
                .ok_or(RenderError::Memory {
                    framebuffer: layer.buffer.framebuffer,
                    memory: rest.len(),
                    slabs,
                })?;
            rest = others;
            Ok((layer, own))
        })
        .collect()
}

pub(super) fn corners(target: [f32; 4], canvas: (f32, f32)) -> [f32; 8] {
    let [x, y, width, height] = target;
    let across = |x: f32| (x / canvas.0).mul_add(2.0, -1.0);
    let down = |y: f32| (y / canvas.1).mul_add(2.0, -1.0);
    let (left, right) = (across(x), across(x + width));
    let (top, bottom) = (down(y), down(y + height));
    [left, top, right, top, left, bottom, right, bottom]
}

pub(super) fn samples(source: [f32; 4], turn: Turn, mirror_x: bool, mirror_y: bool) -> [f32; 8] {
    let [x, y, width, height] = source;
    let mut result = [0.0; 8];
    for (index, (across, down)) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        let (across, down): (f32, f32) = (across, down);
        let (mut column, mut line) = match turn {
            Turn::None => (across, down),
            Turn::Quarter => (1.0 - down, across),
            Turn::Half => (1.0 - across, 1.0 - down),
            Turn::ThreeQuarters => (down, 1.0 - across),
        };
        if mirror_x {
            column = 1.0 - column;
        }
        if mirror_y {
            line = 1.0 - line;
        }
        result[index * 2] = column.mul_add(width, x);
        result[index * 2 + 1] = line.mul_add(height, y);
    }
    result
}

#[expect(
    clippy::cast_precision_loss,
    reason = "display sizes are far below the precision of f32"
)]
fn raw(layer: &Layer, memory: &[OwnedFd], canvas: Extent) -> RawLayer {
    let each = |pick: fn(&Slab) -> u32| {
        std::array::from_fn(|index| layer.buffer.slabs.get(index).map_or(0, pick))
    };
    let area = layer.buffer.area;
    let fixed = |value: u32, whole: u32| value as f32 / 65536.0 / whole.max(1) as f32;
    let source = [
        fixed(layer.source.x, area.width),
        fixed(layer.source.y, area.height),
        fixed(layer.source.width, area.width),
        fixed(layer.source.height, area.height),
    ];
    let target = [
        layer.target.x as f32,
        layer.target.y as f32,
        layer.target.width as f32,
        layer.target.height as f32,
    ];
    let modifier = layer.buffer.modifier.filter(|value| *value != UNSTATED);
    RawLayer {
        memory: std::array::from_fn(|index| memory.get(index).map_or(-1, AsRawFd::as_raw_fd)),
        offsets: each(|slab| slab.offset),
        pitches: each(|slab| slab.pitch),
        planes: u32::try_from(layer.buffer.slabs.len()).expect("invariant: at most four planes"),
        format: layer.buffer.format,
        width: area.width,
        height: area.height,
        modifier: modifier.unwrap_or(LINEAR),
        tiled: i32::from(modifier.is_some()),
        matrix: match layer.matrix {
            Matrix::Bt601 => 0,
            Matrix::Bt709 => 1,
            Matrix::Bt2020 => 2,
        },
        full_range: i32::from(layer.levels == Levels::Full),
        blend: match layer.blend {
            Blend::Premultiplied => 0,
            Blend::Coverage => 1,
            Blend::Opaque => 2,
        },
        alpha: f32::from(layer.alpha) / f32::from(u16::MAX),
        corners: corners(target, (canvas.width as f32, canvas.height as f32)),
        samples: samples(
            source,
            layer.orientation.turn,
            layer.orientation.mirror_x,
            layer.orientation.mirror_y,
        ),
    }
}

impl Renderer {
    fn mapped(
        parts: &[(&Layer, &[OwnedFd])],
        extent: Extent,
        background: [u8; 4],
    ) -> Result<Vec<u8>, RenderError> {
        let mut canvas = Canvas::new(extent, background);
        for (layer, memory) in parts {
            let mapped = Mapped::new(&memory[0], layer)?;
            if !canvas.draw(layer, &mapped.map) {
                return Err(RenderError::Short);
            }
        }
        Ok(canvas.bgra)
    }

    fn driven(
        &mut self,
        parts: &[(&Layer, &[OwnedFd])],
        extent: Extent,
        background: [u8; 4],
        software: bool,
    ) -> Result<Vec<u8>, RenderError> {
        let layers: Vec<_> = parts
            .iter()
            .map(|(layer, memory)| raw(layer, memory, extent))
            .collect();
        let count = u32::try_from(layers.len()).expect("invariant: a display has few planes");
        let mut pixels = vec![0; extent.width as usize * extent.height as usize * 4];
        let mut last = step(2);
        let drivers = self.drivers.get_or_insert_with(Driver::all);
        for index in 0..drivers.len() {
            if drivers[index].software && !software {
                continue;
            }
            let failed = unsafe {
                artisan_renderer_draw(
                    drivers[index].raw.as_ptr(),
                    layers.as_ptr(),
                    count,
                    extent.width,
                    extent.height,
                    f32::from(background[3]) / 255.0,
                    pixels.as_mut_ptr(),
                )
            };
            if failed == 0 {
                drivers.swap(0, index);
                return Ok(pixels);
            }
            last = step(failed);
        }
        let first = parts.first().map(|(layer, _)| &layer.buffer);
        Err(RenderError::Driver {
            step: last,
            format: first.map_or(0, |buffer| buffer.format),
            modifier: first.and_then(|buffer| buffer.modifier),
        })
    }

    pub(super) fn draw(
        &mut self,
        layers: &[Layer],
        memory: &[OwnedFd],
        extent: Extent,
        background: [u8; 4],
    ) -> Result<Vec<u8>, RenderError> {
        let parts = share(layers, memory)?;
        let plain = parts.iter().all(|(layer, _)| readable(layer));
        match self.driven(&parts, extent, background, !plain) {
            Err(error) if plain => {
                tracing::trace!(error = %diagnostics::chain(&error), "read picture memory directly");
                Self::mapped(&parts, extent, background)
            }
            result => result,
        }
    }

    pub(super) fn small(
        layer: &Layer,
        memory: &[OwnedFd],
        extent: Extent,
    ) -> Result<Vec<u8>, RenderError> {
        let layers = std::slice::from_ref(layer);
        let parts = share(layers, memory)?;
        Self::mapped(&parts, extent, [0; 4])
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/drm/render.rs"]
mod tests;
