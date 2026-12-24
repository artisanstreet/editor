use super::{Channel, Pixels};
use artisan_api::desktop::shared::Extent;

#[test]
fn sixteen_bit_screens_become_full_colour_without_their_padding() {
    let pixels = Pixels {
        bytes: 2,
        pad: 4,
        red: Channel::of(0xf800),
        green: Channel::of(0x07e0),
        blue: Channel::of(0x001f),
    };
    let extent = Extent {
        width: 1,
        height: 2,
    };
    let raw = [0x00, 0xf8, 9, 9, 0x1f, 0x00, 9, 9].to_vec();
    assert_eq!(pixels.bgrx(extent, raw), [0, 0, 255, 255, 255, 0, 0, 255]);
}

#[test]
fn ten_bit_screens_lose_only_their_lowest_bits() {
    let pixels = Pixels {
        bytes: 4,
        pad: 4,
        red: Channel::of(0x3ff0_0000),
        green: Channel::of(0x000f_fc00),
        blue: Channel::of(0x0000_03ff),
    };
    let extent = Extent {
        width: 1,
        height: 1,
    };
    let raw = (1023_u32 << 20 | 512 << 10).to_le_bytes().to_vec();
    assert_eq!(pixels.bgrx(extent, raw), [0, 127, 255, 255]);
}
