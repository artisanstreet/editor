use super::*;

#[test]
fn a_registration_stays_the_one_core_verifies_in_its_own_tests() {
    let registration = MlDsaRegistration::new("mch_11111111111111111111111111", &[9; 32]);
    let sent = serde_json::to_vec(&registration).unwrap();
    assert_eq!(
        hex::encode(sha2::Sha256::digest(&sent)),
        "0560e843015660421a8f51c2c5db34ceb50eb26ac6ef5f71a1b6dd894ec5b4d5"
    );
}
