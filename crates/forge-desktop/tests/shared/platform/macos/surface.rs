use super::*;

const SIDE: usize = 4;

fn picture(stride: usize, pixels: &[(usize, usize, u8)]) -> Vec<u8> {
    let mut bytes = vec![0; stride * SIDE];
    for (x, y, value) in pixels {
        bytes[y * stride + x * 4..][..4].fill(*value);
    }
    bytes
}

fn seen(surface: &Surface, x: usize, y: usize) -> u8 {
    surface.bytes()[(y * SIDE + x) * 4]
}

fn spot(x: u32, y: u32) -> Stale {
    Stale::Areas(vec![Area {
        x,
        y,
        width: 1,
        height: 1,
    }])
}

#[test]
fn a_reused_surface_catches_up_with_every_change_it_missed() {
    let mut surfaces = Surfaces::new(Size::new(4, 4).unwrap());
    let stride = 24;
    let first = surfaces
        .paint(
            &Stale::Everything,
            Pixels {
                bytes: &picture(stride, &[(0, 0, 1)]),
                stride,
            },
        )
        .unwrap();
    let second = surfaces
        .paint(
            &spot(1, 1),
            Pixels {
                bytes: &picture(stride, &[(0, 0, 1), (1, 1, 2)]),
                stride,
            },
        )
        .unwrap();
    assert_eq!(seen(&first, 1, 1), 0, "a picture in use never changes");
    drop(first);
    let third = surfaces
        .paint(
            &spot(3, 3),
            Pixels {
                bytes: &picture(stride, &[(0, 0, 1), (1, 1, 2), (3, 3, 3)]),
                stride,
            },
        )
        .unwrap();
    assert_eq!(
        [seen(&third, 0, 0), seen(&third, 1, 1), seen(&third, 3, 3)],
        [1, 2, 3]
    );
    assert_eq!(seen(&second, 3, 3), 0, "a picture in use never changes");
}

#[test]
fn a_change_reaching_past_the_edge_is_cut_to_the_picture() {
    let mut surfaces = Surfaces::new(Size::new(4, 4).unwrap());
    let area = Stale::Areas(vec![Area {
        x: 3,
        y: 3,
        width: 90,
        height: 90,
    }]);
    let pixels = picture(16, &[(3, 3, 9)]);
    let from = Pixels {
        bytes: &pixels,
        stride: 16,
    };
    drop(surfaces.paint(&Stale::Everything, from).unwrap());
    assert_eq!(seen(&surfaces.paint(&area, from).unwrap(), 3, 3), 9);
}
