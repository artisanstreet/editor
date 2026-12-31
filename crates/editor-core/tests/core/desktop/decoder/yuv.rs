use super::{Planes, to_rgba};
use artisan_api::desktop::shared::Extent;

#[test]
fn padded_rows_become_the_visible_picture_in_full_range() {
    let extent = Extent {
        width: 3,
        height: 3,
    };
    let luma = [[235, 16, 16, 9], [0, 255, 235, 9], [63, 64, 130, 9], [9; 4]];
    let chroma = [128, 128, 255, 255, 102, 240, 0, 255];
    let interleaved = [luma.as_flattened(), &chroma].concat();
    let expected = [
        [255, 255, 255, 255],
        [0, 0, 0, 255],
        [228, 0, 255, 255],
        [0, 0, 0, 255],
        [255, 255, 255, 255],
        [255, 160, 255, 255],
        [255, 1, 0, 255],
        [255, 2, 1, 255],
        [255, 92, 0, 255],
    ];
    for planes in [
        Planes::interleaved(&interleaved, 4, 4).expect("the picture has both planes"),
        Planes::separate(
            (
                luma.as_flattened(),
                &[128, 255, 9, 102, 0, 9],
                &[128, 255, 240, 255],
            ),
            (4, 3, 2),
        ),
    ] {
        let rgba = to_rgba(&planes, extent).expect("the planes cover the picture");
        assert_eq!(rgba, expected.as_flattened());
    }
}

#[test]
fn planes_smaller_than_the_picture_are_refused() {
    let planes = Planes::interleaved(&[16; 24], 4, 4).expect("the picture has both planes");
    for (width, height) in [(5, 4), (4, 5)] {
        assert_eq!(to_rgba(&planes, Extent { width, height }), None);
    }
}

#[test]
fn the_last_pixel_cannot_take_its_missing_chroma_byte_from_the_next_row() {
    let extent = Extent {
        width: 3,
        height: 2,
    };
    let planes = Planes::interleaved(&[128; 12], 3, 2).expect("the picture has both planes");
    assert_eq!(to_rgba(&planes, extent), None);
}
