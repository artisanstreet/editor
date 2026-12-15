use editor_settings::management::{phone, username};

#[cfg(not(target_arch = "wasm32"))]
#[path = "management/picture.rs"]
mod picture;

#[test]
fn profile_edits_accept_formatted_input_and_distinguish_removing_a_phone_from_an_invalid_number() {
    assert_eq!(username(" @Artist_01 ").unwrap(), "artist_01");
    username("-bad").expect_err("a username must begin with a letter or number");
    username("unrelated person").expect_err("a username cannot contain spaces");
    assert_eq!(
        phone("+47 (123) 45-678").unwrap().as_deref(),
        Some("+4712345678")
    );
    assert_eq!(phone("").unwrap(), None);
    for invalid in ["+0123456789", "+47", "004712345678", "+47 12345abc", "()"] {
        phone(invalid).expect_err("only international phone numbers can be saved");
    }
}
