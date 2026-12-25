use artisan_api::desktop::shared::Extent;

struct Plane<'a> {
    bytes: &'a [u8],
    stride: usize,
    step: usize,
}

pub(super) struct Planes<'a> {
    luma: Plane<'a>,
    blue: Plane<'a>,
    red: Plane<'a>,
}

impl<'a> Plane<'a> {
    fn row(&self, row: usize, samples: usize) -> Option<impl Iterator<Item = i32> + Clone + 'a> {
        let start = self.stride.checked_mul(row)?;
        let last = samples.checked_sub(1)?.checked_mul(self.step)?;
        if last >= self.stride {
            return None;
        }
        let row = self.bytes.get(start..=start.checked_add(last)?)?;
        Some(row.iter().step_by(self.step).copied().map(i32::from))
    }
}

impl<'a> Planes<'a> {
    #[cfg(any(windows, test))]
    pub(super) fn interleaved(bytes: &'a [u8], stride: usize, rows: usize) -> Option<Self> {
        let (luma, chroma) = bytes.split_at_checked(stride.checked_mul(rows)?)?;
        let every_other = |bytes| Plane {
            bytes,
            stride,
            step: 2,
        };
        Some(Self {
            luma: Plane {
                bytes: luma,
                stride,
                step: 1,
            },
            blue: every_other(chroma),
            red: every_other(chroma.get(1..)?),
        })
    }

    #[cfg(any(target_os = "linux", test))]
    pub(super) const fn separate(
        (luma, blue, red): (&'a [u8], &'a [u8], &'a [u8]),
        (luma_stride, blue_stride, red_stride): (usize, usize, usize),
    ) -> Self {
        const fn plane(bytes: &[u8], stride: usize) -> Plane<'_> {
            Plane {
                bytes,
                stride,
                step: 1,
            }
        }
        Self {
            luma: plane(luma, luma_stride),
            blue: plane(blue, blue_stride),
            red: plane(red, red_stride),
        }
    }
}

fn channel(value: i32) -> u8 {
    u8::try_from((value >> 16).clamp(0, 255)).expect("invariant: the channel was clamped to a byte")
}

pub(super) fn to_rgba(planes: &Planes<'_>, extent: Extent) -> Option<Vec<u8>> {
    let (width, height) = (extent.width as usize, extent.height as usize);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let luma = planes.luma.row(y, width)?;
        let blue = planes.blue.row(y / 2, width.div_ceil(2))?;
        let red = planes.red.row(y / 2, width.div_ceil(2))?;
        let chroma = blue.zip(red).flat_map(|pair| [pair, pair]);
        for (luma, (blue, red)) in luma.zip(chroma) {
            let (blue, red) = (blue - 128, red - 128);
            let light = (luma - 16) * 76_309 + 32_768;
            rgba.extend([
                channel(light + 117_489 * red),
                channel(light - 13_975 * blue - 34_925 * red),
                channel(light + 138_438 * blue),
                255,
            ]);
        }
    }
    Some(rgba)
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/yuv.rs"]
mod tests;
