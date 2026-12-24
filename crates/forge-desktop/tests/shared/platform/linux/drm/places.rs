use super::{Places, turned, upright};
use crate::shared::platform::linux::compositor::layout::{Layout, Logical, Output, Turn};
use artisan_api::desktop::shared::Extent;
use desktop_service::platform::linux::device::{self, Area, Connector, Light};

const SMALL: Extent = Extent {
    width: 3,
    height: 2,
};

fn seen(connector: &str, light: Light) -> device::Output {
    device::Output {
        connector: Connector(connector.to_owned()),
        hardware: String::new(),
        name: connector.to_owned(),
        light,
    }
}

fn lit(width: u32, height: u32) -> Light {
    Light::Lit(Area { width, height })
}

#[test]
fn displays_without_a_known_place_stand_side_by_side() {
    let places = Places::new(
        &[
            seen("DP-1", lit(100, 50)),
            seen("DP-2", Light::Asleep),
            seen("DP-3", lit(200, 50)),
        ],
        &Layout::default(),
    );
    let starts: Vec<_> = places
        .layout
        .outputs()
        .iter()
        .map(|output| (output.connector.as_str(), output.logical.x))
        .collect();
    assert_eq!(starts, [("DP-1", 0), ("DP-3", 100)]);
}

#[test]
fn x11_and_the_kernel_name_the_same_hdmi_connector() {
    let logical = Logical {
        x: 40,
        y: 7,
        width: 50,
        height: 100,
    };
    let turn = Turn {
        quarters: 1,
        mirrored: false,
    };
    let arranged = Layout::new(vec![Output {
        connector: "HDMI-1".to_owned(),
        label: String::new(),
        hardware: String::new(),
        mode: SMALL,
        turn,
        logical,
    }]);
    let places = Places::new(&[seen("HDMI-A-1", lit(100, 50))], &arranged);
    let [output] = places.layout.outputs() else {
        panic!("one display");
    };
    assert_eq!((output.logical, output.turn), (logical, turn));
    assert_eq!(
        output.pixels(),
        Extent {
            width: 50,
            height: 100
        }
    );
}

#[test]
fn turning_matches_what_the_other_capture_paths_do() {
    use crate::shared::platform::linux::compositor::pixels::{Coding, Raster};
    let pixels: Vec<u8> = (0..6_u8).flat_map(|n| [n, n, n, 255]).collect();
    for quarters in 0..4 {
        for mirrored in [false, true] {
            let turn = Turn { quarters, mirrored };
            let raster = Raster {
                extent: SMALL,
                stride: 12,
                coding: Coding::Bgrx,
                bottom_up: false,
            };
            let expected = raster.upright(&pixels, turn).unwrap();
            let (ours, whole) = turned(pixels.clone(), SMALL, turn);
            assert_eq!(ours, expected.bytes(), "{turn:?}");
            assert_eq!(whole, turn.upright(SMALL));
        }
    }
    let quarter = Turn {
        quarters: 1,
        mirrored: false,
    };
    assert_eq!(upright(quarter, SMALL, (0, 0)), (1, 0));
}
