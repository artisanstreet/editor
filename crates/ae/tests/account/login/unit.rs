use super::*;

#[test]
fn six_digits_are_an_authenticator_code_and_anything_else_is_a_recovery_code() {
    assert_eq!(
        second_factor(" 123 456 "),
        SecondFactor::Authenticator("123456".to_owned())
    );
    assert_eq!(
        second_factor(" ABCD-EFGH "),
        SecondFactor::Recovery("ABCD-EFGH".to_owned())
    );
}
