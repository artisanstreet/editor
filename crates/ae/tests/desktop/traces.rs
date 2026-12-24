use super::without_extension;

#[test]
fn only_our_extension_leaves_the_ones_the_person_uses() {
    assert_eq!(
        without_extension("['dash@micxgx.gmail.com', 'computer@artisan.street', 'a@b']"),
        Some("['dash@micxgx.gmail.com', 'a@b']".to_owned())
    );
    assert_eq!(
        without_extension("['computer@artisan.street']"),
        Some("[]".to_owned())
    );
    assert_eq!(without_extension("@as []"), None);
    assert_eq!(without_extension("['a@b']"), None);
}
