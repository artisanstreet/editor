#[test]
fn a_mac_introduces_itself_by_the_name_in_its_sharing_settings() {
    let name = super::device_name_system().expect("this Mac has a computer name");
    assert_eq!(super::device_name(), name);
    assert_ne!(name, "Artisan Editor");
}
