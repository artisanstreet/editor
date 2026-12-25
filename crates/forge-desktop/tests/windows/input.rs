use super::absolute;

#[test]
fn absolute_pointer_targets_the_center_of_every_pixel_on_small_and_high_resolution_displays() {
    for width in [1, 6, 1366, 1920, 3840, 8192] {
        for x in 0..width {
            let sent = u32::try_from(absolute(x, width)).expect("nonnegative pointer coordinates");
            assert_eq!((sent * width) / 65_536, x);
        }
    }
}
