use super::notches;

#[test]
fn a_change_of_direction_forgets_the_started_notch() {
    let mut rest = 0;
    assert_eq!(notches(&mut rest, 100), 0);
    assert_eq!(notches(&mut rest, 100), 1);
    assert_eq!(rest, 80);
    assert_eq!(notches(&mut rest, -120), -1);
    assert_eq!(rest, 0);
}
