use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

#[test]
fn admission_signature_matches_what_the_relay_verifies() {
    let signature = sign_relay_admission(&[5_u8; 32], "acct_01", "mch_01", "bm9uY2U");
    assert_eq!(
        URL_SAFE_NO_PAD.encode(signature),
        "M0CZvEFd2WpoiNsN-ImBTeQacxxV71A7bzypjDsLniMUa2k4vI-jQuuvpqtWRumjEtU1pLfKFZYKJr_DrT3CAw",
    );
}
