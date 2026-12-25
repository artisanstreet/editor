use super::{Planes, to_rgba};
use artisan_api::desktop::shared::Extent;

const LUMA: [[u8; 4]; 4] = [
    [235, 235, 16, 9],
    [235, 235, 16, 9],
    [63, 63, 63, 9],
    [9, 9, 9, 9],
];
const EXTENT: Extent = Extent {
    width: 3,
    height: 3,
};

fn check(planes: &Planes<'_>) {
    let rgba = to_rgba(planes, EXTENT).expect("the planes cover the picture");
    assert_eq!(
        rgba[..12],
        [255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255]
    );
    let red = &rgba[24..27];
    assert!(red[0] > 250 && red[1] < 5 && red[2] < 5, "decoded {red:?}");
}

#[test]
fn padded_rows_become_the_visible_picture_in_full_range() {
    let luma = LUMA.concat();
    let interleaved = [
        luma.clone(),
        vec![128, 128, 128, 128],
        vec![102, 240, 128, 128],
    ]
    .concat();
    check(&Planes::interleaved(&interleaved, 4, 4).expect("the picture has both planes"));
    check(&Planes::separate(
        (&luma, &[128, 128, 9, 102, 128, 9], &[128, 128, 240, 128]),
        (4, 3, 2),
    ));
}

#[test]
fn planes_smaller_than_the_picture_are_refused() {
    let planes = Planes::interleaved(&[16; 24], 4, 4).expect("the picture has both planes");
    for (width, height) in [(5, 4), (4, 5)] {
        assert_eq!(to_rgba(&planes, Extent { width, height }), None);
    }
}
