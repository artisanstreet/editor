use super::{Setting, Settings, orientation, placed};
use crate::platform::linux::device::{
    Area, Blend, Buffer, Levels, Matrix, Orientation, Source, Target, Turn,
};

fn buffer() -> Buffer {
    Buffer {
        framebuffer: 1,
        format: 0,
        modifier: None,
        area: Area {
            width: 64,
            height: 64,
        },
        slabs: Vec::new(),
    }
}

fn placement() -> Settings {
    let number = |name: &str, value| (name.to_owned(), Setting::Number(value));
    Settings::from([
        number("SRC_X", 0),
        number("SRC_Y", 0),
        number("SRC_W", 64 << 16),
        number("SRC_H", 64 << 16),
        number("CRTC_W", 128),
        number("CRTC_H", 64),
        ("CRTC_X".to_owned(), Setting::Signed(-12)),
        ("CRTC_Y".to_owned(), Setting::Number(0xffff_fffb)),
    ])
}

#[test]
fn a_plane_can_hang_over_the_left_and_top_edges() {
    let layer = placed(&placement(), buffer()).unwrap();
    assert_eq!(
        layer.target,
        Target {
            x: -12,
            y: -5,
            width: 128,
            height: 64
        }
    );
    assert_eq!(
        layer.source,
        Source {
            x: 0,
            y: 0,
            width: 64 << 16,
            height: 64 << 16
        }
    );
    assert_eq!((layer.blend, layer.alpha), (Blend::Premultiplied, u16::MAX));
}

#[test]
fn video_planes_keep_their_colours_and_translucency() {
    let mut settings = placement();
    let named = |value: &str| Setting::Named(value.to_owned());
    settings.insert("COLOR_ENCODING".into(), named("ITU-R BT.601 YCbCr"));
    settings.insert("COLOR_RANGE".into(), named("YCbCr full range"));
    settings.insert("pixel blend mode".into(), named("Coverage"));
    settings.insert("alpha".into(), Setting::Number(0x8000));
    let layer = placed(&settings, buffer()).unwrap();
    assert_eq!((layer.matrix, layer.levels), (Matrix::Bt601, Levels::Full));
    assert_eq!((layer.blend, layer.alpha), (Blend::Coverage, 0x8000));
}

#[test]
fn a_plane_without_a_place_is_not_drawn() {
    let mut settings = placement();
    settings.remove("CRTC_W");
    assert_eq!(placed(&settings, buffer()), None);
}

#[test]
fn rotation_bits_combine_a_turn_with_mirrors() {
    assert_eq!(orientation(1), Orientation::default());
    assert_eq!(
        orientation(8 | 16),
        Orientation {
            turn: Turn::ThreeQuarters,
            mirror_x: true,
            mirror_y: false
        }
    );
}
