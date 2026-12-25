use super::message;
use zbus::zvariant::DynamicType as _;

#[test]
fn desktops_accept_the_message_that_this_computer_is_shared() {
    assert_eq!(
        message(0, 1).signature().to_string_no_parens(),
        "susssasa{sv}i"
    );
}
