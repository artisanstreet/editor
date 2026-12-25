use super::{Kind, Profile, Shape, level, sequence, slice};

const SHAPE: Shape = Shape {
    width: 1920,
    height: 1080,
    rate: 1,
};

#[test]
fn zeros_inside_a_header_never_look_like_a_new_unit() {
    for (width, height) in [(1920, 1080), (1280, 800), (3840, 2160), (64, 64)] {
        for profile in [Profile::High, Profile::Main, Profile::Baseline] {
            let shape = Shape {
                width,
                height,
                rate: 1,
            };
            let header = sequence(shape, profile);
            assert!(
                header.bytes[4..]
                    .windows(3)
                    .all(|bytes| bytes[..2] != [0, 0] || bytes[2] == 3),
                "{width}x{height} {profile:?}"
            );
            assert_eq!(header.bits as usize, header.bytes.len() * 8);
        }
    }
}

#[test]
fn numbers_wrap_together_with_the_header_that_carries_them() {
    let late = Kind::Delta { frame: 257 };
    assert_eq!((late.frame(), late.order()), (1, 2));
    assert_eq!(
        slice(late, Profile::High),
        slice(Kind::Delta { frame: 1 }, Profile::High)
    );
}

#[test]
fn large_displays_ask_for_a_higher_level() {
    assert_eq!(level(SHAPE), 42);
    let large = Shape {
        width: 3840,
        height: 2160,
        ..SHAPE
    };
    assert_eq!(level(large), 52);
}
