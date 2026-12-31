use super::{Canvas, readable};
use artisan_api::desktop::shared::Extent;
use desktop_service::platform::linux::device::{
    Area, Blend, Buffer, Layer, Levels, Matrix, Orientation, Slab, Source, Target, Turn,
};

const BLACK: [u8; 4] = [0, 0, 0, 255];

fn layer(format: [u8; 4], area: Area, target: Target) -> Layer {
    Layer {
        buffer: Buffer {
            framebuffer: 1,
            format: u32::from_le_bytes(format),
            modifier: Some(0),
            area,
            slabs: vec![Slab {
                offset: 0,
                pitch: area.width * 4,
            }],
        },
        source: Source {
            x: 0,
            y: 0,
            width: area.width << 16,
            height: area.height << 16,
        },
        target,
        orientation: Orientation::default(),
        blend: Blend::Premultiplied,
        alpha: u16::MAX,
        matrix: Matrix::Bt709,
        levels: Levels::Limited,
    }
}

fn numbered(count: u8) -> Vec<u8> {
    (1..=count).flat_map(|n| [n, n, n, 255]).collect()
}

fn blues(canvas: &Canvas) -> Vec<u8> {
    canvas
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0])
        .collect()
}

const TWO: Area = Area {
    width: 2,
    height: 2,
};

fn canvas() -> Canvas {
    Canvas::new(
        Extent {
            width: 3,
            height: 3,
        },
        BLACK,
    )
}

#[test]
fn a_layer_over_the_edge_is_cut_not_moved() {
    let at = |x, y| Target {
        x,
        y,
        width: 2,
        height: 2,
    };
    let mut plain = canvas();
    for target in [at(-3, 0), at(4, 0), at(0, -3), at(0, 4)] {
        assert!(plain.draw(&layer(*b"XR24", TWO, target), &numbered(4)));
        assert_eq!(blues(&plain), [0; 9]);
    }
    assert!(plain.draw(&layer(*b"XR24", TWO, at(-1, 2)), &numbered(4)));
    assert_eq!(blues(&plain), [0, 0, 0, 0, 0, 0, 2, 0, 0]);
    let mut blended = canvas();
    assert!(blended.draw(&layer(*b"AR24", TWO, at(2, -1)), &numbered(4)));
    assert_eq!(blues(&blended), [0, 0, 3, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn a_smaller_video_layer_is_stretched() {
    let target = Target {
        x: 0,
        y: 0,
        width: 3,
        height: 3,
    };
    let area = Area {
        width: 1,
        height: 3,
    };
    let mut stretched = canvas();
    assert!(stretched.draw(&layer(*b"XR24", area, target), &numbered(3)));
    assert_eq!(blues(&stretched), [1, 1, 1, 2, 2, 2, 3, 3, 3]);
}

#[test]
fn a_quarter_turn_goes_against_the_clock() {
    let mut turned = layer(
        *b"XR24",
        TWO,
        Target {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        },
    );
    turned.orientation.turn = Turn::Quarter;
    let mut result = Canvas::new(
        Extent {
            width: 2,
            height: 2,
        },
        BLACK,
    );
    assert!(result.draw(&turned, &numbered(4)));
    assert_eq!(blues(&result), [2, 4, 1, 3]);
}

#[test]
fn translucent_layers_mix_with_what_is_below() {
    let one = Area {
        width: 1,
        height: 1,
    };
    let target = Target {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    let mixed = |blend, pixel: [u8; 4]| {
        let mut layer = layer(*b"AR24", one, target);
        layer.blend = blend;
        let mut canvas = Canvas::new(
            Extent {
                width: 1,
                height: 1,
            },
            [100, 100, 100, 255],
        );
        assert!(canvas.draw(&layer, &pixel));
        canvas.bgra[0]
    };
    assert_eq!(mixed(Blend::Premultiplied, [100, 0, 0, 0]), 200);
    assert_eq!(mixed(Blend::Coverage, [200, 0, 0, 0]), 100);
    assert_eq!(mixed(Blend::Coverage, [200, 0, 0, 255]), 200);
    assert_eq!(mixed(Blend::Opaque, [200, 0, 0, 0]), 200);
}

#[test]
fn memory_that_is_too_small_is_not_read() {
    let target = Target {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    assert!(!canvas().draw(&layer(*b"XR24", TWO, target), &numbered(3)));
}

#[test]
fn tiled_and_video_memory_needs_the_graphics_driver() {
    let target = Target {
        x: 0,
        y: 0,
        width: 2,
        height: 2,
    };
    let mut tiled = layer(*b"XR24", TWO, target);
    assert!(readable(&tiled));
    tiled.buffer.modifier = Some(0x0100_0000_0000_0002);
    assert!(!readable(&tiled));
    assert!(!readable(&layer(*b"NV12", TWO, target)));
}
