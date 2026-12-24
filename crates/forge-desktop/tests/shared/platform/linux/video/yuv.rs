use super::Planes;

#[test]
fn colours_follow_limited_range_bt709() {
    let of = |bgrx: [u8; 4]| {
        let mut planes = Planes::default();
        planes.fill((2, 2), &bgrx.repeat(4));
        (planes.luma[0], planes.blue[0], planes.red[0])
    };
    assert_eq!(of([255, 255, 255, 0]), (235, 128, 128));
    assert_eq!(of([0, 0, 0, 0]), (16, 128, 128));
    assert_eq!(of([0, 0, 255, 0]), (63, 102, 240));
    assert_eq!(of([0, 255, 0, 0]), (173, 42, 26));
    assert_eq!(of([255, 0, 0, 0]), (32, 240, 118));
}

#[test]
fn odd_sizes_repeat_their_last_row_and_column() {
    let mut planes = Planes::default();
    let pixels: Vec<u8> = [0_u8, 255]
        .iter()
        .cycle()
        .take(9)
        .flat_map(|value| [*value, *value, *value, 0])
        .collect();
    planes.fill((3, 3), &pixels);
    assert_eq!((planes.width, planes.height), (4, 4));
    assert_eq!(planes.luma[8..12], planes.luma[12..16]);
    assert_eq!(planes.luma[2], planes.luma[3]);
}
