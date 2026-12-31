use super::Steps;

#[test]
fn fractional_axes_accumulate_independently_within_a_session() {
    let mut first = Steps::default();
    assert_eq!(first.push(60, -60), (0, 0));
    assert_eq!(first.push(0, -60), (0, -1));
    assert_eq!(first.push(60, 0), (1, 0));
    assert_eq!(first.push(-180, 180), (-1, 1));
    assert_eq!(first.push(-180, 180), (-2, 2));
    assert_eq!(first.push(-60, 60), (0, 0));
    assert_eq!(first.push(60, -60), (0, 0));
    assert_eq!(first.push(60, -60), (0, 0));
    assert_eq!(Steps::default().push(60, -60), (0, 0));
    assert_eq!(first.push(60, -60), (1, -1));
}
