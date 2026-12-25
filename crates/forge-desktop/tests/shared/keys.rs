use super::{evdev, from_mac, mac, scan_code};
use artisan_api::desktop::{FUNCTIONS, PRINTABLE, shared::PhysicalKey};
use std::collections::BTreeSet;

#[test]
fn every_key_an_older_viewer_can_send_reaches_every_platform() {
    let printable = (0_u16..)
        .zip(PRINTABLE.chars())
        .filter(|(_, c)| *c != '\0')
        .map(|(code, _)| code);
    let named = [
        36, 48, 49, 51, 53, 115, 116, 117, 119, 121, 123, 124, 125, 126,
    ];
    for code in printable.chain(named).chain(FUNCTIONS) {
        let key = from_mac(code).unwrap_or_else(|| panic!("no key for {code}"));
        assert_eq!(mac(key), Some(code));
        assert!(evdev(key).is_some(), "{code} has no Linux key");
        assert!(scan_code(key).is_some(), "{code} has no Windows key");
    }
}

#[test]
fn different_keys_never_share_a_code() {
    let keys: Vec<PhysicalKey> = (0x04..=0xe7)
        .filter(|usage| *usage != 0x32)
        .filter_map(|usage| PhysicalKey::try_from(usage).ok())
        .collect();
    let scans: Vec<_> = keys
        .iter()
        .filter_map(|key| scan_code(*key))
        .map(|scan| (scan.code, scan.extended))
        .collect();
    let linux: Vec<_> = keys.iter().filter_map(|key| evdev(*key)).collect();
    assert_eq!(scans.iter().collect::<BTreeSet<_>>().len(), scans.len());
    assert_eq!(linux.iter().collect::<BTreeSet<_>>().len(), linux.len());
}
