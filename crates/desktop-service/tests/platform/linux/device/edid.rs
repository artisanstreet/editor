use super::{monitor_name, serial};

fn edid() -> Vec<u8> {
    let mut edid = vec![0; 128];
    edid[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
    edid[8..18].copy_from_slice(&[0x1e, 0x6d, 7, 0, 1, 2, 3, 4, 5, 6]);
    edid[72..90].copy_from_slice(b"\0\0\0\xfc\0LG ULTRA\xffFIN\n");
    edid
}

#[test]
fn a_monitor_names_itself() {
    assert_eq!(monitor_name(&edid()).as_deref(), Some("LG ULTRAFIN"));
    assert_eq!(serial(&edid()).as_deref(), Some("1e6d0700010203040506"));
}

#[test]
fn a_broken_description_names_nothing() {
    assert_eq!(monitor_name(&edid()[..80]), None);
    assert_eq!(monitor_name(&[0; 128]), None);
    assert_eq!(serial(&[]), None);
}
