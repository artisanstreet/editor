use super::{Rows, Tones, turn};
use artisan_api::desktop::shared::Rotation;

const ONE: u16 = 0x3c00;
const TWO: u16 = 0x4000;
const HALF: u16 = 0x3800;

fn toned(white: u32, [red, green, blue]: [u16; 3]) -> [u8; 3] {
    let bytes: Vec<u8> = [red, green, blue, ONE]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let rows = Rows {
        bytes: &bytes,
        pitch: 8,
        width: 1,
        height: 1,
    };
    let packed = Tones::new(white).copy(&rows);
    [packed[2], packed[1], packed[0]]
}

#[test]
fn ordinary_white_stays_white_at_any_brightness_setting() {
    assert_eq!(toned(1000, [ONE; 3]), [255; 3], "80 nits");
    assert_eq!(toned(2000, [TWO; 3]), [255; 3], "160 nits");
    assert_eq!(toned(2000, [ONE; 3]), [188; 3], "half of the light");
    assert_eq!(toned(1000, [0; 3]), [0; 3], "black");
}

#[test]
fn light_brighter_than_white_keeps_its_color() {
    assert_eq!(
        toned(1000, [TWO, ONE, 0]),
        toned(1000, [ONE, HALF, 0]),
        "a bright orange stays orange"
    );
}

#[test]
fn padded_rows_are_packed() {
    let bytes = [1, 1, 1, 1, 9, 9, 2, 2, 2, 2, 9, 9];
    let rows = Rows {
        bytes: &bytes,
        pitch: 6,
        width: 1,
        height: 2,
    };
    assert_eq!(rows.copy(), [1, 1, 1, 1, 2, 2, 2, 2], "padding is dropped");
}

fn turned(rotation: Rotation) -> (Vec<u8>, usize, usize) {
    let picture = b"aaaabbbbccccddddeeeeffff".to_vec();
    let (bytes, width, height) = turn(picture, 3, 2, rotation);
    (
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect(),
        width,
        height,
    )
}

#[test]
fn a_turned_display_is_shown_upright() {
    assert_eq!(turned(Rotation::Upright), (b"abcdef".to_vec(), 3, 2));
    assert_eq!(turned(Rotation::Quarter), (b"daebfc".to_vec(), 2, 3));
    assert_eq!(turned(Rotation::Half), (b"fedcba".to_vec(), 3, 2));
    assert_eq!(turned(Rotation::ThreeQuarters), (b"cfbead".to_vec(), 2, 3));
}
