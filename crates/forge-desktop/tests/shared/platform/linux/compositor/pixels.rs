use super::*;

const WIDE: Extent = Extent {
    width: 3,
    height: 2,
};

fn numbered(extent: Extent) -> Vec<u8> {
    (0..extent.width * extent.height)
        .flat_map(|index| [u8::try_from(index).unwrap(), 0, 0, 0])
        .collect()
}

fn seen(turn: u32) -> (u32, Vec<u8>) {
    let raster = Raster {
        extent: WIDE,
        stride: 12,
        coding: Coding::Bgrx,
        bottom_up: false,
    };
    let surface = raster
        .upright(&numbered(WIDE), Turn::from_wire(turn).unwrap())
        .unwrap();
    let first = surface.bytes().as_chunks::<4>().0.iter().map(|p| p[0]);
    (surface.size().dimensions().0, first.collect())
}

#[test]
fn every_display_turn_is_undone() {
    let expected: [(u32, [u8; 6]); 8] = [
        (3, [0, 1, 2, 3, 4, 5]),
        (2, [3, 0, 4, 1, 5, 2]),
        (3, [5, 4, 3, 2, 1, 0]),
        (2, [2, 5, 1, 4, 0, 3]),
        (3, [2, 1, 0, 5, 4, 3]),
        (2, [0, 3, 1, 4, 2, 5]),
        (3, [3, 4, 5, 0, 1, 2]),
        (2, [5, 2, 4, 1, 3, 0]),
    ];
    for (turn, (width, pixels)) in (0..).zip(expected) {
        assert_eq!(seen(turn), (width, pixels.to_vec()), "turn {turn}");
    }
}

#[test]
fn each_pixel_format_shows_the_same_orange() {
    let orange = [0x20, 0x80, 0xff, 0xff];
    let ten = |high: u32, middle: u32, low: u32| {
        (high << 22 | middle << 12 | low << 2)
            .to_le_bytes()
            .to_vec()
    };
    for (coding, raw) in [
        (Coding::Bgrx, vec![0x20, 0x80, 0xff, 0xff]),
        (Coding::Rgbx, vec![0xff, 0x80, 0x20, 0x00]),
        (Coding::Bgr, vec![0x20, 0x80, 0xff, 0x00]),
        (Coding::Rgb, vec![0xff, 0x80, 0x20, 0x00]),
        (Coding::Bgrx10, ten(0xff, 0x80, 0x20)),
        (Coding::Rgbx10, ten(0x20, 0x80, 0xff)),
    ] {
        let raster = Raster {
            extent: Extent {
                width: 1,
                height: 1,
            },
            stride: coding.stride(1),
            coding,
            bottom_up: false,
        };
        let surface = raster.upright(&raw, Turn::default()).unwrap();
        assert_eq!(surface.bytes(), orange, "{coding:?}");
    }
}

#[test]
fn padding_and_reversed_rows_are_removed() {
    let raster = Raster {
        extent: Extent {
            width: 1,
            height: 2,
        },
        stride: 8,
        coding: Coding::Bgrx,
        bottom_up: true,
    };
    let raw = [1, 1, 1, 1, 9, 9, 9, 9, 2, 2, 2, 2, 9, 9, 9, 9];
    let surface = raster.upright(&raw, Turn::default()).unwrap();
    assert_eq!(surface.bytes(), [2, 2, 2, 2, 1, 1, 1, 1]);
}

#[test]
fn a_short_buffer_is_refused() {
    let raster = Raster {
        extent: WIDE,
        stride: 12,
        coding: Coding::Bgrx,
        bottom_up: false,
    };
    assert!(matches!(
        raster.upright(&[0; 20], Turn::default()),
        Err(RasterError::Short {
            expected: 24,
            actual: 20
        })
    ));
}
