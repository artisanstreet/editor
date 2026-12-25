#[derive(Debug, Default)]
pub(super) struct Planes {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) luma: Vec<u8>,
    pub(super) blue: Vec<u8>,
    pub(super) red: Vec<u8>,
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "limited range BT.709 keeps every value inside a byte"
)]
const fn luma(blue: i32, green: i32, red: i32) -> u8 {
    ((11966 * red + 40254 * green + 4064 * blue + (16 << 16) + (1 << 15)) >> 16) as u8
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "limited range BT.709 keeps every value inside a byte"
)]
const fn chroma(blue: i32, green: i32, red: i32) -> (u8, u8) {
    let half = (128 << 18) + (1 << 17);
    (
        ((-6596 * red - 22189 * green + 28784 * blue + half) >> 18) as u8,
        ((28784 * red - 26145 * green - 2639 * blue + half) >> 18) as u8,
    )
}

fn split(pixel: [u8; 4]) -> (i32, i32, i32) {
    let [blue, green, red, _] = pixel;
    (i32::from(blue), i32::from(green), i32::from(red))
}

fn bands(rows: usize) -> usize {
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(4));
    rows.div_ceil(workers).next_multiple_of(2)
}

impl Planes {
    pub(super) fn fill(&mut self, size: (u32, u32), bgrx: &[u8]) {
        let (across, down) = (size.0 as usize, size.1 as usize);
        self.width = across.next_multiple_of(2);
        self.height = down.next_multiple_of(2);
        self.luma.resize(self.width * self.height, 0);
        self.blue.resize(self.width * self.height / 4, 0);
        self.red.resize(self.width * self.height / 4, 0);
        let band = bands(self.height);
        let width = self.width;
        let parts = self
            .luma
            .chunks_mut(width * band)
            .zip(self.blue.chunks_mut(width / 2 * (band / 2)))
            .zip(self.red.chunks_mut(width / 2 * (band / 2)));
        std::thread::scope(|scope| {
            for (index, ((luma, blue), red)) in parts.enumerate() {
                scope.spawn(move || {
                    convert(bgrx, (across, down), index * band, width, luma, blue, red);
                });
            }
        });
    }
}

fn convert(
    bgrx: &[u8],
    (across, down): (usize, usize),
    first: usize,
    width: usize,
    luma_out: &mut [u8],
    blue_out: &mut [u8],
    red_out: &mut [u8],
) {
    let line = |y: usize| {
        let start = y.min(down - 1) * across * 4;
        bgrx[start..start + across * 4].as_chunks::<4>().0
    };
    for (index, row) in luma_out.chunks_exact_mut(width).enumerate() {
        let source = line(first + index);
        for (out, pixel) in row.iter_mut().zip(source) {
            let (blue, green, red) = split(*pixel);
            *out = luma(blue, green, red);
        }
        if across < width {
            row[across] = row[across - 1];
        }
    }
    let chroma_rows = blue_out
        .chunks_exact_mut(width / 2)
        .zip(red_out.chunks_exact_mut(width / 2));
    for (index, (blue_row, red_row)) in chroma_rows.enumerate() {
        let upper = line(first + index * 2);
        let lower = line(first + index * 2 + 1);
        for (x, (blue_out, red_out)) in blue_row.iter_mut().zip(red_row).enumerate() {
            let right = (x * 2 + 1).min(across - 1);
            let mut sum = (0, 0, 0);
            for pixel in [upper[x * 2], upper[right], lower[x * 2], lower[right]] {
                let (blue, green, red) = split(pixel);
                sum = (sum.0 + blue, sum.1 + green, sum.2 + red);
            }
            (*blue_out, *red_out) = chroma(sum.0, sum.1, sum.2);
        }
    }
}

#[cfg(test)]
#[path = "../../../../../tests/shared/platform/linux/video/yuv.rs"]
mod tests;
