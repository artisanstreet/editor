use editor_settings::view::relay_bytes;

#[test]
fn relay_amounts_read_in_the_largest_whole_unit() {
    const GIB: u64 = 1024 * 1024 * 1024;
    assert_eq!(relay_bytes(1536 * 1024 * 1024), "1.5 GB");
    assert_eq!(relay_bytes(1024 * GIB), "1.0 TB");
    assert_eq!(relay_bytes(100 * 1024 * GIB), "100.0 TB");
}
