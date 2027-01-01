#![allow(clippy::unwrap_used, reason = "tests")]

use release_signature::{SealError, SignError, Signer};

const MANIFEST: &[u8] = b"{\"version\":\"1.2.3\",\"artifacts\":[\n{\"app\":\"ae\"}\n]}\n";

fn signer(seed: u8) -> Signer {
    Signer::from_seed(&[seed; 32]).unwrap()
}

#[test]
fn a_sealed_manifest_keeps_its_fields_and_verifies_only_under_its_own_key() {
    let sealed = signer(1).seal(MANIFEST).unwrap();
    signer(1).key().verify(&sealed).unwrap();
    assert!(sealed.starts_with(b"{\"version\":\"1.2.3\",\"artifacts\":[\n{\"app\":\"ae\"}\n]"));
    assert!(matches!(
        signer(2).key().verify(&sealed),
        Err(SealError::Forged)
    ));
}

#[test]
fn a_manifest_changed_after_sealing_is_refused() {
    let sealed = signer(1).seal(MANIFEST).unwrap();
    let mut changed = sealed.clone();
    changed[12] = b'9';
    assert!(matches!(
        signer(1).key().verify(&changed),
        Err(SealError::Forged)
    ));
    let mut extended = sealed;
    extended.truncate(extended.len() - 2);
    extended.extend_from_slice(b",\"artifacts\":[]}\n");
    assert!(matches!(
        signer(1).key().verify(&extended),
        Err(SealError::Missing)
    ));
}

#[test]
fn a_manifest_signed_only_with_ed25519_is_refused() {
    assert!(matches!(
        signer(1).key().verify(MANIFEST),
        Err(SealError::Missing)
    ));
}

#[test]
fn only_an_unsealed_manifest_can_be_sealed() {
    let sealed = signer(1).seal(MANIFEST).unwrap();
    assert!(matches!(
        signer(1).seal(&sealed),
        Err(SignError::AlreadySealed)
    ));
    assert!(matches!(
        signer(1).seal(b"{}"),
        Err(SignError::NotAManifest)
    ));
}
