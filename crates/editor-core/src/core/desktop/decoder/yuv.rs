use artisan_api::desktop::shared::Extent;

struct Plane<'a> {
    bytes: &'a [u8],
    stride: usize,
}

enum Chroma<'a> {
    #[cfg(any(windows, test))]
    Interleaved(Plane<'a>),
    #[cfg(any(target_os = "linux", test))]
    Separate { blue: Plane<'a>, red: Plane<'a> },
}

pub(super) struct Planes<'a> {
    luma: Plane<'a>,
    chroma: Chroma<'a>,
}

impl<'a> Plane<'a> {
    fn row(&self, row: usize, samples: usize) -> Option<&'a [u8]> {
        if samples == 0 || samples > self.stride {
            return None;
        }
        let start = self.stride.checked_mul(row)?;
        self.bytes.get(start..start.checked_add(samples)?)
    }
}

impl<'a> Planes<'a> {
    #[cfg(any(windows, test))]
    pub(super) fn interleaved(bytes: &'a [u8], stride: usize, rows: usize) -> Option<Self> {
        let (luma, chroma) = bytes.split_at_checked(stride.checked_mul(rows)?)?;
        Some(Self {
            luma: Plane {
                bytes: luma,
                stride,
            },
            chroma: Chroma::Interleaved(Plane {
                bytes: chroma,
                stride,
            }),
        })
    }

    #[cfg(any(target_os = "linux", test))]
    pub(super) const fn separate(
        (luma, blue, red): (&'a [u8], &'a [u8], &'a [u8]),
        (luma_stride, blue_stride, red_stride): (usize, usize, usize),
    ) -> Self {
        Self {
            luma: Plane {
                bytes: luma,
                stride: luma_stride,
            },
            chroma: Chroma::Separate {
                blue: Plane {
                    bytes: blue,
                    stride: blue_stride,
                },
                red: Plane {
                    bytes: red,
                    stride: red_stride,
                },
            },
        }
    }
}

fn channel(value: i32) -> u8 {
    u8::try_from((value >> 16).clamp(0, 255)).expect("invariant: the channel was clamped to a byte")
}

fn pixel(luma: u8, blue: u8, red: u8) -> [u8; 4] {
    let (blue, red) = (i32::from(blue) - 128, i32::from(red) - 128);
    let light = (i32::from(luma) - 16) * 76_309 + 32_768;
    [
        channel(light + 117_489 * red),
        channel(light - 13_975 * blue - 34_925 * red),
        channel(light + 138_438 * blue),
        255,
    ]
}

fn write_row(row: &mut [[u8; 4]], luma: &[u8], mut chroma: impl Iterator<Item = [u8; 2]>) {
    let (pairs, last) = row.as_chunks_mut::<2>();
    let (light, tail) = luma.as_chunks::<2>();
    for ((pair, y), [blue, red]) in pairs.iter_mut().zip(light).zip(&mut chroma) {
        pair[0] = pixel(y[0], blue, red);
        pair[1] = pixel(y[1], blue, red);
    }
    if let ([out], [y]) = (last, tail) {
        let [blue, red] = chroma
            .next()
            .expect("invariant: the final odd pixel has its own chroma sample");
        *out = pixel(*y, blue, red);
    }
}

pub(super) fn to_rgba(planes: &Planes<'_>, extent: Extent) -> Option<Vec<u8>> {
    let (width, height) = (extent.width as usize, extent.height as usize);
    planes.luma.row(height.checked_sub(1)?, width)?;
    let mut rgba = vec![[0; 4]; width * height];
    let samples = width.div_ceil(2);
    for (y, row) in rgba.chunks_exact_mut(width).enumerate() {
        let luma = planes.luma.row(y, width)?;
        match &planes.chroma {
            #[cfg(any(windows, test))]
            Chroma::Interleaved(plane) => {
                let chroma = plane.row(y / 2, samples * 2)?.as_chunks::<2>().0;
                write_row(row, luma, chroma.iter().copied());
            }
            #[cfg(any(target_os = "linux", test))]
            Chroma::Separate { blue, red } => {
                let blue = blue.row(y / 2, samples)?;
                let red = red.row(y / 2, samples)?;
                write_row(row, luma, blue.iter().zip(red).map(|(&u, &v)| [u, v]));
            }
        }
    }
    Some(rgba.into_flattened())
}

#[cfg(test)]
#[path = "../../../../tests/core/desktop/decoder/yuv.rs"]
mod tests;
